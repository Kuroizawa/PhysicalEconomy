//! Conversions between the server's items and [`Stack`], and the player's inventory.

use std::collections::BTreeMap;

use physical_economy_core::nbt::{Nbt, Stack};
use physical_economy_core::txn::{Items, Marker};
use pumpkin_plugin_api::common::{NbtEntry, NbtTag, NbtTree};
use pumpkin_plugin_api::inventory_wit::Inventory;
use pumpkin_plugin_api::item_stack::ItemStack;
use pumpkin_plugin_api::player::Player;

use crate::service::{self, State};

const DATA_NAMESPACE: &str = "physicaleconomy";
const MARKER_KEY: &str = "marker";
/// Hotbar and main inventory. Armour and offhand are left alone.
pub const SLOTS: u32 = 36;

fn index(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn push(tags: &mut Vec<NbtTag>, nbt: &Nbt) -> u32 {
    let tag = match nbt {
        Nbt::Byte(v) => NbtTag::Byte(*v),
        Nbt::Short(v) => NbtTag::Short(*v),
        Nbt::Int(v) => NbtTag::Int(*v),
        Nbt::Long(v) => NbtTag::Long(*v),
        Nbt::Float(v) => NbtTag::Float(*v),
        Nbt::Double(v) => NbtTag::Double(*v),
        Nbt::ByteArray(v) => NbtTag::ByteArray(v.clone()),
        Nbt::String(v) => NbtTag::StringTag(v.clone()),
        Nbt::IntArray(v) => NbtTag::IntArray(v.clone()),
        Nbt::LongArray(v) => NbtTag::LongArray(v.clone()),
        Nbt::List(list) => NbtTag::ListTag(list.iter().map(|item| push(tags, item)).collect()),
        Nbt::Compound(map) => NbtTag::Compound(
            map.iter()
                .map(|(key, value)| NbtEntry {
                    key: key.clone(),
                    value: push(tags, value),
                })
                .collect(),
        ),
    };
    tags.push(tag);
    index(tags.len() - 1)
}

pub fn to_tree(nbt: &Nbt) -> NbtTree {
    let mut tags = Vec::new();
    let root = push(&mut tags, nbt);
    NbtTree { root, tags }
}

fn read(tree: &NbtTree, at: u32, depth: u32) -> Option<Nbt> {
    // The server limits nesting to 512, this only guards against a cyclic tree.
    if depth > 512 {
        return None;
    }
    Some(match tree.tags.get(at as usize)? {
        NbtTag::Byte(v) => Nbt::Byte(*v),
        NbtTag::Short(v) => Nbt::Short(*v),
        NbtTag::Int(v) => Nbt::Int(*v),
        NbtTag::Long(v) => Nbt::Long(*v),
        NbtTag::Float(v) => Nbt::Float(*v),
        NbtTag::Double(v) => Nbt::Double(*v),
        NbtTag::ByteArray(v) => Nbt::ByteArray(v.clone()),
        NbtTag::StringTag(v) => Nbt::String(v.clone()),
        NbtTag::IntArray(v) => Nbt::IntArray(v.clone()),
        NbtTag::LongArray(v) => Nbt::LongArray(v.clone()),
        NbtTag::ListTag(list) => Nbt::List(
            list.iter()
                .map(|item| read(tree, *item, depth + 1))
                .collect::<Option<_>>()?,
        ),
        NbtTag::Compound(entries) => Nbt::Compound(
            entries
                .iter()
                .map(|entry| Some((entry.key.clone(), read(tree, entry.value, depth + 1)?)))
                .collect::<Option<BTreeMap<_, _>>>()?,
        ),
    })
}

pub fn from_tree(tree: &NbtTree) -> Option<Nbt> {
    read(tree, tree.root, 0)
}

pub async fn to_stack(item: &ItemStack) -> Option<Stack> {
    let tree = item.to_nbt().await.ok()??;
    Stack::from_nbt(from_tree(&tree)?)
}

pub fn to_item(stack: &Stack) -> Option<ItemStack> {
    ItemStack::from_nbt(&to_tree(&stack.to_nbt()))
}

/// The form the server saves an item in, or `None` when it does not survive being rebuilt.
pub async fn normalised(stack: &Stack) -> Option<Stack> {
    let first = to_stack(&to_item(stack)?).await?;
    let second = to_stack(&to_item(&first)?).await?;
    (first == second && first.id == stack.id && first.count == stack.count).then_some(first)
}

pub async fn stacks(inventory: &Inventory) -> Vec<Option<Stack>> {
    let mut out = Vec::with_capacity(SLOTS as usize);
    for slot in 0..SLOTS {
        out.push(match inventory.get_item(slot) {
            // Something that cannot be read still occupies its slot.
            Some(item) => Some(
                to_stack(&item)
                    .await
                    .unwrap_or_else(|| Stack::plain("air", 64)),
            ),
            None => None,
        });
    }
    out
}

/// One player's inventory during one stay on the server.
pub struct PlayerItems<'a> {
    state: &'a State,
    player: &'a Player,
    id: String,
    session: u64,
    inventory: Inventory,
}

impl<'a> PlayerItems<'a> {
    pub fn new(state: &'a State, player: &'a Player) -> Self {
        let id = service::id_of(player);
        Self {
            state,
            player,
            session: state.session(&id),
            id,
            inventory: player.get_inventory().as_inventory(),
        }
    }

    pub fn sync(&self) {
        self.player.get_inventory().sync();
    }
}

impl Items for PlayerItems<'_> {
    async fn available(&self) -> bool {
        self.state.session(&self.id) == self.session && self.state.is_online(&self.id)
    }

    async fn marker(&self) -> Marker {
        let data = self
            .player
            .as_entity()
            .get_custom_data(DATA_NAMESPACE, MARKER_KEY);
        match data.as_ref().and_then(from_tree) {
            Some(Nbt::LongArray(v)) if v.len() == 3 => Marker {
                begun: v[0].cast_unsigned(),
                ended: v[1].cast_unsigned(),
                leftover: v[2],
            },
            _ => Marker::default(),
        }
    }

    async fn set_marker(&self, marker: Marker) {
        let value = Nbt::LongArray(vec![
            marker.begun.cast_signed(),
            marker.ended.cast_signed(),
            marker.leftover,
        ]);
        self.player
            .as_entity()
            .set_custom_data(DATA_NAMESPACE, MARKER_KEY, &to_tree(&value));
    }

    async fn slots(&self) -> Vec<Option<Stack>> {
        stacks(&self.inventory).await
    }

    async fn take(&self, slot: u32) -> Option<Stack> {
        let item = self.inventory.remove_item(slot).await?;
        let stack = to_stack(&item).await;
        if stack.is_none() {
            self.inventory.set_item(slot, Some(item)).await;
        }
        stack
    }

    async fn put_back(&self, slot: u32, stack: Stack) {
        let Some(item) = to_item(&stack) else {
            // Planned stacks were checked to survive this, so it cannot normally happen.
            tracing::error!("could not rebuild {stack:?} for player {}", self.id);
            return;
        };
        if self.inventory.get_item(slot).is_none() {
            self.inventory.set_item(slot, Some(item)).await;
        } else if let Some(rest) = self.inventory.add_item(item).await {
            self.state.drop_for(self.player, rest).await;
        }
    }

    async fn give(&self, stack: Stack) -> u32 {
        let Some(item) = to_item(&stack) else {
            return stack.count;
        };
        match self.inventory.add_item(item).await {
            Some(rest) => u32::from(rest.get_count().await),
            None => 0,
        }
    }
}
