//! Shared state, per player locking and the flow of a transaction.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use physical_economy_core::change;
use physical_economy_core::currency::{Config, Currency};
use physical_economy_core::lang::{self, Languages};
use physical_economy_core::money::{self, Unit};
use physical_economy_core::nbt::Stack;
use physical_economy_core::request;
use physical_economy_core::text;
use physical_economy_core::txn::{
    Bank, Cancel, Engine, Give, Ids, Items, Journal, Op, Outcome, Planned, State as Phase,
};
use pumpkin_plugin_api::Server;
use pumpkin_plugin_api::common::GameMode;
use pumpkin_plugin_api::item_stack::ItemStack;
use pumpkin_plugin_api::player::Player;
use pumpkin_plugin_api::scheduler;
use pumpkin_plugin_api::text::TextComponent;

use crate::bank::{self, PVault};
use crate::items::{self, PlayerItems};
use crate::menu::Menu;
use crate::store::Store;
use crate::{forms, menu, permission};

static STATE: OnceLock<State> = OnceLock::new();

/// A checked configuration. `built` holds each withdrawable item exactly as the server saves it.
pub struct Active {
    pub config: Config,
    pub unit: Unit,
    pub lang: Languages,
    built: BTreeMap<String, Built>,
}

struct Built {
    template: Stack,
    stack_size: u32,
}

pub struct State {
    server: Server,
    folder: PathBuf,
    store: Store,
    ids: Ids,
    active: Mutex<Option<Arc<Active>>>,
    last_error: Mutex<String>,
    busy: Mutex<BTreeSet<String>>,
    sessions: Mutex<BTreeMap<String, u64>>,
    /// Entity id of each online player, because pickup events carry nothing else.
    entities: Mutex<BTreeMap<u32, String>>,
    dropping: AtomicBool,
    pub menus: Mutex<BTreeMap<String, Menu>>,
    pub forms: Mutex<BTreeMap<String, forms::Open>>,
    unsaved_since: Mutex<Option<u64>>,
}

pub enum Request {
    DepositAll,
    DepositSlot(u32),
    DepositCurrency(String),
    WithdrawAmount(i64),
    WithdrawItems(String, u32),
    /// Exchange the money in the inventory so that it takes up the fewest slots.
    Compact,
}

/// Marks the player as busy until dropped.
pub struct Busy {
    state: &'static State,
    id: String,
}

impl Drop for Busy {
    fn drop(&mut self) {
        guard(&self.state.busy).remove(&self.id);
    }
}

pub fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn state() -> Option<&'static State> {
    STATE.get()
}

pub fn id_of(player: &Player) -> String {
    let id = player.get_id();
    format!("{:016x}{:016x}", id.high, id.low)
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0))
}

pub fn component(message: &str) -> TextComponent {
    TextComponent::from_legacy_string_with_code(message, '&')
}

/// Opens the journal and writes the example files. The bank itself opens in [`State::reload`].
pub fn install(server: Server, folder: PathBuf) -> Result<&'static State, String> {
    let write_missing = |path: PathBuf, contents: &str| {
        if path.exists() {
            return Ok(());
        }
        fs::write(&path, contents).map_err(|e| format!("cannot write {}: {e}", path.display()))
    };
    fs::create_dir_all(folder.join("lang")).map_err(|e| format!("cannot create folders: {e}"))?;
    write_missing(
        folder.join("config.toml"),
        include_str!("../assets/config.toml"),
    )?;
    write_missing(folder.join("lang/tr.toml"), lang::TURKISH)?;
    write_missing(folder.join("lang/en.toml"), lang::ENGLISH)?;

    let store = Store::open(folder.join("journal.jsonl"), now_millis())?;
    let state = State {
        server,
        folder,
        ids: Ids::new(store.last_id()),
        store,
        active: Mutex::default(),
        last_error: Mutex::default(),
        busy: Mutex::default(),
        sessions: Mutex::default(),
        entities: Mutex::default(),
        dropping: AtomicBool::new(false),
        menus: Mutex::default(),
        forms: Mutex::default(),
        unsaved_since: Mutex::default(),
    };
    STATE.set(state).map_err(|_| "loaded twice")?;
    STATE.get().ok_or_else(|| "not loaded".into())
}

