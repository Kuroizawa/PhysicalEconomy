//! `config.toml`: which items are money, what they are worth, and how they are built.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::money::{self, Unit};
use crate::nbt::{Nbt, Stack, namespaced};
use crate::text;

const CUSTOM_NAME: &str = "minecraft:custom_name";
const LORE: &str = "minecraft:lore";
const CUSTOM_DATA: &str = "minecraft:custom_data";
const DAMAGE: &str = "minecraft:damage";

/// Components a survival player can put on an item (anvil, enchanting, dyeing, looting,
/// writing, filling...). A currency relying only on these can be forged.
const SURVIVAL_COMPONENTS: [&str; 34] = [
    "custom_name",
    "enchantments",
    "stored_enchantments",
    "repair_cost",
    "damage",
    "dyed_color",
    "trim",
    "container",
    "bundle_contents",
    "potion_contents",
    "suspicious_stew_effects",
    "writable_book_content",
    "written_book_content",
    "map_id",
    "map_decorations",
    "map_post_processing",
    "charged_projectiles",
    "banner_patterns",
    "base_color",
    "pot_decorations",
    "firework_explosion",
    "fireworks",
    "lodestone_tracker",
    "bees",
    "block_state",
    "block_entity_data",
    "bucket_entity_data",
    "entity_data",
    "instrument",
    "ominous_bottle_amplifier",
    "profile",
    "note_block_sound",
    "jukebox_playable",
    "recipes",
];

