//! The chest menu for Java players.
//!
//! No item ever enters this menu. Every click is cancelled, icons carry a tag that makes them
//! worthless, and "putting money in" means clicking it where it lies in the player's inventory.
//! So closing the menu, dragging, number keys or a disconnect have nothing to lose or duplicate.

use std::collections::BTreeMap;
use std::sync::Arc;

use physical_economy_core::nbt::{BUTTON_TAG, Nbt, Stack};
use physical_economy_core::text;
use pumpkin_plugin_api::common::ClickType;
use pumpkin_plugin_api::events::{EventRef, InventoryClickEvent};
use pumpkin_plugin_api::gui::Gui;
use pumpkin_plugin_api::inventory_wit::Inventory;
use pumpkin_plugin_api::player::Player;
use pumpkin_plugin_api::screens_wit::Screen;
use pumpkin_plugin_api::text::TextComponent;

use crate::service::{self, Request, State, guard, id_of};
use crate::{creative, items};

// Icons are items that already existed in 1.7.2, so translated clients show the real thing.
const SIZE: u32 = 54;
const FIRST_CURRENCY: u32 = 27;
const CURRENCY_SLOTS: usize = 18;

pub struct Menu {
    inventory: Arc<Inventory>,
}

fn icon(item: &str, button: &str, name: &str, lore: &[String]) -> Stack {
    tagged(Stack::plain(item, 1), button, Some(name), lore)
}

fn tagged(mut stack: Stack, button: &str, name: Option<&str>, lore: &[String]) -> Stack {
    let mut set = |key: &str, value| stack.components.insert(format!("minecraft:{key}"), value);
    // Replaces the currency's own data as well.
    set(
        "custom_data",
        Nbt::Compound(BTreeMap::from([(
            BUTTON_TAG.into(),
            Nbt::String(button.into()),
        )])),
    );
    if let Some(name) = name {
        set("custom_name", text::component(name));
    }
    set(
        "lore",
        Nbt::List(lore.iter().map(|line| text::component(line)).collect()),
    );
    stack
}

async fn icons(state: &State, player: &Player) -> Vec<(u32, Stack)> {
    let Some(active) = state.active() else {
        return Vec::new();
    };
    let t = |key: &str, values: &[(&str, &str)]| state.text(Some(player), key, values);
    let balance = state.balance(player).await.unwrap_or_else(|| "?".into());
    let carried = state.carried(player).await;
    let total = carried
        .iter()
        .fold(0i64, |sum, entry| sum.saturating_add(entry.worth));
    let total = active.unit.format(total);

    let mut breakdown = vec![t("menu.deposit_all.lore", &[("amount", &total)])];
    breakdown.extend(carried.iter().map(|entry| {
        let (count, amount) = (entry.count.to_string(), active.unit.format(entry.worth));
        t(
            "carried.line",
            &[
                ("count", &count),
                ("name", &entry.name),
                ("amount", &amount),
            ],
        )
    }));

    let mut out: Vec<(u32, Stack)> = (0..9)
        .chain(18..27)
        .chain(45..SIZE)
        .map(|slot| (slot, icon("gray_stained_glass_pane", "none", " ", &[])))
        .collect();
    out.extend([
        (
            4,
            icon(
                "ender_chest",
                "none",
                &t("menu.balance", &[]),
                &[t("menu.balance.lore", &[("balance", &balance)])],
            ),
        ),
        (
            11,
            icon("hopper", "all", &t("menu.deposit_all", &[]), &breakdown),
        ),
        (
            13,
            icon(
                "chest",
                "none",
                &t("menu.deposit_slot", &[]),
                &[t("menu.deposit_slot.lore", &[])],
            ),
        ),
        (
            15,
            icon(
                "name_tag",
                "amount",
                &t("menu.amount", &[]),
                &[t("menu.amount.lore", &[])],
            ),
        ),
        (
            22,
            icon(
                "anvil",
                "compact",
                &t("menu.compact", &[]),
                &[t("menu.compact.lore", &[])],
            ),
        ),
        (49, icon("redstone", "close", &t("menu.close", &[]), &[])),
    ]);
    let currencies = active.config.withdrawable();
    for (slot, currency) in (FIRST_CURRENCY..).zip(currencies.iter().take(CURRENCY_SLOTS)) {
        let most = active.stack_size(currency);
        let (some, all) = (most.min(16).to_string(), most.to_string());
        let lore = [
            t(
                "menu.withdraw.value",
                &[("amount", &active.unit.format(currency.value))],
            ),
            t("menu.withdraw.left", &[]),
            t("menu.withdraw.right", &[("count", &some)]),
            t("menu.withdraw.shift", &[("count", &all)]),
        ];
        let button = format!("w:{}", currency.id);
        out.push((
            slot,
            tagged(currency.template.clone(), &button, None, &lore),
        ));
    }
    out
}