impl State {
    pub fn active(&self) -> Option<Arc<Active>> {
        guard(&self.active).clone()
    }

    /// Reads config and languages, and swaps them in only when everything checks out.
    /// Returns the number of currencies and warnings.
    pub async fn reload(&self) -> Result<(usize, usize), String> {
        let unit = bank::unit().await.map_err(|e| format!("PVault: {e}"))?;
        let source = fs::read_to_string(self.folder.join("config.toml"))
            .map_err(|e| format!("cannot read config.toml: {e}"))?;
        let (config, warnings) =
            Config::parse(&source, &unit).map_err(|e| format!("config.toml: {e}"))?;

        let mut files = Vec::new();
        let entries =
            fs::read_dir(self.folder.join("lang")).map_err(|e| format!("cannot read lang: {e}"))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_stem().and_then(|name| name.to_str());
            if let Some(name) = name.filter(|_| path.extension().is_some_and(|e| e == "toml")) {
                let contents = fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                files.push((name.to_owned(), contents));
            }
        }
        let lang = Languages::load(&files, &config.settings.language)?;

        // Ask the server to build every item once: an unknown item or component must be found
        // now, not after the player was charged.
        let mut built = BTreeMap::new();
        for currency in config.currencies.iter().filter(|c| c.withdraw) {
            let template = items::normalised(&currency.template).await.ok_or_else(|| {
                format!(
                    "currency '{}': the server cannot build this item",
                    currency.id
                )
            })?;
            config.verify_built(currency, &template)?;
            let stack_size = match items::to_item(&template) {
                Some(item) => u32::from(item.get_max_count().await).max(1),
                None => 1,
            };
            built.insert(
                currency.id.clone(),
                Built {
                    template,
                    stack_size,
                },
            );
        }

