//! Physical items as money, on top of PVault balances. See README.md.

use std::path::PathBuf;

use pumpkin_plugin_api::events::{
    BedrockFormResponseEvent, EntityPickupItemEvent, EventHandler, EventPriority, EventRef,
    InventoryClickEvent, InventoryCloseEvent, InventoryOpenEvent, PlayerDropItemEvent,
    PlayerJoinEvent, PlayerLeaveEvent, PlayerSwapHandsEvent,
};
use pumpkin_plugin_api::{
    Context, Plugin, PluginMetadata, Result, Server, permissions, register_plugin, scheduler,
};

mod bank;
mod commands;
mod creative;
mod forms;
mod items;
mod menu;
mod pack;
mod permission;
mod service;
mod store;

use service::{guard, id_of, state};

pub const NAME: &str = "PhysicalEconomy";
const TICKS_BETWEEN_CHECKS: u64 = 100;

struct PhysicalEconomy;

impl Plugin for PhysicalEconomy {
    fn new() -> Self {
        Self
    }

    fn metadata(&self) -> PluginMetadata {
        PluginMetadata {
            name: NAME.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            authors: vec![env!("CARGO_PKG_AUTHORS").into()],
            description: env!("CARGO_PKG_DESCRIPTION").into(),
            dependencies: vec![pvault_ipc::PLUGIN_NAME.into()],
            permissions: vec![
                permissions::FS_READ_DATA.into(),
                permissions::FS_WRITE_DATA.into(),
            ],
        }
    }

    async fn on_load(&self, context: Context) -> Result<()> {
        let folder = PathBuf::from(context.get_data_folder());
        let state = service::install(context.get_server(), folder)?;
        permission::register(&context)?;
        commands::register(&context).await;

        context.register_event_handler(Join, EventPriority::Lowest, true);
        context.register_event_handler(Leave, EventPriority::Highest, true);
        context.register_event_handler(Click, EventPriority::Lowest, true);
        context.register_event_handler(Close, EventPriority::Normal, true);
        context.register_event_handler(OpenOther, EventPriority::Normal, true);
        context.register_event_handler(Drop, EventPriority::Lowest, true);
        context.register_event_handler(SwapHands, EventPriority::Lowest, true);
        context.register_event_handler(Pickup, EventPriority::Lowest, true);
        context.register_event_handler(FormAnswer, EventPriority::Normal, false);

        let server = context.get_server();
        creative::register(context);

        state.reload_logged().await;
        for player in server.get_all_players() {
            creative::joined(&player);
            state.joined(&player).await;
        }
        scheduler::schedule_repeating_task(TICKS_BETWEEN_CHECKS, TICKS_BETWEEN_CHECKS, |_| async {
            if let Some(state) = service::state() {
                state.tick().await;
            }
        });
        Ok(())
    }
}

struct Join;
struct Leave;
struct Click;
struct Close;
struct OpenOther;
struct Drop;
struct SwapHands;
struct Pickup;
struct FormAnswer;

impl EventHandler<PlayerJoinEvent> for Join {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerJoinEvent>) {
        if let (Some(state), Ok(event)) = (state(), event.get()) {
            creative::joined(&event.player);
            state.joined(&event.player).await;
            pack::send(state, &event.player, false).await;
        }
    }
}

impl EventHandler<PlayerLeaveEvent> for Leave {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerLeaveEvent>) {
        if let (Some(state), Ok(event)) = (state(), event.get()) {
            creative::left(&id_of(&event.player));
            state.left(&event.player).await;
        }
    }
}

impl EventHandler<InventoryClickEvent> for Click {
    async fn handle(&self, _server: Server, event: EventRef<'_, InventoryClickEvent>) {
        if let Some(state) = state() {
            menu::clicked(state, &event).await;
        }
    }
}

impl EventHandler<InventoryCloseEvent> for Close {
    async fn handle(&self, _server: Server, event: EventRef<'_, InventoryCloseEvent>) {
        if let (Some(state), Ok(event)) = (state(), event.get()) {
            guard(&state.menus).remove(&id_of(&event.player));
        }
    }
}

/// Fired for real containers but not for our menu, so whatever opens now replaces it.
impl EventHandler<InventoryOpenEvent> for OpenOther {
    async fn handle(&self, _server: Server, event: EventRef<'_, InventoryOpenEvent>) {
        if let (Some(state), Ok(event)) = (state(), event.get()) {
            guard(&state.menus).remove(&id_of(&event.player));
        }
    }
}

impl EventHandler<PlayerDropItemEvent> for Drop {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerDropItemEvent>) {
        if let (Some(state), Ok(mut data)) = (state(), event.get())
            && state.is_busy(&id_of(&data.player))
            && !state.is_dropping()
        {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

impl EventHandler<PlayerSwapHandsEvent> for SwapHands {
    async fn handle(&self, _server: Server, event: EventRef<'_, PlayerSwapHandsEvent>) {
        if let (Some(state), Ok(mut data)) = (state(), event.get())
            && state.is_busy(&id_of(&data.player))
        {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

impl EventHandler<EntityPickupItemEvent> for Pickup {
    async fn handle(&self, _server: Server, event: EventRef<'_, EntityPickupItemEvent>) {
        if let (Some(state), Ok(mut data)) = (state(), event.get())
            && state.is_busy_entity(data.entity_id)
        {
            data.cancelled = true;
            let _ = event.set(data);
        }
    }
}

impl EventHandler<BedrockFormResponseEvent> for FormAnswer {
    async fn handle(&self, _server: Server, event: EventRef<'_, BedrockFormResponseEvent>) {
        if let (Some(state), Ok(event)) = (state(), event.get()) {
            forms::answered(state, event.player, event.form_id, event.response_data).await;
        }
    }
}

register_plugin!(PhysicalEconomy);
