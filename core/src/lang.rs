//! Language files: flat `key = "text"` TOML with `{placeholders}`.

use std::collections::BTreeMap;

pub const TURKISH: &str = include_str!("../../assets/lang/tr.toml");
pub const ENGLISH: &str = include_str!("../../assets/lang/en.toml");

#[derive(Debug, Clone, Default)]
pub struct Languages {
    files: BTreeMap<String, BTreeMap<String, String>>,
    default: String,
}

/// # Errors
/// When the file is not a flat table of strings.
pub fn parse(source: &str) -> Result<BTreeMap<String, String>, String> {
    toml::from_str(source).map_err(|e| e.to_string())
}

impl Languages {
    /// `files` are (name without extension, contents). Bundled texts fill missing keys.
    ///
    /// # Errors
    /// Names the broken file.
    pub fn load(files: &[(String, String)], default: &str) -> Result<Self, String> {
        let mut out = Self {
            files: BTreeMap::from([
                ("tr".into(), parse(TURKISH)?),
                ("en".into(), parse(ENGLISH)?),
            ]),
            default: default.to_lowercase(),
        };
        for (name, contents) in files {
            let texts = parse(contents).map_err(|e| format!("{name}.toml: {e}"))?;
            out.files
                .entry(name.to_lowercase())
                .or_default()
                .extend(texts);
        }
        if !out.files.contains_key(&out.default) {
            return Err(format!(
                "settings.language: lang/{default}.toml does not exist"
            ));
        }
        Ok(out)
    }

    /// The text for a client locale such as `tr_tr`, or the default language without one.
    #[must_use]
    pub fn text(&self, locale: Option<&str>, key: &str, values: &[(&str, &str)]) -> String {
        let locale = locale.unwrap_or_default().to_lowercase().replace('-', "_");
        let language = locale.split('_').next().unwrap_or_default();
        let found = [locale.as_str(), language, self.default.as_str(), "tr"]
            .into_iter()
            .find_map(|name| self.files.get(name)?.get(key));
        let mut out = found.map_or_else(|| key.to_owned(), Clone::clone);
        for (name, value) in values {
            out = out.replace(&format!("{{{name}}}"), value);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<&str> {
        let mut out: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split('}').next())
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn bundled_languages_have_the_same_keys_and_placeholders() {
        let (tr, en) = (parse(TURKISH).expect("tr"), parse(ENGLISH).expect("en"));
        assert_eq!(tr.keys().collect::<Vec<_>>(), en.keys().collect::<Vec<_>>());
        for (key, text) in &tr {
            assert_eq!(placeholders(text), placeholders(&en[key]), "{key}");
        }
    }

    #[test]
    fn falls_back_from_locale_to_default_to_bundled() {
        let files = [("de".to_owned(), "\"menu.title\" = \"Bank DE\"".to_owned())];
        let lang = Languages::load(&files, "en").expect("loads");
        assert_eq!(lang.text(Some("de_DE"), "menu.title", &[]), "Bank DE");
        let english = parse(ENGLISH).expect("en");
        assert_eq!(
            lang.text(Some("de_de"), "menu.close", &[]),
            english["menu.close"]
        );
        assert_eq!(lang.text(None, "menu.close", &[]), english["menu.close"]);
        assert_eq!(lang.text(None, "no.such.key", &[]), "no.such.key");
        assert!(Languages::load(&[], "xx").is_err());
    }
}