/// Depositing one of these would silently destroy what is inside.
const HOLDS_ITEMS: [&str; 3] = [
    "minecraft:container",
    "minecraft:bundle_contents",
    "minecraft:charged_projectiles",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    settings: Settings,
    #[serde(default)]
    resource_pack: ResourcePack,
    #[serde(default)]
    currency: Vec<RawCurrency>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CreativeGuard {
    /// Every currency item, plain ones included.
    #[default]
    All,
    /// Only customised currencies.
    Custom,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    pub language: String,
    /// Use the client's language when a file for it exists.
    pub player_language: bool,
    /// Let creative players use the bank. They can make any item, so this is off by default.
    pub allow_creative: bool,
    /// What creative clients may not bring in, because they can claim to hold any item.
    pub creative_guard: CreativeGuard,
    /// Ask the server to save this long after a transaction. 0 turns it off.
    pub save_after_seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: "tr".into(),
            player_language: false,
            allow_creative: false,
            creative_guard: CreativeGuard::All,
            save_after_seconds: 60,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct ResourcePack {
    pub enabled: bool,
    pub url: String,
    pub sha1: String,
    pub required: bool,
    pub prompt: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCurrency {
    id: String,
    #[serde(default)]
    name: Option<String>,
    value: toml::Value,
    #[serde(default = "yes")]
    deposit: bool,
    #[serde(default = "yes")]
    withdraw: bool,
    #[serde(default)]
    allow_customised: Option<bool>,
    #[serde(rename = "match")]
    matches: RawItem,
    #[serde(default)]
    give: RawItem,
}

const fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct RawItem {
    item: Option<String>,
    custom_name: Option<String>,
    lore: Option<Vec<String>>,
    item_model: Option<String>,
    custom_model_data: Option<toml::Value>,
    custom_data: Option<toml::Table>,
    enchantments: Option<BTreeMap<String, i32>>,
    glint: Option<bool>,
    components: Option<toml::Table>,
}

#[derive(Debug, Clone, PartialEq)]
enum Condition {
    Name(String),
    Lore(Vec<String>),
    Component(String, Nbt),
}

impl Condition {
    fn key(&self) -> &str {
        match self {
            Self::Name(_) => CUSTOM_NAME,
            Self::Lore(_) => LORE,
            Self::Component(key, _) => key,
        }
    }

    fn matches(&self, stack: &Stack) -> bool {
        let Some(actual) = stack.components.get(self.key()) else {
            return false;
        };
        match (self, actual) {
            (Self::Name(name), actual) => text::plain(actual) == *name,
            (Self::Lore(lines), Nbt::List(actual)) => {
                actual.iter().map(text::plain).eq(lines.iter().cloned())
            }
            (Self::Lore(_), _) => false,
            (Self::Component(_, pattern), actual) => pattern.is_subset_of(actual),
        }
    }

    fn weight(&self) -> usize {
        match self {
            Self::Name(_) => 1,
            Self::Lore(lines) => lines.len().max(1),
            Self::Component(_, pattern) => pattern.leaves(),
        }
    }

    fn forgeable(&self) -> bool {
        let key = self.key();
        SURVIVAL_COMPONENTS
            .iter()
            .any(|name| key.strip_prefix("minecraft:") == Some(name))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Currency {
    pub id: String,
    /// What messages call it, when the item's own name does not do.
    pub name: Option<String>,
    /// Worth of one item, in PVault minor units. Always positive.
    pub value: i64,
    pub deposit: bool,
    pub withdraw: bool,
    item: String,
    conditions: Vec<Condition>,
    allow_customised: bool,
    /// One item as handed out.
    pub template: Stack,
}

impl Currency {
    #[must_use]
    pub const fn is_plain(&self) -> bool {
        self.conditions.is_empty()
    }

    /// Texts that appear byte for byte in any packet carrying this currency, also when it is
    /// nested in a container. Empty when there is nothing reliable to look for.
    fn tokens(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for condition in &self.conditions {
            if let Condition::Component(key, value) = condition
                && matches!(
                    key.as_str(),
                    CUSTOM_DATA | "minecraft:item_model" | "minecraft:custom_model_data"
                )
            {
                value.each_text(key == CUSTOM_DATA, &mut |text| {
                    // The game may leave out its own namespace, and writes characters beyond
                    // the basic plane differently.
                    let text = text.strip_prefix("minecraft:").unwrap_or(text);
                    let run = text
                        .split(|c: char| c == '\0' || c > '\u{ffff}')
                        .max_by_key(|run| run.len());
                    out.extend(run.filter(|run| !run.is_empty()));
                });
            }
        }
        out
    }

    fn specificity(&self) -> usize {
        self.conditions.iter().map(Condition::weight).sum()
    }

    /// Only custom currencies can be forged; a plain item is simply obtained.
    fn forgeable(&self) -> bool {
        !self.is_plain() && self.conditions.iter().all(Condition::forgeable)
    }

    fn matches(&self, stack: &Stack) -> bool {
        if stack.id != self.item || !self.conditions.iter().all(|c| c.matches(stack)) {
            return false;
        }
        let named = |key: &str| self.conditions.iter().any(|c| c.key() == key);
        stack.components.iter().all(|(key, value)| {
            if named(key) {
                return true;
            }
            if HOLDS_ITEMS.contains(&key.as_str()) {
                return matches!(value, Nbt::List(items) if items.is_empty());
            }
            key != DAMAGE && self.allow_customised
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub settings: Settings,
    pub resource_pack: ResourcePack,
    pub currencies: Vec<Currency>,
}

/// A problem the owner has to see. `loud` ones allow money to be made from nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub loud: bool,
    pub text: String,
}

/// Vanilla compacting recipes: nine of the first make one of the second, and back.
const COMPACTING: [(&str, &str); 14] = [
    ("gold_nugget", "gold_ingot"),
    ("gold_ingot", "gold_block"),
    ("iron_nugget", "iron_ingot"),
    ("iron_ingot", "iron_block"),
    ("copper_nugget", "copper_ingot"),
    ("copper_ingot", "copper_block"),
    ("diamond", "diamond_block"),
    ("emerald", "emerald_block"),
    ("netherite_ingot", "netherite_block"),
    ("lapis_lazuli", "lapis_block"),
    ("redstone", "redstone_block"),
    ("coal", "coal_block"),
    ("raw_gold", "raw_gold_block"),
    ("raw_iron", "raw_iron_block"),
];

impl Config {
    /// Parses and checks the file. A single broken entry fails the whole load, so a typo can
    /// never quietly loosen what counts as money.
    ///
    /// # Errors
    /// With a message naming the offending entry.
    pub fn parse(source: &str, unit: &Unit) -> Result<(Self, Vec<Warning>), String> {
        let raw: RawConfig = toml::from_str(source).map_err(|e| e.to_string())?;
        let mut ids = BTreeSet::new();
        let mut currencies = Vec::new();
        for entry in &raw.currency {
            let currency =
                build(entry, unit).map_err(|e| format!("currency '{}': {e}", entry.id))?;
            if !ids.insert(currency.id.clone()) {
                return Err(format!("currency '{}' is defined twice", currency.id));
            }
            currencies.push(currency);
        }
        check_pack(&raw.resource_pack)?;
        let config = Self {
            settings: raw.settings,
            resource_pack: raw.resource_pack,
            currencies,
        };
        let warnings = config.check()?;
        Ok((config, warnings))
    }

    /// The currency a stack counts as: the most specific match, first in the file on a tie.
    /// Deposit permission is not considered, so a withdraw-only entry never falls through to a
    /// cheaper or dearer one.
    #[must_use]
    pub fn resolve(&self, stack: &Stack) -> Option<&Currency> {
        if stack.button().is_some() {
            return None;
        }
        self.currencies
            .iter()
            .filter(|currency| currency.matches(stack))
            .fold(None, |best: Option<&Currency>, next| match best {
                Some(best) if best.specificity() >= next.specificity() => Some(best),
                _ => Some(next),
            })
    }

    /// Whether raw data sent by a creative client may contain a customised currency.
    #[must_use]
    pub fn mentions_currency(&self, data: &[u8]) -> bool {
        self.currencies.iter().any(|currency| {
            let tokens = currency.tokens();
            !tokens.is_empty()
                && tokens.iter().all(|token| {
                    data.windows(token.len())
                        .any(|part| part == token.as_bytes())
                })
        })
    }

    /// Whether creative clients may not bring in this item at all, whatever its components.
    #[must_use]
    pub fn creative_forbids(&self, item: &str) -> bool {
        let item = namespaced(item);
        self.currencies.iter().any(|currency| {
            currency.item == item
                && match self.settings.creative_guard {
                    CreativeGuard::Off => false,
                    CreativeGuard::Custom => !currency.is_plain() && currency.tokens().is_empty(),
                    CreativeGuard::All => currency.tokens().is_empty(),
                }
        })
    }

    /// Whether a stack is money or has customised money somewhere inside.
    #[must_use]
    pub fn holds_currency(&self, stack: &Stack) -> bool {
        let mut texts = Vec::new();
        for (key, value) in &stack.components {
            texts.extend_from_slice(key.as_bytes());
            texts.push(0);
            value.each_text(true, &mut |text| {
                texts.extend_from_slice(text.as_bytes());
                texts.push(0);
            });
        }
        self.resolve(stack).is_some() || self.mentions_currency(&texts)
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Currency> {
        self.currencies.iter().find(|c| c.id == id)
    }

    /// Withdrawable currencies, dearest first.
    #[must_use]
    pub fn withdrawable(&self) -> Vec<&Currency> {
        let mut out: Vec<&Currency> = self.currencies.iter().filter(|c| c.withdraw).collect();
        out.sort_by_key(|c| std::cmp::Reverse(c.value));
        out
    }

    /// Checks that what `stack` resolves to is `currency`. Used on the built item, both in the
    /// parsed form and after a round trip through the server.
    ///
    /// # Errors
    /// Describes the mismatch.
    pub fn verify_built(&self, currency: &Currency, stack: &Stack) -> Result<(), String> {
        match self.resolve(stack) {
            Some(found) if found.id == currency.id => Ok(()),
            Some(found) => Err(format!(
                "currency '{}': the item it hands out counts as '{}' instead",
                currency.id, found.id
            )),
            None => Err(format!(
                "currency '{}': the item it hands out does not meet its own conditions",
                currency.id
            )),
        }
    }

    fn check(&self) -> Result<Vec<Warning>, String> {
        let mut warnings = Vec::new();
        for currency in &self.currencies {
            if currency.withdraw {
                self.verify_built(currency, &currency.template)?;
                if !currency.deposit {
                    warnings.push(Warning {
                        loud: false,
                        text: format!("'{}' can be withdrawn but not deposited", currency.id),
                    });
                }
            }
            if currency.forgeable() {
                let used: Vec<&str> = currency.conditions.iter().map(Condition::key).collect();
                warnings.push(Warning {
                    loud: true,
                    text: format!(
                        "'{}' CAN BE FORGED: it only checks {}, which a survival player can \
                         produce (for example with an anvil). Add custom_data, item_model, \
                         custom_model_data or lore to its [currency.match]",
                        currency.id,
                        used.join(", ")
                    ),
                });
            }
            if currency.withdraw
                && !currency.is_plain()
                && !currency.template.components.contains_key(CUSTOM_NAME)
            {
                warnings.push(Warning {
                    loud: false,
                    text: format!(
                        "'{}' has no custom_name, so Bedrock players and older clients cannot \
                         tell it from an ordinary item",
                        currency.id
                    ),
                });
            }
            if currency.allow_customised && currency.is_plain() {
                warnings.push(Warning {
                    loud: false,
                    text: format!(
                        "'{}' is a plain item with allow_customised = true, so renamed or \
                         otherwise special items of this type are accepted and destroyed",
                        currency.id
                    ),
                });
            }
        }
        warnings.extend(self.crafting_profits());
        Ok(warnings)
    }

    fn crafting_profits(&self) -> Vec<Warning> {
        let plain = |item: &str| {
            let id = namespaced(item);
            self.currencies
                .iter()
                .find(move |c| c.is_plain() && c.item == id)
        };
        let mut out = Vec::new();
        for (small, large) in COMPACTING {
            let (Some(small), Some(large)) = (plain(small), plain(large)) else {
                continue;
            };
            let nine = small.value.saturating_mul(9);
            let profit = (small.withdraw && large.deposit && large.value > nine)
                || (large.withdraw && small.deposit && nine > large.value);
            if profit {
                out.push(Warning {
                    loud: true,
                    text: format!(
                        "'{}' and '{}' ALLOW FREE MONEY: they craft into each other nine to one, \
                         but their values are not nine to one",
                        small.id, large.id
                    ),
                });
            }
        }
        out
    }
}

fn check_pack(pack: &ResourcePack) -> Result<(), String> {
    if !pack.enabled {
        return Ok(());
    }
    if !(pack.url.starts_with("http://") || pack.url.starts_with("https://")) {
        return Err("resource_pack.url must start with http:// or https://".into());
    }
    if pack.sha1.len() != 40 || !pack.sha1.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("resource_pack.sha1 must be 40 hexadecimal characters".into());
    }
    Ok(())
}

fn build(raw: &RawCurrency, unit: &Unit) -> Result<Currency, String> {
    // The command reads a number as an amount, so an id must not look like one.
    let valid = raw
        .id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && raw.id.chars().any(|c| c.is_ascii_alphabetic())
        && !crate::request::RESERVED.contains(&raw.id.as_str());
    if !valid {
        return Err(
            "the id needs at least one letter, may only use a-z A-Z 0-9 _ - and must \
                    not be 'all' or 'hand'"
                .into(),
        );
    }
    let value = match &raw.value {
        toml::Value::String(text) => text.clone(),
        toml::Value::Integer(number) => number.to_string(),
        toml::Value::Float(number) => number.to_string(),
        _ => return Err("value must be a number or a quoted amount".into()),
    };
    let value = money::parse(&value, unit.digits).map_err(|e| match e {
        money::ParseError::TooPrecise => format!(
            "value {value} has more decimals than PVault's currency, which has {}",
            unit.digits
        ),
        money::ParseError::NotANumber => format!("value '{value}' is not an amount"),
        money::ParseError::TooLarge => format!("value {value} is too large"),
    })?;
    if value == 0 {
        return Err("value must be more than zero".into());
    }

    let item = raw.matches.item.as_deref().ok_or("match.item is missing")?;
    if raw.matches.glint.is_some() {
        return Err("glint belongs in give, use match.components for conditions".into());
    }
    let item = namespaced(item);
    let conditions = conditions(&raw.matches)?;

    // The handed out item starts from the conditions, then takes everything in `give`.
    let mut components = BTreeMap::new();
    apply(&raw.matches, &mut components)?;
    apply(&raw.give, &mut components)?;
    let template = Stack {
        id: raw
            .give
            .item
            .as_deref()
            .map_or_else(|| item.clone(), namespaced),
        count: 1,
        components,
    };

    Ok(Currency {
        id: raw.id.clone(),
        name: raw.name.clone(),
        value,
        deposit: raw.deposit,
        withdraw: raw.withdraw,
        allow_customised: raw.allow_customised.unwrap_or(!conditions.is_empty()),
        item,
        conditions,
        template,
    })
}

fn model_data(value: &toml::Value) -> Result<Nbt, String> {
    let list = |key: &str, value: Nbt| {
        Nbt::Compound(BTreeMap::from([(key.into(), Nbt::List(vec![value]))]))
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let float = |value: &toml::Value| match value {
        toml::Value::Integer(v) => Some(Nbt::Float(*v as f32)),
        toml::Value::Float(v) => Some(Nbt::Float(*v as f32)),
        _ => None,
    };
    match value {
        toml::Value::Integer(_) | toml::Value::Float(_) => {
            Ok(list("floats", float(value).ok_or("bad number")?))
        }
        toml::Value::String(text) => Ok(list("strings", Nbt::String(text.clone()))),
        toml::Value::Table(table) => {
            let mut out = BTreeMap::new();
            for (key, value) in table {
                let toml::Value::Array(values) = value else {
                    return Err(format!("custom_model_data.{key} must be a list"));
                };
                let values = match key.as_str() {
                    "floats" => values.iter().map(float).collect::<Option<Vec<_>>>(),
                    "flags" | "strings" | "colors" => {
                        Some(values.iter().map(Nbt::from_toml).collect())
                    }
                    _ => return Err(format!("custom_model_data.{key} is not a known list")),
                };
                let values = values.ok_or("custom_model_data.floats must hold numbers")?;
                out.insert(key.clone(), Nbt::List(values));
            }
            Ok(Nbt::Compound(out))
        }
        _ => Err("custom_model_data must be a number, a string or a table".into()),
    }
}

/// The component patterns shared by conditions and by the built item.
fn components(raw: &RawItem) -> Result<Vec<(String, Nbt)>, String> {
    let mut out = Vec::new();
    if let Some(model) = &raw.item_model {
        out.push((
            "minecraft:item_model".into(),
            Nbt::String(namespaced(model)),
        ));
    }
    if let Some(value) = &raw.custom_model_data {
        out.push(("minecraft:custom_model_data".into(), model_data(value)?));
    }
    if let Some(table) = &raw.custom_data {
        if table.is_empty() {
            return Err("custom_data is empty, so it would not check anything".into());
        }
        out.push((CUSTOM_DATA.into(), Nbt::from_table(table)));
    }
    if let Some(levels) = &raw.enchantments {
        let map = levels
            .iter()
            .map(|(id, level)| (namespaced(id), Nbt::Int(*level)));
        out.push((
            "minecraft:enchantments".into(),
            Nbt::Compound(map.collect()),
        ));
    }
    for (key, value) in raw.components.iter().flatten() {
        let key = namespaced(key);
        if key.starts_with('!') {
            return Err(format!("components.\"{key}\": removals are not supported"));
        }
        if out.iter().any(|(existing, _)| *existing == key) {
            return Err(format!("{key} is given twice"));
        }
        out.push((key, Nbt::from_toml(value)));
    }
    Ok(out)
}

fn conditions(raw: &RawItem) -> Result<Vec<Condition>, String> {
    let mut out = Vec::new();
    if let Some(name) = &raw.custom_name {
        out.push(Condition::Name(text::strip(name)));
    }
    if let Some(lore) = &raw.lore {
        out.push(Condition::Lore(
            lore.iter().map(|line| text::strip(line)).collect(),
        ));
    }
    for (key, pattern) in components(raw)? {
        if key == CUSTOM_NAME || key == LORE {
            return Err(format!(
                "use custom_name or lore instead of components.\"{key}\""
            ));
        }
        out.push(Condition::Component(key, pattern));
    }
    Ok(out)
}

fn apply(raw: &RawItem, target: &mut BTreeMap<String, Nbt>) -> Result<(), String> {
    if let Some(name) = &raw.custom_name {
        target.insert(CUSTOM_NAME.into(), text::component(name));
    }
    if let Some(lore) = &raw.lore {
        let lines = lore.iter().map(|line| text::component(line)).collect();
        target.insert(LORE.into(), Nbt::List(lines));
    }
    if let Some(glint) = raw.glint {
        target.insert(
            "minecraft:enchantment_glint_override".into(),
            Nbt::Byte(i8::from(glint)),
        );
    }
    for (key, value) in components(raw)? {
        match target.get_mut(&key) {
            Some(existing) => existing.merge(&value),
            None => {
                target.insert(key, value);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> Unit {
        Unit {
            symbol: "$".into(),
            digits: 2,
        }
    }

    fn load(source: &str) -> (Config, Vec<Warning>) {
        Config::parse(source, &unit()).expect("config")
    }

    fn error(source: &str) -> String {
        Config::parse(source, &unit()).expect_err("must fail")
    }

    const BASIC: &str = r#"
        [[currency]]
        id = "ingot"
        value = 10
        match = { item = "gold_ingot" }

        [[currency]]
        id = "note"
        value = "100.00"
        match = { item = "paper", custom_data = { bank = { note = 100 } } }
        give = { custom_name = "&aBanknot", lore = ["&7Yüz"], item_model = "physicaleconomy:note" }
    "#;

    #[test]
    fn creative_clients_cannot_bring_in_money() {
        let (config, _) = load(BASIC);
        let note = config.get("note").expect("note").template.clone();
        assert!(config.holds_currency(&note));

        // As the note looks in a packet, alone or inside a box.
        let packet = b"\x00\x24\x01\x0a\x00\x04bank\x03\x00\x04note\x00\x00\x00\x64\x00";
        assert!(config.mentions_currency(packet));
        assert!(!config.mentions_currency(b"\x00\x24\x01\x0a\x00\x04bank"));

        let mut boxed = Stack::plain("shulker_box", 1);
        let inside = Nbt::Compound(BTreeMap::from([("item".into(), note.to_nbt())]));
        boxed
            .components
            .insert("minecraft:container".into(), Nbt::List(vec![inside]));
        assert!(config.holds_currency(&boxed));
        assert!(!config.holds_currency(&Stack::plain("paper", 1)));

        // Plain money has no mark to look for, so the item itself is refused. Paper is not.
        assert!(config.creative_forbids("gold_ingot"));
        assert!(!config.creative_forbids("minecraft:paper"));
    }

    #[test]
    fn the_creative_guard_can_be_narrowed() {
        let named = "[[currency]]\nid = \"n\"\nvalue = 1\nmatch = { item = \"paper\", custom_name = \"x\" }\n";
        for (mode, ingot, paper) in [
            ("all", true, true),
            ("custom", false, true),
            ("off", false, false),
        ] {
            let (config, _) = load(&format!(
                "[settings]\ncreative_guard = \"{mode}\"\n{named}{BASIC}"
            ));
            assert_eq!(config.creative_forbids("gold_ingot"), ingot, "{mode}");
            assert_eq!(config.creative_forbids("paper"), paper, "{mode}");
        }
    }

    #[test]
    fn money_that_older_clients_cannot_recognise_is_reported() {
        let bare = "[[currency]]\nid = \"n\"\nvalue = 1\nmatch = { item = \"paper\", custom_data = { a = \"b\" } }";
        let (_, warnings) = load(bare);
        assert!(
            warnings.iter().any(|w| w.text.contains("custom_name")),
            "{warnings:?}"
        );
        assert!(!load(BASIC).1.iter().any(|w| w.text.contains("custom_name")));
    }

    fn renamed(id: &str, name: &str) -> Stack {
        let mut stack = Stack::plain(id, 1);
        stack
            .components
            .insert(CUSTOM_NAME.into(), Nbt::String(name.into()));
        stack
            .components
            .insert("minecraft:repair_cost".into(), Nbt::Int(1));
        stack
    }

    #[test]
    fn shipped_config_loads_without_loud_warnings() {
        let (config, warnings) = load(include_str!("../../assets/config.toml"));
        assert!(config.currencies.len() >= 3);
        assert_eq!(
            warnings.iter().filter(|w| w.loud).count(),
            0,
            "{warnings:?}"
        );
    }

    #[test]
    fn plain_entries_ignore_customised_items() {
        let (config, _) = load(BASIC);
        let ingot = Stack::plain("gold_ingot", 5);
        assert_eq!(config.resolve(&ingot).map(|c| c.value), Some(1000));
        assert_eq!(config.resolve(&renamed("gold_ingot", "Özel")), None);
        let (config, _) =
            load(&BASIC.replacen("value = 10\n", "value = 10\nallow_customised = true\n", 1));
        assert!(config.resolve(&renamed("gold_ingot", "Özel")).is_some());
    }

    #[test]
    fn a_renamed_paper_is_not_a_banknote() {
        let (config, _) = load(BASIC);
        assert_eq!(config.resolve(&Stack::plain("paper", 1)), None);
        assert_eq!(config.resolve(&renamed("paper", "Banknot")), None);
        let note = config.get("note").expect("note").template.clone();
        assert_eq!(config.resolve(&note).map(|c| c.id.as_str()), Some("note"));
    }

    #[test]
    fn a_renamed_banknote_keeps_its_value() {
        let (config, _) = load(BASIC);
        let mut note = config.get("note").expect("note").template.clone();
        note.components
            .insert(CUSTOM_NAME.into(), Nbt::String("hediye".into()));
        assert!(config.resolve(&note).is_some());
    }

    #[test]
    fn all_conditions_must_hold() {
        let source = r#"
            [[currency]]
            id = "coin"
            value = 1
            [currency.match]
            item = "gold_nugget"
            custom_name = "&6Sikke"
            lore = ["&7Bir", "İki"]
            item_model = "physicaleconomy:coin"
            custom_model_data = 7
            enchantments = { unbreaking = 3 }
            custom_data = { a = { b = 1 }, c = "x" }
            components = { max_stack_size = 16 }
        "#;
        let (config, _) = load(source);
        let coin = config.currencies[0].template.clone();
        assert!(config.resolve(&coin).is_some());
        for key in coin.components.keys() {
            let mut broken = coin.clone();
            broken.components.remove(key);
            assert_eq!(config.resolve(&broken), None, "without {key}");
            broken
                .components
                .insert(key.clone(), Nbt::String("other".into()));
            assert_eq!(config.resolve(&broken), None, "wrong {key}");
        }
        let mut other = coin;
        other.id = "minecraft:paper".into();
        assert_eq!(config.resolve(&other), None);
    }

    #[test]
    fn custom_data_matches_as_a_subset_and_by_number_value() {
        let (config, _) = load(BASIC);
        let data = |note: Nbt| {
            let mut stack = Stack::plain("paper", 1);
            stack.components.insert(
                CUSTOM_DATA.into(),
                Nbt::Compound(BTreeMap::from([
                    (
                        "bank".into(),
                        Nbt::Compound(BTreeMap::from([("note".into(), note)])),
                    ),
                    ("other_plugin".into(), Nbt::Int(1)),
                ])),
            );
            stack
        };
        assert!(config.resolve(&data(Nbt::Long(100))).is_some());
        assert!(config.resolve(&data(Nbt::Byte(100))).is_some());
        assert_eq!(config.resolve(&data(Nbt::Int(101))), None);
        assert_eq!(config.resolve(&data(Nbt::String("100".into()))), None);
    }

    #[test]
    fn the_most_specific_entry_wins_in_any_order() {
        let general = r#"
            [[currency]]
            id = "any"
            value = 1
            match = { item = "paper", custom_data = { bank = 1 } }
        "#;
        let special = r#"
            [[currency]]
            id = "special"
            value = 50
            deposit = false
            match = { item = "paper", custom_data = { bank = 1, series = "A" } }
        "#;
        for source in [format!("{general}{special}"), format!("{special}{general}")] {
            let (config, _) = load(&source);
            let special = config.get("special").expect("special");
            // Not depositable, and it must not count as the cheaper entry either.
            assert_eq!(config.resolve(&special.template), Some(special));
            let any = config.get("any").expect("any");
            assert_eq!(config.resolve(&any.template), Some(any));
        }
    }

    #[test]
    fn full_containers_and_damaged_items_are_refused() {
        let (config, _) = load(BASIC);
        let mut note = config.get("note").expect("note").template.clone();
        note.components
            .insert("minecraft:bundle_contents".into(), Nbt::List(vec![]));
        assert!(config.resolve(&note).is_some());
        note.components.insert(
            "minecraft:bundle_contents".into(),
            Nbt::List(vec![Nbt::String("diamond".into())]),
        );
        assert_eq!(config.resolve(&note), None);
        note.components.remove("minecraft:bundle_contents");
        note.components.insert(DAMAGE.into(), Nbt::Int(3));
        assert_eq!(config.resolve(&note), None);
    }

    #[test]
    fn menu_buttons_are_never_money() {
        let (config, _) = load(BASIC);
        let mut note = config.get("note").expect("note").template.clone();
        if let Some(Nbt::Compound(data)) = note.components.get_mut(CUSTOM_DATA) {
            data.insert(crate::nbt::BUTTON_TAG.into(), Nbt::String("w:note".into()));
        }
        assert_eq!(config.resolve(&note), None);
    }

    #[test]
    fn warns_about_forgeable_currencies() {
        for forgeable in [
            "custom_name = \"Banknot\"",
            "enchantments = { unbreaking = 1 }",
            "custom_name = \"x\", components = { repair_cost = 1 }",
        ] {
            let source = format!(
                "[[currency]]\nid = \"a\"\nvalue = 1\nmatch = {{ item = \"paper\", {forgeable} }}"
            );
            assert!(
                load(&source)
                    .1
                    .iter()
                    .any(|w| w.loud && w.text.contains("FORGED")),
                "{forgeable}"
            );
        }
        for safe in [
            "lore = [\"x\"]",
            "item_model = \"a:b\"",
            "custom_model_data = 1",
            "custom_data = { a = 1 }",
        ] {
            let source = format!(
                "[[currency]]\nid = \"a\"\nvalue = 1\nmatch = {{ item = \"paper\", custom_name = \"x\", {safe} }}"
            );
            assert!(load(&source).1.is_empty(), "{safe}");
        }
    }

    #[test]
    fn warns_when_crafting_makes_money() {
        let source = |block: i64| {
            format!(
                "[[currency]]\nid = \"i\"\nvalue = 10\nmatch = {{ item = \"gold_ingot\" }}\n\
                 [[currency]]\nid = \"b\"\nvalue = {block}\nmatch = {{ item = \"gold_block\" }}"
            )
        };
        assert!(load(&source(90)).1.is_empty());
        assert!(load(&source(100)).1.iter().any(|w| w.loud));
        assert!(load(&source(80)).1.iter().any(|w| w.loud));
    }

    #[test]
    fn mistakes_are_errors() {
        let entry = |body: &str| format!("[[currency]]\nid = \"a\"\n{body}");
        assert!(
            error(&entry(
                "value = 1\nmatch = { item = \"paper\", custom_nane = \"x\" }"
            ))
            .contains("custom_nane")
        );
        assert!(error(&entry("value = 0.001\nmatch = { item = \"paper\" }")).contains("decimals"));
        assert!(error(&entry("value = 0\nmatch = { item = \"paper\" }")).contains("zero"));
        assert!(
            error(&entry("value = -5\nmatch = { item = \"paper\" }")).contains("not an amount")
        );
        assert!(error(&entry("value = 1\nmatch = {}")).contains("match.item"));
        assert!(
            error(&entry(
                "value = 1\nmatch = { item = \"paper\", custom_data = {} }"
            ))
            .contains("empty")
        );
        // Hands out something that is not the currency.
        assert!(
            error(&entry(
                "value = 1\nmatch = { item = \"paper\" }\ngive = { custom_name = \"x\" }"
            ))
            .contains("own conditions")
        );
        assert!(
            error(&entry(
                "value = 1\nmatch = { item = \"paper\" }\ngive = { item = \"stick\" }"
            ))
            .contains("own conditions")
        );
        for id in ["100", "all", "hand", "a b", ""] {
            assert!(
                error(&format!(
                    "[[currency]]\nid = \"{id}\"\nvalue = 1\nmatch = {{ item = \"paper\" }}"
                ))
                .contains("letter")
            );
        }
        assert!(
            error("[resource_pack]\nenabled = true\nurl = \"https://x/y.zip\"\nsha1 = \"abc\"")
                .contains("sha1")
        );
    }

    #[test]
    fn two_entries_for_the_same_item_are_an_error() {
        let entry = |id: &str| {
            format!("[[currency]]\nid = \"{id}\"\nvalue = 1\nmatch = {{ item = \"paper\" }}\n")
        };
        assert!(error(&format!("{}{}", entry("a"), entry("b"))).contains("counts as"));
        assert!(error(&format!("{}{}", entry("a"), entry("a"))).contains("twice"));
    }
}
