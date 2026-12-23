//! Keeps creative mode clients from inventing money.
//!
//! A creative client tells the server what lies in a slot, components included, and the server
//! believes it. The creative event only names the item, so the raw packet is searched just before
//! it. Watching packets costs a call for each one, so it starts when someone enters creative mode.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use physical_economy_core::currency::CreativeGuard;
use pumpkin_plugin_api::common::{ClickType, GameMode};
use pumpkin_plugin_api::events::{
    EventHandler, EventPriority, EventRef, InventoryClickEvent, InventoryCreativeEvent,
    PacketReceivedEvent, PlayerGamemodeChangeEvent,
};
use pumpkin_plugin_api::player::Player;
use pumpkin_plugin_api::{Context, Server, scheduler};

use crate::items;
use crate::service::{State, guard, id_of, state};

static CONTEXT: OnceLock<Context> = OnceLock::new();
static WATCHING: AtomicBool = AtomicBool::new(false);
/// Players whose latest packet mentions a currency.
static SUSPECTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

struct Packet;
struct Slot;
struct ModeChange;

pub fn register(context: Context) {
    context.register_event_handler(Slot, EventPriority::Lowest, true);
    context.register_event_handler(ModeChange, EventPriority::Normal, false);
    let _ = CONTEXT.set(context);
}

fn mode(state: &State) -> CreativeGuard {
    state.active().map_or(CreativeGuard::All, |active| {
        active.config.settings.creative_guard
    })
}

/// Starts watching packets. Until that has happened, every creative item is refused.
fn watch() {
    scheduler::schedule_delayed_task(1, |_| async {
        if let Some(context) = CONTEXT.get()
            && !WATCHING.swap(true, Ordering::SeqCst)
        {
            context.register_event_handler(Packet, EventPriority::Highest, true);
            tracing::info!("someone is in creative mode: checking what creative clients send");
        }
    });
}

pub fn joined(player: &Player) {
    if matches!(player.get_gamemode(), GameMode::Creative) && !WATCHING.load(Ordering::SeqCst) {
        watch();
    }
}

pub fn left(id: &str) {
    guard(&SUSPECTS).remove(id);
}

impl EventHandler<PlayerGamemodeChangeEvent> for ModeChange {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerGamemodeChangeEvent>) {
        if let Ok(event) = event.get()
            && matches!(event.new_gamemode, GameMode::Creative)
            && !WATCHING.load(Ordering::SeqCst)
        {
            watch();
        }
    }
}

impl EventHandler<PacketReceivedEvent> for Packet {
    async fn handle(&self, _server: Server, event: EventRef<'_, PacketReceivedEvent>) {
        let (Some(active), Ok(event)) = (state().and_then(State::active), event.get()) else {
            return;
        };
        // The packet number differs between server versions, so none is assumed: the creative
        // event, if this packet causes one, follows before the player's next packet.
        let suspect = active.config.mentions_currency(&event.raw_payload);
        let mut suspects = guard(&SUSPECTS);
        if suspect {
            suspects.insert(id_of(&event.player));
        } else if !suspects.is_empty() {
            suspects.remove(&id_of(&event.player));
        }
    }
}

impl EventHandler<InventoryCreativeEvent> for Slot {
    async fn handle(&self, _server: Server, event: EventRef<'_, InventoryCreativeEvent>) {
        let (Some(state), Ok(mut data)) = (state(), event.get()) else {
            return;
        };
        // Emptying a slot is always fine.
        if mode(state) == CreativeGuard::Off
            || data.item_count == 0
            || data.item_id.ends_with("air")
        {
            return;
        }
        let watching = WATCHING.load(Ordering::SeqCst);
        let forbidden = state
            .active()
            .is_none_or(|a| a.config.creative_forbids(&data.item_id));
        if watching && !forbidden && !guard(&SUSPECTS).contains(&id_of(&data.player)) {
            return;
        }
        if !watching {
            watch();
        }
        tracing::warn!(
            "refused {}x {} from creative client {}",
            data.item_count,
            data.item_id,
            data.player.get_name()
        );
        state.tell(&data.player, "error.creative_item", &[]);
        // The client already shows the item, so send it the truth.
        let player = state.player(&id_of(&data.player));
        data.cancelled = true;
        let _ = event.set(data);
        if let Some(player) = player {
            scheduler::schedule_delayed_task(1, move |_| async move {
                player.get_inventory().sync();
            });
        }
    }
}

/// Middle click and middle drag copy whole stacks in creative mode, server side.
pub async fn copies_money(state: &State, click: &InventoryClickEvent) -> bool {
    if !matches!(click.click_type, ClickType::Middle)
        || !matches!(click.player.get_gamemode(), GameMode::Creative)
        || mode(state) == CreativeGuard::Off
    {
        return false;
    }
    let Some(active) = state.active() else {
        return true;
    };
    for item in [&click.clicked_item, &click.cursor].into_iter().flatten() {
        if item.get_count().await > 0
            && items::to_stack(item)
                .await
                .is_none_or(|stack| active.config.holds_currency(&stack))
        {
            return true;
        }
    }
    false
}
