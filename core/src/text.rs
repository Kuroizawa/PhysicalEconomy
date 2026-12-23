//! `&` colour codes to text components, and components back to plain text.

use std::collections::BTreeMap;

use crate::nbt::Nbt;

const COLOURS: [(char, &str); 16] = [
    ('0', "black"),
    ('1', "dark_blue"),
    ('2', "dark_green"),
    ('3', "dark_aqua"),
    ('4', "dark_red"),
    ('5', "dark_purple"),
    ('6', "gold"),
    ('7', "gray"),
    ('8', "dark_gray"),
    ('9', "blue"),
    ('a', "green"),
    ('b', "aqua"),
    ('c', "red"),
    ('d', "light_purple"),
    ('e', "yellow"),
    ('f', "white"),
];

const STYLES: [(char, &str); 5] = [
    ('l', "bold"),
    ('o', "italic"),
    ('n', "underlined"),
    ('m', "strikethrough"),
    ('k', "obfuscated"),
];

fn is_code(c: char) -> bool {
    c == 'r' || COLOURS.iter().any(|(k, _)| *k == c) || STYLES.iter().any(|(k, _)| *k == c)
}

/// Splits into (codes before the run, text) pairs.
fn runs(input: &str) -> Vec<(Vec<String>, String)> {
    let chars: Vec<char> = input.chars().collect();
    let mut out: Vec<(Vec<String>, String)> = vec![(Vec::new(), String::new())];
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], '&' | '§') {
            let mut code = None;
            if let Some(next) = chars.get(i + 1).map(char::to_ascii_lowercase) {
                if is_code(next) {
                    code = Some((next.to_string(), 2));
                } else if next == '#'
                    && chars.len() >= i + 8
                    && chars[i + 2..i + 8].iter().all(char::is_ascii_hexdigit)
                {
                    code = Some((chars[i + 1..i + 8].iter().collect(), 8));
                }
            }
            if let Some((code, len)) = code {
                if out.last().is_some_and(|run| !run.1.is_empty()) {
                    out.push((Vec::new(), String::new()));
                }
                if let Some(run) = out.last_mut() {
                    run.0.push(code);
                }
                i += len;
                continue;
            }
        }
        if let Some(run) = out.last_mut() {
            run.1.push(chars[i]);
        }
        i += 1;
    }
    out
}

/// Text without colour codes.
#[must_use]
pub fn strip(input: &str) -> String {
    runs(input).into_iter().map(|(_, text)| text).collect()
}

/// Builds a text component. Italics are switched off unless asked for with `&o`, because the
/// client renders custom names and lore in italics by default.
#[must_use]
pub fn component(input: &str) -> Nbt {
    let mut style: BTreeMap<String, Nbt> = BTreeMap::new();
    let mut parts = Vec::new();
    for (codes, text) in runs(input) {
        for code in codes {
            let first = code.chars().next().unwrap_or('r');
            if first == '#' {
                style.clear();
                style.insert("color".into(), Nbt::String(code));
            } else if let Some((_, name)) = COLOURS.iter().find(|(k, _)| *k == first) {
                style.clear();
                style.insert("color".into(), Nbt::String((*name).into()));
            } else if let Some((_, name)) = STYLES.iter().find(|(k, _)| *k == first) {
                style.insert((*name).into(), Nbt::Byte(1));
            } else {
                style.clear();
            }
        }
        if text.is_empty() {
            continue;
        }
        let mut part = style.clone();
        part.entry("italic".into()).or_insert(Nbt::Byte(0));
        part.insert("text".into(), Nbt::String(text));
        parts.push(Nbt::Compound(part));
    }
    match parts.len() {
        0 => Nbt::Compound(BTreeMap::from([(
            "text".into(),
            Nbt::String(String::new()),
        )])),
        1 => parts.remove(0),
        _ => Nbt::Compound(BTreeMap::from([
            ("text".into(), Nbt::String(String::new())),
            ("italic".into(), Nbt::Byte(0)),
            ("extra".into(), Nbt::List(parts)),
        ])),
    }
}

/// The visible text of a component, without any styling.
#[must_use]
pub fn plain(component: &Nbt) -> String {
    match component {
        Nbt::String(text) => strip(text),
        Nbt::List(parts) => parts.iter().map(plain).collect(),
        Nbt::Compound(map) => {
            let mut out = match map.get("text").or_else(|| map.get("")) {
                Some(Nbt::String(text)) => strip(text),
                _ => String::new(),
            };
            if let Some(Nbt::List(extra)) = map.get("extra") {
                out.extend(extra.iter().map(plain));
            }
            out
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_to_plain_text() {
        for (input, expected) in [
            ("&6&lYüz &fLira", "Yüz Lira"),
            ("&#12ab34Banknot", "Banknot"),
            ("Tom & Jerry", "Tom & Jerry"),
            ("", ""),
        ] {
            assert_eq!(strip(input), expected);
            assert_eq!(plain(&component(input)), expected);
        }
    }

    #[test]
    fn a_colour_resets_styles_and_italics_are_off() {
        let Nbt::Compound(root) = component("&lA&cB") else {
            panic!("compound expected")
        };
        let Some(Nbt::List(parts)) = root.get("extra") else {
            panic!("parts expected")
        };
        let Nbt::Compound(second) = &parts[1] else {
            panic!("compound expected")
        };
        assert_eq!(second.get("bold"), None);
        assert_eq!(second.get("italic"), Some(&Nbt::Byte(0)));
    }
}
