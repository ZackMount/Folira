use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::sync::OnceLock;

include!(concat!(env!("OUT_DIR"), "/i18n_generated.rs"));

#[cfg(test)]
pub const EN: Strings = LOCALES[0].strings;

impl Strings {
    pub const fn workspaces(&self) -> [&'static str; 4] {
        [self.search, self.disk, self.events, self.share]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locale(usize);

impl Locale {
    pub const EN: Self = Self(0);
    pub const ALL: &'static [Self] = LOCALE_ALL;

    pub fn by_code(code: &str) -> Option<Self> {
        LOCALES
            .iter()
            .position(|entry| entry.code == code)
            .map(Self)
    }

    /// Match a BCP-47 / POSIX macOS language tag (such as `ja-JP`, `zh-Hans-CN`, `zh-Hant-TW`,
    /// `en_US`) to a compiled locale.
    #[must_use]
    pub fn match_language_tag(tag: &str) -> Option<Self> {
        let norm = tag.trim().replace('_', "-").to_ascii_lowercase();
        if norm.is_empty() {
            return None;
        }
        if norm.starts_with("zh-hant")
            || norm.starts_with("zh-tw")
            || norm.starts_with("zh-hk")
            || norm.starts_with("zh-mo")
        {
            return Self::by_code("zh-TW");
        }
        if norm == "zh"
            || norm.starts_with("zh-hans")
            || norm.starts_with("zh-cn")
            || norm.starts_with("zh-sg")
        {
            return Self::by_code("zh-CN");
        }
        let primary = norm.split('-').next()?;
        LOCALES
            .iter()
            .position(|entry| {
                entry.code.eq_ignore_ascii_case(&norm) || entry.code.eq_ignore_ascii_case(primary)
            })
            .map(Self)
    }

    /// Resolve the highest-priority supported locale from macOS preferred language tags,
    /// falling back to English (`en`) when no preferred language matches.
    #[must_use]
    pub fn resolve_system(preferred: &[String]) -> Self {
        preferred
            .iter()
            .find_map(|tag| Self::match_language_tag(tag))
            .unwrap_or(Self::EN)
    }

    /// Resolved locale for the current macOS system language (cached once per launch).
    #[must_use]
    pub fn system() -> Self {
        static SYSTEM: OnceLock<Locale> = OnceLock::new();
        *SYSTEM.get_or_init(|| Self::resolve_system(&ui_kit::macos::preferred_languages()))
    }

    pub const fn code(self) -> &'static str {
        LOCALES[self.0].code
    }

    pub const fn native_name(self) -> &'static str {
        LOCALES[self.0].native_name
    }

    pub const fn strings(self) -> &'static Strings {
        &LOCALES[self.0].strings
    }

    pub fn show_panel(self, name: &str) -> String {
        self.strings().show_panel_tpl.replace("{name}", name)
    }

    pub fn workspace(self, name: &str) -> String {
        self.strings().workspace_tpl.replace("{name}", name)
    }
}

impl Serialize for Locale {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Locale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::by_code(&code).ok_or_else(|| de::Error::custom(format!("unknown locale `{code}`")))
    }
}

/// Persisted language setting: defaults to following macOS system language (with `en` fallback),
/// while allowing any explicit compiled locale override.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    System,
    Fixed(Locale),
}

impl Language {
    #[must_use]
    pub fn resolve(self) -> Locale {
        match self {
            Self::System => Locale::system(),
            Self::Fixed(locale) => locale,
        }
    }

    #[must_use]
    pub fn strings(self) -> &'static Strings {
        self.resolve().strings()
    }
}

impl Serialize for Language {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::System => serializer.serialize_str("system"),
            Self::Fixed(locale) => serializer.serialize_str(locale.code()),
        }
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        if code.eq_ignore_ascii_case("system") {
            return Ok(Self::System);
        }
        Locale::by_code(&code)
            .map(Self::Fixed)
            .ok_or_else(|| de::Error::custom(format!("unknown locale `{code}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, Locale};

    #[test]
    fn locales_loaded_from_json_and_round_trip() -> serde_json::Result<()> {
        assert_eq!(Locale::default(), Locale::EN);
        assert_eq!(Locale::EN.code(), "en");
        assert!(Locale::ALL.len() >= 2);
        let zh = Locale::by_code("zh-CN").expect("zh-CN locale file exists");
        assert_eq!(zh.native_name(), "简体中文");
        assert_eq!(Locale::EN.show_panel("Search"), "Add Search");
        assert_eq!(zh.show_panel("搜索"), "添加搜索");
        assert_eq!(Locale::EN.workspace("Disk"), "Switch to Disk");
        assert_eq!(zh.workspace("磁盘"), "切换至磁盘");

        let json = serde_json::to_string(&zh)?;
        assert_eq!(json, "\"zh-CN\"");
        let parsed: Locale = serde_json::from_str(&json)?;
        assert_eq!(parsed, zh);
        assert!(serde_json::from_str::<Locale>("\"xx-UNKNOWN\"").is_err());

        // Language defaults to System and round-trips both "system" and explicit locale codes.
        assert_eq!(Language::default(), Language::System);
        assert_eq!(serde_json::to_string(&Language::System)?, "\"system\"");
        assert_eq!(
            serde_json::from_str::<Language>("\"system\"")?,
            Language::System
        );
        assert_eq!(
            serde_json::from_str::<Language>("\"zh-CN\"")?,
            Language::Fixed(zh)
        );
        Ok(())
    }

    #[test]
    fn system_language_resolution_matches_macos_tags_and_falls_back_to_english() {
        let resolve = |tags: &[&str]| {
            let owned: Vec<String> = tags.iter().map(|s| (*s).to_owned()).collect();
            Locale::resolve_system(&owned).code()
        };
        assert_eq!(resolve(&["ja-JP", "en-US"]), "ja");
        assert_eq!(resolve(&["zh-Hans-CN", "en-US"]), "zh-CN");
        assert_eq!(resolve(&["zh-Hant-TW", "en-US"]), "zh-TW");
        assert_eq!(resolve(&["zh-Hant-HK"]), "zh-TW");
        assert_eq!(resolve(&["ko-KR"]), "ko");
        assert_eq!(resolve(&["de-DE"]), "de");
        assert_eq!(resolve(&["fr_FR"]), "fr");
        assert_eq!(resolve(&["es-MX"]), "es");
        assert_eq!(resolve(&["sv-SE", "nb-NO"]), "en");
        assert_eq!(resolve(&[]), "en");
    }
}