        for warning in &warnings {
            if warning.loud {
                tracing::error!("!!! {} !!!", warning.text);
            } else {
                tracing::warn!("{}", warning.text);
            }
        }
        let counts = (config.currencies.len(), warnings.len());
        *guard(&self.active) = Some(Arc::new(Active {
            config,
            unit,
            lang,
            built,
        }));
        Ok(counts)
    }

    /// Like [`Self::reload`], but logs, and repeats a message only when it changes.
    pub async fn reload_logged(&self) {
        let message = match self.reload().await {
            Ok((currencies, _)) => {
                tracing::info!("bank open with {currencies} currencies");
                String::new()
            }
            Err(error) => error,
        };
        let mut last = guard(&self.last_error);
        if !message.is_empty() && *last != message {
            tracing::error!("the bank is closed: {message}");
        }
        *last = message;
    }

    pub fn session(&self, id: &str) -> u64 {
        guard(&self.sessions).get(id).copied().unwrap_or(0)
    }

    pub fn is_online(&self, id: &str) -> bool {
        self.player(id).is_some()
    }

    pub fn player(&self, id: &str) -> Option<Player> {
        self.server
            .get_all_players()
            .into_iter()
            .find(|player| id_of(player) == id)
    }

    pub fn is_busy(&self, id: &str) -> bool {
        guard(&self.busy).contains(id)
    }

    pub fn is_busy_entity(&self, entity: i32) -> bool {
        let busy = guard(&self.busy);
        // Pickup events are frequent and this is nearly always empty.
        !busy.is_empty()
            && guard(&self.entities)
                .get(&entity.cast_unsigned())
                .is_some_and(|id| busy.contains(id))
    }

    pub fn is_dropping(&self) -> bool {
        self.dropping.load(Ordering::SeqCst)
    }

    pub async fn drop_for(&self, player: &Player, item: ItemStack) {
        self.dropping.store(true, Ordering::SeqCst);
        player.drop_item(item).await;
        self.dropping.store(false, Ordering::SeqCst);
    }

    fn lock(&'static self, id: &str) -> Option<Busy> {
        guard(&self.busy).insert(id.to_owned()).then(|| Busy {
            state: self,
            id: id.to_owned(),
        })
    }

    /// The text in the language of `player`, or of the console.
    pub fn text(&self, player: Option<&Player>, key: &str, values: &[(&str, &str)]) -> String {
        let Some(active) = self.active() else {
            let bundled = Languages::load(&[], "tr").unwrap_or_default();
            return bundled.text(None, key, values);
        };
        let locale = player
            .filter(|_| active.config.settings.player_language)
            .map(Player::get_locale);
        active.lang.text(locale.as_deref(), key, values)
    }

    pub fn tell(&self, player: &Player, key: &str, values: &[(&str, &str)]) {
        player.send_system_message(component(&self.text(Some(player), key, values)), false);
    }

    pub async fn balance(&self, player: &Player) -> Option<String> {
        let active = self.active()?;
        let balance = PVault.balance(&id_of(player)).await.ok()?;
        Some(active.unit.format(balance))
    }

    /// Money in the inventory: currency id, name, item count and worth.
    pub async fn carried(&self, player: &Player) -> Vec<Carried> {
        let Some(active) = self.active() else {
            return Vec::new();
        };
        let mut out: Vec<Carried> = Vec::new();
        for stack in items::stacks(&player.get_inventory().as_inventory())
            .await
            .iter()
            .flatten()
        {
            let Some(currency) = active.config.resolve(stack).filter(|c| c.deposit) else {
                continue;
            };
            let worth = currency.value.saturating_mul(i64::from(stack.count));
            if let Some(entry) = out.iter_mut().find(|entry| entry.id == currency.id) {
                entry.count += stack.count;
                entry.worth = entry.worth.saturating_add(worth);
            } else {
                out.push(Carried {
                    id: currency.id.clone(),
                    name: name_of(currency),
                    count: stack.count,
                    worth,
                });
            }
        }
        out
    }

    /// Checks who asks, locks the player and runs the request shortly after.
    ///
    /// The delay matters: from the lock on, the player's clicks, drops and pickups are cancelled,
    /// and one tick later any that were already past that check have finished too.
    pub async fn start(&'static self, player: Player, request: Request) {
        let node = match request {
            Request::DepositAll | Request::DepositSlot(_) | Request::DepositCurrency(_) => {
                permission::DEPOSIT
            }
            Request::WithdrawAmount(_) | Request::WithdrawItems(..) => permission::WITHDRAW,
            Request::Compact => permission::COMPACT,
        };
        if !player.has_permission(node.to_owned()).await {
            return self.tell(&player, "error.permission", &[]);
        }
        let Some(active) = self.active() else {
            return self.tell(&player, "error.unavailable", &[]);
        };
        let creative = matches!(
            player.get_gamemode(),
            GameMode::Creative | GameMode::Spectator
        );
        if creative && !active.config.settings.allow_creative {
            return self.tell(&player, "error.gamemode", &[]);
        }
        let id = id_of(&player);
        if self.store.of_player(&id).iter().any(|op| !op.is_settled()) {
            return self.tell(&player, "error.pending", &[]);
        }
        let Some(busy) = self.lock(&id) else {
            return self.tell(&player, "error.busy", &[]);
        };
        scheduler::schedule_delayed_task(2, move |_| async move {
            self.perform(&player, &id, request).await;
            drop(busy);
            menu::refresh(self, &player).await;
        });
    }

    async fn perform(&self, player: &Player, id: &str, request: Request) {
        // PVault's precision decides what every value means, so it must still be the same.
        match bank::unit().await {
            Ok(unit) if self.active().is_some_and(|active| active.unit == unit) => {}
            Ok(_) => self.reload_logged().await,
            Err(_) => return self.tell(player, "error.unavailable", &[]),
        }
        let Some(active) = self.active() else {
            return self.tell(player, "error.unavailable", &[]);
        };
        let items = PlayerItems::new(self, player);
        if !items.available().await {
            return;
        }
        if matches!(request, Request::Compact) {
            return self.compact(&active, player, id, &items).await;
        }
        let op = match request {
            Request::DepositAll | Request::DepositSlot(_) | Request::DepositCurrency(_) => {
                self.plan_deposit(&active, player, id, &items, &request)
                    .await
            }
            Request::WithdrawAmount(_) | Request::WithdrawItems(..) => {
                self.plan_withdraw(&active, player, id, &items, &request)
                    .await
            }
            Request::Compact => None,
        };
        if let Some(op) = op {
            self.carry_out(&active, player, &items, op, true).await;
        }
    }

    /// Runs a planned operation and tells the player how it ended, except for the message about
    /// success when `announce` is off. Returns whether everything changed hands.
    async fn carry_out(
        &self,
        active: &Active,
        player: &Player,
        items: &PlayerItems<'_>,
        mut op: Op,
        announce: bool,
    ) -> bool {
        let deposit = !op.planned.is_empty();
        let amount = active.unit.format(op.amount);
        let engine = Engine {
            bank: &PVault,
            journal: &self.store,
        };
        let outcome = engine.run(&mut op, Some(items), true).await;
        items.sync();
        tracing::info!(
            "{} {} {amount} (operation {}): {outcome:?}",
            player.get_name(),
            if deposit { "deposits" } else { "withdraws" },
            op.id
        );
        let complete = outcome == Outcome::Done { refunded: 0 };
        match outcome {
            Outcome::Done { refunded } => {
                self.mark_unsaved();
                let balance = self.balance(player).await.unwrap_or_default();
                if refunded > 0 {
                    let amount = active.unit.format(refunded);
                    self.tell(player, "withdraw.refunded", &[("amount", &amount)]);
                }
                if announce && refunded < op.amount {
                    let amount = active.unit.format(op.amount - refunded);
                    let key = if deposit {
                        "deposit.done"
                    } else {
                        "withdraw.done"
                    };
                    self.tell(player, key, &[("amount", &amount), ("balance", &balance)]);
                }
            }
            Outcome::Cancelled(reason) => match reason {
                Cancel::InventoryChanged => self.tell(player, "error.changed", &[]),
                Cancel::Insufficient(balance) => {
                    let balance = active.unit.format(balance);
                    self.tell(player, "withdraw.poor", &[("balance", &balance)]);
                }
                Cancel::Overflow => self.tell(player, "error.overflow", &[]),
                Cancel::Unavailable(_) => self.tell(player, "error.unavailable", &[]),
                Cancel::PlayerLeft | Cancel::NothingDone => {}
            },
            Outcome::Pending(_) => self.tell(player, "pending", &[]),
            Outcome::AwaitingPlayer => {}
            Outcome::Review(_) => self.tell(player, "review", &[("id", &op.id.to_string())]),
        }
        complete
    }

    /// Exchanges carried money for the same worth in fewer slots: a deposit followed by a
    /// withdrawal. Both are on record, so whatever interrupts this, the money is in the inventory
    /// or in the account. Only items that look exactly like what the bank hands out take part.
    async fn compact(&self, active: &Active, player: &Player, id: &str, items: &PlayerItems<'_>) {
        let currencies: Vec<&Currency> = active
            .config
            .withdrawable()
            .into_iter()
            .filter(|c| c.deposit && active.built.contains_key(&c.id))
            .collect();
        let kinds: Vec<(i64, u32)> = currencies
            .iter()
            .map(|c| (c.value, active.stack_size(c)))
            .collect();
        let mut have = vec![0u32; currencies.len()];
        let mut planned = Vec::new();
        for (slot, stack) in (0u32..).zip(items.slots().await) {
            let Some(stack) = stack else {
                continue;
            };
            let Some(currency) = active.config.resolve(&stack) else {
                continue;
            };
            let Some(kind) = currencies.iter().position(|c| c.id == currency.id) else {
                continue;
            };
            let plain = active
                .built
                .get(&currency.id)
                .is_some_and(|built| built.template.similar(&stack));
            if plain && items::normalised(&stack).await.as_ref() == Some(&stack) {
                have[kind] += stack.count;
                planned.push(Planned {
                    slot,
                    unit: currency.value,
                    currency: currency.id.clone(),
                    stack,
                });
            }
        }
        let counts = change::compact(&kinds, &have);
        let before = u64::try_from(planned.len()).unwrap_or(u64::MAX);
        let (after, _) = change::space(&kinds, &counts);
        if planned.is_empty() || (counts == have && after >= before) {
            return self.tell(player, "compact.nothing", &[]);
        }
        let gives = currencies
            .iter()
            .zip(&counts)
            .filter(|(_, count)| **count > 0)
            .filter_map(|(currency, count)| active.give(currency, *count))
            .collect();
        let Some(deposit) = Op::deposit(self.new_id(items).await, id.to_owned(), planned) else {
            return self.tell(player, "error.overflow", &[]);
        };
        match PVault.balance(id).await {
            Ok(balance) if balance.checked_add(deposit.amount).is_some() => {}
            Ok(_) => return self.tell(player, "error.overflow", &[]),
            Err(_) => return self.tell(player, "error.unavailable", &[]),
        }
        let amount = active.unit.format(deposit.amount);
        if !self.carry_out(active, player, items, deposit, false).await {
            return;
        }
        let withdrawal = Op::withdraw(self.new_id(items).await, id.to_owned(), gives);
        let complete = match withdrawal {
            Some(op) => self.carry_out(active, player, items, op, false).await,
            None => false,
        };
        if complete {
            let (before, after) = (before.to_string(), after.to_string());
            self.tell(
                player,
                "compact.done",
                &[("amount", &amount), ("before", &before), ("after", &after)],
            );
        } else {
            self.tell(player, "compact.banked", &[]);
        }
    }

    async fn new_id(&self, items: &PlayerItems<'_>) -> u64 {
        let marker = items.marker().await;
        self.ids.next(now_millis(), marker.begun.max(marker.ended))
    }

    async fn plan_deposit(
        &self,
        active: &Active,
        player: &Player,
        id: &str,
        items: &PlayerItems<'_>,
        request: &Request,
    ) -> Option<Op> {
        if let Request::DepositCurrency(name) = request
            && active.config.get(name).is_none()
        {
            self.tell(player, "deposit.unknown", &[("currency", name)]);
            return None;
        }
        let mut planned = Vec::new();
        for (slot, stack) in (0u32..).zip(items.slots().await) {
            let Some(stack) = stack else {
                continue;
            };
            let Some(currency) = active.config.resolve(&stack).filter(|c| c.deposit) else {
                continue;
            };
            let wanted = match request {
                Request::DepositSlot(only) => slot == *only,
                Request::DepositCurrency(name) => currency.id == *name,
                _ => true,
            };
            // Only take what could also be given back unchanged.
            if wanted && items::normalised(&stack).await.as_ref() == Some(&stack) {
                planned.push(Planned {
                    slot,
                    unit: currency.value,
                    currency: currency.id.clone(),
                    stack,
                });
            }
        }
        if planned.is_empty() {
            self.tell(player, "deposit.nothing", &[]);
            return None;
        }
        let op = Op::deposit(self.new_id(items).await, id.to_owned(), planned);
        // Asking first avoids taking items for a credit that cannot be made.
        match PVault.balance(id).await {
            Ok(balance) => {
                let fits = op
                    .as_ref()
                    .is_some_and(|op| balance.checked_add(op.amount).is_some());
                if !fits {
                    self.tell(player, "error.overflow", &[]);
                    return None;
                }
                op
            }
            Err(_) => {
                self.tell(player, "error.unavailable", &[]);
                None
            }
        }
    }

    async fn plan_withdraw(
        &self,
        active: &Active,
        player: &Player,
        id: &str,
        items: &PlayerItems<'_>,
        request: &Request,
    ) -> Option<Op> {
        let gives = match request {
            Request::WithdrawAmount(amount) => {
                let currencies = active.config.withdrawable();
                let values: Vec<i64> = currencies.iter().map(|c| c.value).collect();
                match change::make_change(*amount, &values) {
                    Ok(counts) => currencies
                        .iter()
                        .zip(counts)
                        .filter(|(_, count)| *count > 0)
                        .filter_map(|(currency, count)| active.give(currency, count))
                        .collect(),
                    Err(lower) => {
                        let lower = active.unit.format(lower);
                        self.tell(player, "withdraw.change", &[("amount", &lower)]);
                        return None;
                    }
                }
            }
            Request::WithdrawItems(name, count) => {
                let give = active
                    .config
                    .get(name)
                    .and_then(|currency| active.give(currency, *count));
                let Some(give) = give else {
                    self.tell(player, "withdraw.unknown", &[("currency", name)]);
                    return None;
                };
                vec![give]
            }
            _ => return None,
        };
        let wants: Vec<(&Stack, u32, u32)> = gives
            .iter()
            .map(|g: &Give| (&g.template, g.count, g.stack_size))
            .collect();
        if !change::fits(&items.slots().await, &wants) {
            self.tell(player, "withdraw.space", &[]);
            return None;
        }
        let op = Op::withdraw(self.new_id(items).await, id.to_owned(), gives);
        if op.is_none() {
            self.tell(player, "withdraw.invalid", &[]);
        }
        op
    }

    /// Hands out currency items without charging anyone. Returns how many arrived.
    pub async fn admin_give(
        &'static self,
        player: &Player,
        currency: &str,
        count: u32,
    ) -> Result<u32, String> {
        let active = self.active().ok_or("error.unavailable")?;
        let give = active
            .config
            .get(currency)
            .and_then(|currency| active.give(currency, count))
            .ok_or("withdraw.unknown")?;
        let _busy = self.lock(&id_of(player)).ok_or("error.busy")?;
        let items = PlayerItems::new(self, player);
        let mut rest = count;
        while rest > 0 {
            let size = rest.min(give.stack_size);
            let refused = items.give(give.template.with_count(size)).await.min(size);
            rest -= size - refused;
            if refused > 0 {
                break;
            }
        }
        items.sync();
        Ok(count - rest)
    }

    pub fn journal(&self) -> Vec<Op> {
        self.store
            .ops()
            .into_iter()
            .filter(|op| op.state != Phase::Settling)
            .collect()
    }

    pub async fn resolve(&self, id: u64) -> bool {
        let found = self
            .store
            .ops()
            .iter()
            .any(|op| op.id == id && op.state == Phase::Review);
        found && self.store.remove(id).await.is_ok()
    }

    fn mark_unsaved(&self) {
        guard(&self.unsaved_since).get_or_insert_with(now_millis);
    }

    pub async fn joined(&'static self, player: &Player) {
        let id = id_of(player);
        *guard(&self.sessions).entry(id.clone()).or_default() += 1;
        guard(&self.entities).insert(player.as_entity().get_id(), id.clone());
        if self.store.of_player(&id).is_empty() {
            return;
        }
        self.settle(player, &id).await;
    }

    /// Finishes and checks everything on record for a player who is online.
    async fn settle(&'static self, player: &Player, id: &str) {
        let Some(busy) = self.lock(id) else {
            // Something from their previous stay is still running. The timer tries again.
            return;
        };
        let items = PlayerItems::new(self, player);
        let engine = Engine {
            bank: &PVault,
            journal: &self.store,
        };
        let mut resumed = false;
        for mut op in self.store.of_player(id) {
            if !op.is_settled() {
                let outcome = engine.run(&mut op, Some(&items), false).await;
                tracing::warn!(
                    "resumed operation {} of {}: {outcome:?}",
                    op.id,
                    player.get_name()
                );
                resumed |= matches!(outcome, Outcome::Done { .. });
            }
        }
        let mut ops = self.store.of_player(id);
        let lines = engine
            .reconcile(&mut ops, &items, |least| self.ids.next(now_millis(), least))
            .await;
        for line in &lines {
            tracing::warn!("{}: {line}", player.get_name());
        }
        items.sync();
        drop(busy);
        if resumed || !lines.is_empty() {
            self.mark_unsaved();
            // No figures: with an offline mode server the player may not have logged in yet.
            self.tell(player, "pending.done", &[]);
        }
    }

    pub async fn left(&self, player: &Player) {
        let id = id_of(player);
        *guard(&self.sessions).entry(id.clone()).or_default() += 1;
        guard(&self.entities).retain(|_, owner| *owner != id);
        guard(&self.menus).remove(&id);
        guard(&self.forms).remove(&id);
        if self.is_busy(&id) {
            // Whether the save includes the running operation is decided by the marker later.
            return;
        }
        for mut op in self.store.of_player(&id) {
            if op.state == Phase::Settling && !op.left {
                op.left = true;
                let _ = self.store.put(&op).await;
            }
        }
    }

    /// Runs every few seconds.
    pub async fn tick(&'static self) {
        if self.active().is_none() {
            self.reload_logged().await;
            if self.active().is_none() {
                return;
            }
        }
        for mut op in self.store.ops() {
            if op.is_settled() || self.is_busy(&op.player) {
                continue;
            }
            if let Some(player) = self.player(&op.player) {
                self.settle(&player, &op.player.clone()).await;
            } else if !op.needs_player() {
                let Some(_busy) = self.lock(&op.player) else {
                    continue;
                };
                let engine = Engine {
                    bank: &PVault,
                    journal: &self.store,
                };
                let outcome = engine.run(&mut op, None::<&PlayerItems<'_>>, false).await;
                if !matches!(outcome, Outcome::Pending(_)) {
                    tracing::warn!("resumed operation {}: {outcome:?}", op.id);
                }
            }
        }
        self.save_if_due().await;
    }

    /// Asks the server to save, after which finished operations cannot be rolled back any more.
    async fn save_if_due(&self) {
        let wait = self
            .active()
            .map_or(0, |a| a.config.settings.save_after_seconds)
            * 1000;
        let due = guard(&self.unsaved_since).is_some_and(|since| now_millis() >= since + wait);
        if wait == 0 || !due {
            return;
        }
        *guard(&self.unsaved_since) = None;
        let finished: Vec<(Op, u64)> = self
            .store
            .ops()
            .into_iter()
            .filter(|op| op.state == Phase::Settling && self.is_online(&op.player))
            .map(|op| {
                let session = self.session(&op.player);
                (op, session)
            })
            .collect();
        if finished.is_empty() {
            return;
        }
        if let Err(error) = self.server.save_all().await {
            tracing::warn!("the server could not save, trying again later: {error}");
            self.mark_unsaved();
            return;
        }
        for (op, session) in finished {
            if self.session(&op.player) == session {
                let _ = self.store.remove(op.id).await;
            }
        }
    }
}

