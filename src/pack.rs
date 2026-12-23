//! Offers the configured Java resource pack.
//!
//! The client's version is not checked: asking for it would tie the plugin to one server build.

use pumpkin_plugin_api::player::{JavaResourcePack, Player};
use pumpkin_plugin_api::uuid::Uuid;

use crate::service::{State, component};

/// Fixed, so sending an update replaces the old pack instead of adding a second one.
const PACK_ID: Uuid = Uuid {
    high: 0x7068_7973_6963_4c65,
    low: 0x8563_6f6e_6f6d_7931,
};

/// `asked` is set when the player wants the pack and deserves an answer.
pub async fn send(state: &State, player: &Player, asked: bool) {
    let (Some(active), Some(java)) = (state.active(), player.as_java()) else {
        return;
    };
    let pack = &active.config.resource_pack;
    if !pack.enabled {
        if asked {
            state.tell(player, "pack.none", &[]);
        }
        return;
    }
    java.send_resource_pack(JavaResourcePack {
        id: PACK_ID,
        url: pack.url.clone(),
        hash: pack.sha1.to_lowercase(),
        forced: pack.required,
        prompt_message: (!pack.prompt.is_empty()).then(|| component(&pack.prompt)),
    })
    .await;
}