async fn fill(state: &State, player: &Player, inventory: &Inventory) {
    let mut wanted: BTreeMap<u32, Stack> = icons(state, player).await.into_iter().collect();
    // Later entries replaced the filler underneath them.
    for slot in 0..SIZE {
        let item = wanted.remove(&slot).as_ref().and_then(items::to_item);
        inventory.set_item(slot, item).await;
    }
}

pub async fn open(state: &'static State, player: &Player) {
    let title = service::component(&state.text(Some(player), "menu.title", &[]));
    let gui = Gui::new(Screen::Generic9x6, title);
    gui.set_allow_grab_items(false).await;
    gui.set_allow_put_items(false).await;
    let inventory = Arc::new(gui.get_inventory().await);
    fill(state, player, &inventory).await;
    // Opening closes the previous screen, whose close event would remove a new entry.
    player.open_gui(gui).await;
    if player.has_open_inventory() {
        guard(&state.menus).insert(id_of(player), Menu { inventory });
    }
}

pub async fn refresh(state: &'static State, player: &Player) {
    let inventory = guard(&state.menus)
        .get(&id_of(player))
        .map(|menu| menu.inventory.clone());
    if let Some(inventory) = inventory {
        fill(state, player, &inventory).await;
        player.get_inventory().sync();
    }
}

enum Action {
    Start(Request),
    TypeAmount,
    Close,
}

fn action(state: &State, button: &str, click: ClickType) -> Option<Action> {
    if !matches!(
        click,
        ClickType::Left | ClickType::Right | ClickType::ShiftLeft | ClickType::ShiftRight
    ) {
        return None;
    }
    match button {
        "all" => Some(Action::Start(Request::DepositAll)),
        "compact" => Some(Action::Start(Request::Compact)),
        "amount" => Some(Action::TypeAmount),
        "close" => Some(Action::Close),
        _ => {
            let id = button.strip_prefix("w:")?;
            let active = state.active()?;
            let most = active.stack_size(active.config.get(id)?);
            let count = match click {
                ClickType::Left => 1,
                ClickType::Right => most.min(16),
                _ => most,
            };
            Some(Action::Start(Request::WithdrawItems(id.to_owned(), count)))
        }
    }
}

/// Inventory slot of a slot number in the open window: main inventory first, then the hotbar.
fn own_slot(slot: i16) -> Option<u32> {
    match u32::try_from(slot).ok()?.checked_sub(SIZE)? {
        main @ 0..27 => Some(main + 9),
        hotbar @ 27..36 => Some(hotbar - 27),
        _ => None,
    }
}

pub async fn clicked(state: &'static State, event: &EventRef<'_, InventoryClickEvent>) {
    let Ok(mut click) = event.get() else {
        return;
    };
    let id = id_of(&click.player);
    let open = guard(&state.menus).contains_key(&id);
    if !open {
        if state.is_busy(&id) || creative::copies_money(state, &click).await {
            click.cancelled = true;
            let _ = event.set(click);
        }
        return;
    }
    if !matches!(click.window_type, Some(Screen::Generic9x6)) {
        guard(&state.menus).remove(&id);
        return;
    }

    let mut next = None;
    if let Some(item) = &click.clicked_item
        && let Some(stack) = items::to_stack(item).await
    {
        next = match (stack.button(), own_slot(click.slot)) {
            (Some(button), None) => action(state, button, click.click_type),
            (None, Some(slot))
                if matches!(click.click_type, ClickType::Left | ClickType::ShiftLeft) =>
            {
                Some(Action::Start(Request::DepositSlot(slot)))
            }
            _ => None,
        };
    }
    click.cancelled = true;
    let _ = event.set(click);

    // The event holds up the player's connection, so everything else happens afterwards.
    let Some(next) = next else {
        return;
    };
    let Some(player) = state.player(&id) else {
        return;
    };
    match next {
        Action::Start(request) => state.start(player, request).await,
        Action::TypeAmount | Action::Close => {
            let ask = matches!(next, Action::TypeAmount);
            pumpkin_plugin_api::scheduler::schedule_delayed_task(1, move |_| async move {
                guard(&state.menus).remove(&id);
                player.close_inventory().await;
                if ask {
                    let text = state.text(Some(&player), "menu.amount.chat", &[]);
                    let prompt: TextComponent =
                        service::component(&text).click_suggest_command("/bank withdraw ");
                    player.send_system_message(prompt, false);
                }
            });
        }
    }
}