pub struct Carried {
    pub id: String,
    pub name: String,
    pub count: u32,
    pub worth: i64,
}

impl Active {
    fn give(&self, currency: &Currency, count: u32) -> Option<Give> {
        let built = self.built.get(&currency.id)?;
        Some(Give {
            currency: currency.id.clone(),
            template: built.template.clone(),
            count,
            unit: currency.value,
            stack_size: built.stack_size,
            before: 0,
        })
    }

    pub fn stack_size(&self, currency: &Currency) -> u32 {
        self.built
            .get(&currency.id)
            .map_or(1, |built| built.stack_size)
    }
}

/// The configured name, else the item's custom name without colours, else the currency id.
pub fn name_of(currency: &Currency) -> String {
    if let Some(name) = &currency.name {
        return name.clone();
    }
    currency
        .template
        .components
        .get("minecraft:custom_name")
        .map(text::plain)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| currency.id.clone())
}

/// Parses what follows `/bank withdraw`, telling the player when it makes no sense.
pub fn read_withdraw(state: &State, player: &Player, input: &str) -> Option<Request> {
    let digits = state.active().map_or(0, |active| active.unit.digits);
    match request::withdraw(input, digits) {
        Ok(request::Withdraw::Amount(amount)) => Some(Request::WithdrawAmount(amount)),
        Ok(request::Withdraw::Items { currency, count }) => {
            Some(Request::WithdrawItems(currency, count))
        }
        Err(money::ParseError::TooPrecise) => {
            state.tell(player, "withdraw.precise", &[]);
            None
        }
        Err(_) => {
            state.tell(player, "withdraw.invalid", &[]);
            None
        }
    }
}
