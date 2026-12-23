//! A small owned NBT tree plus the loose comparisons used by currency conditions.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Floats are journalled by bit pattern: JSON cannot carry NaN or infinities.
fn f32_bits<S: Serializer>(value: &f32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u32(value.to_bits())
}
fn f32_from<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    u32::deserialize(d).map(f32::from_bits)
}
fn f64_bits<S: Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u64(value.to_bits())
}
fn f64_from<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    u64::deserialize(d).map(f64::from_bits)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    #[serde(serialize_with = "f32_bits", deserialize_with = "f32_from")]
    Float(f32),
    #[serde(serialize_with = "f64_bits", deserialize_with = "f64_from")]
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(Vec<Nbt>),
    Compound(BTreeMap<String, Nbt>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Nbt {
    fn integer(&self) -> Option<i64> {
        match self {
            Self::Byte(v) => Some(i64::from(*v)),
            Self::Short(v) => Some(i64::from(*v)),
            Self::Int(v) => Some(i64::from(*v)),
            Self::Long(v) => Some(*v),
            _ => None,
        }
    }

    fn float(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(f64::from(*v)),
            Self::Double(v) => Some(*v),
            _ => None,
        }
    }

    fn elements(&self) -> Option<Vec<Self>> {
        match self {
            Self::List(v) => Some(v.clone()),
            Self::ByteArray(v) => Some(v.iter().map(|x| Self::Byte(*x)).collect()),
            Self::IntArray(v) => Some(v.iter().map(|x| Self::Int(*x)).collect()),
            Self::LongArray(v) => Some(v.iter().map(|x| Self::Long(*x)).collect()),
            _ => None,
        }
    }

    /// Whether every part of `self` (the condition) is present in `actual`.
    ///
    /// Compounds match as a subset, lists must be equal, numbers compare by value.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::float_cmp
    )]
    pub fn is_subset_of(&self, actual: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.integer(), actual.integer()) {
            return a == b;
        }
        match (self.float(), actual.float()) {
            // TOML gives doubles, most components store floats.
            (Some(a), Some(b)) => return a as f32 == b as f32,
            (Some(a), None) => return actual.integer().is_some_and(|b| a == b as f64),
            (None, Some(b)) => return self.integer().is_some_and(|a| a as f64 == b),
            (None, None) => {}
        }
        if let (Some(a), Some(b)) = (self.elements(), actual.elements()) {
            return a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a.is_subset_of(b));
        }
        match (self, actual) {
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Compound(a), Self::Compound(b)) => a
                .iter()
                .all(|(key, value)| b.get(key).is_some_and(|other| value.is_subset_of(other))),
            _ => false,
        }
    }

    /// Calls `found` with every string in here, and with every key when `keys` is set.
    pub fn each_text<'a>(&'a self, keys: bool, found: &mut impl FnMut(&'a str)) {
        match self {
            Self::String(text) => found(text),
            Self::List(list) => {
                for item in list {
                    item.each_text(keys, found);
                }
            }
            Self::Compound(map) => {
                for (key, value) in map {
                    if keys {
                        found(key);
                    }
                    value.each_text(keys, found);
                }
            }
            _ => {}
        }
    }

    /// Number of leaf values, used to rank how specific a condition is.
    #[must_use]
    pub fn leaves(&self) -> usize {
        match self {
            Self::Compound(map) => map.values().map(Self::leaves).sum::<usize>().max(1),
            Self::List(list) => list.iter().map(Self::leaves).sum::<usize>().max(1),
            _ => 1,
        }
    }

    /// Merges `other` into `self`; compounds merge recursively, anything else is replaced.
    pub fn merge(&mut self, other: &Self) {
        match (self, other) {
            (Self::Compound(a), Self::Compound(b)) => {
                for (key, value) in b {
                    match a.get_mut(key) {
                        Some(existing) => existing.merge(value),
                        None => {
                            a.insert(key.clone(), value.clone());
                        }
                    }
                }
            }
            (target, other) => *target = other.clone(),
        }
    }

    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(v) => Self::String(v.clone()),
            toml::Value::Integer(v) => i32::try_from(*v).map_or(Self::Long(*v), Self::Int),
            toml::Value::Float(v) => Self::Double(*v),
            toml::Value::Boolean(v) => Self::Byte(i8::from(*v)),
            toml::Value::Datetime(v) => Self::String(v.to_string()),
            toml::Value::Array(v) => Self::List(v.iter().map(Self::from_toml).collect()),
            toml::Value::Table(v) => Self::from_table(v),
        }
    }

    #[must_use]
    pub fn from_table(table: &toml::Table) -> Self {
        Self::Compound(
            table
                .iter()
                .map(|(key, value)| (key.clone(), Self::from_toml(value)))
                .collect(),
        )
    }
}

/// An item stack as seen through its saved form: id, count and the changed components.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stack {
    pub id: String,
    pub count: u32,
    #[serde(default)]
    pub components: BTreeMap<String, Nbt>,
}

/// Custom data key that marks menu icons. Such a stack is never money.
pub const BUTTON_TAG: &str = "physicaleconomy_button";

impl Stack {
    #[must_use]
    pub fn plain(id: &str, count: u32) -> Self {
        Self {
            id: namespaced(id),
            count,
            components: BTreeMap::new(),
        }
    }

    /// Same item and components, ignoring the count.
    #[must_use]
    pub fn similar(&self, other: &Self) -> bool {
        self.id == other.id && self.components == other.components
    }

    #[must_use]
    pub fn with_count(&self, count: u32) -> Self {
        Self {
            count,
            ..self.clone()
        }
    }

    #[must_use]
    pub fn button(&self) -> Option<&str> {
        match self.components.get("minecraft:custom_data") {
            Some(Nbt::Compound(data)) => match data.get(BUTTON_TAG) {
                Some(Nbt::String(button)) => Some(button),
                _ => None,
            },
            _ => None,
        }
    }

    #[must_use]
    pub fn from_nbt(nbt: Nbt) -> Option<Self> {
        let Nbt::Compound(mut root) = nbt else {
            return None;
        };
        let Some(Nbt::String(id)) = root.remove("id") else {
            return None;
        };
        let count = match root.get("count") {
            Some(count) => u32::try_from(count.integer()?).ok()?,
            None => 1,
        };
        let components = match root.remove("components") {
            Some(Nbt::Compound(map)) => map
                .into_iter()
                .map(|(key, value)| (namespaced(&key), value))
                .collect(),
            _ => BTreeMap::new(),
        };
        Some(Self {
            id: namespaced(&id),
            count,
            components,
        })
    }

    #[must_use]
    pub fn to_nbt(&self) -> Nbt {
        let count = i32::try_from(self.count).unwrap_or(i32::MAX);
        Nbt::Compound(BTreeMap::from([
            ("id".to_owned(), Nbt::String(self.id.clone())),
            ("count".to_owned(), Nbt::Int(count)),
            (
                "components".to_owned(),
                Nbt::Compound(self.components.clone()),
            ),
        ]))
    }
}

/// Adds the `minecraft:` namespace when none is given. `!name` marks a removed component.
#[must_use]
pub fn namespaced(id: &str) -> String {
    match id.strip_prefix('!') {
        Some(rest) => format!("!{}", namespaced(rest)),
        None if id.contains(':') => id.to_owned(),
        None => format!("minecraft:{id}"),
    }
}
