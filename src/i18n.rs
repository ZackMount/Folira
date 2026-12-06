use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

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

#[cfg(test)]
mod tests {
    use super::Locale;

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
        Ok(())
    }
}
