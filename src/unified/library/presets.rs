use super::{EditError, Library, first_id};
use crate::file_types::{EXT_ARCHIVE, EXT_AUDIO, EXT_DOCUMENT, EXT_IMAGE, EXT_VIDEO};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilterId {
    All,
    Applications,
    Documents,
    Images,
    Audio,
    Videos,
    Archives,
    Folders,
    Custom(u64),
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Definition {
    pub id: FilterId,
    pub name: String,
    pub expression: String,
    // v1 readers know numeric IDs but reject new enum variants. Keep the
    // stock template separate from the persisted, editable definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<Cleanup>,
}
impl FilterId {
    pub(crate) fn original_name(self) -> Option<&'static str> {
        match self {
            Self::All => Some("All"),
            Self::Applications => Some("Applications"),
            Self::Documents => Some("Documents"),
            Self::Images => Some("Images"),
            Self::Audio => Some("Audio"),
            Self::Videos => Some("Videos"),
            Self::Archives => Some("Archives"),
            Self::Folders => Some("Folders"),
            Self::Custom(_) => None,
        }
    }
    pub(super) fn builtin(self) -> Definition {
        let ext = |extensions: &[&str]| format!("ext:{}", extensions.join(";"));
        let expression = match self {
            Self::All => String::new(),
            Self::Applications => "folder: *.app".into(),
            Self::Documents => ext(EXT_DOCUMENT),
            Self::Images => ext(EXT_IMAGE),
            Self::Audio => ext(EXT_AUDIO),
            Self::Videos => ext(EXT_VIDEO),
            Self::Archives => ext(EXT_ARCHIVE),
            Self::Folders => "folder:".into(),
            Self::Custom(_) => unreachable!(),
        };
        Definition {
            id: self,
            preset: None,
            name: self.original_name().expect("built-in").into(),
            expression,
        }
    }
    #[must_use]
    pub fn defaults() -> Vec<Definition> {
        let mut items = Self::types();
        items.extend(
            Cleanup::ALL
                .into_iter()
                .enumerate()
                .map(|(i, p)| p.definition(first_id() + i as u64)),
        );
        items
    }
    pub(super) fn types() -> Vec<Definition> {
        [
            Self::All,
            Self::Applications,
            Self::Documents,
            Self::Images,
            Self::Audio,
            Self::Videos,
            Self::Archives,
            Self::Folders,
        ]
        .map(Self::builtin)
        .into()
    }
}

/// Legacy Folira versions offered these as buttons with no stored definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Cleanup {
    Code,
    Large,
    Huge,
    Hogs,
    Dataless,
}

impl Cleanup {
    pub(super) const ALL: [Self; 5] = [
        Self::Code,
        Self::Large,
        Self::Huge,
        Self::Hogs,
        Self::Dataless,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Code => "Code",
            Self::Large => "Large · >100 MB",
            Self::Huge => "Huge · >1 GB",
            Self::Hogs => "Space hogs",
            Self::Dataless => "Cloud placeholder",
        }
    }

    fn expression(self) -> &'static str {
        match self {
            Self::Code => "ext:rs;py;js;ts;swift;cpp;c;h;go;java",
            Self::Large => "file: size:>100mb",
            Self::Huge => "file: size:>1gb",
            Self::Hogs => "DerivedData | node_modules | /target/ | /Library/Caches/ | .dmg",
            Self::Dataless => "dataless:",
        }
    }

    fn definition(self, id: u64) -> Definition {
        Definition {
            id: FilterId::Custom(id),
            name: self.name().into(),
            expression: self.expression().into(),
            preset: Some(self),
        }
    }
}

impl Definition {
    pub(super) fn opens_with_folders(&self) -> bool {
        self.preset == Some(Cleanup::Hogs) && self.expression == Cleanup::Hogs.expression()
    }

    #[must_use]
    pub(crate) fn original_name(&self) -> Option<&'static str> {
        self.preset
            .map(Cleanup::name)
            .or_else(|| self.id.original_name())
    }

    #[must_use]
    pub(crate) fn is_custom(&self) -> bool {
        self.original_name().is_none()
    }

    #[must_use]
    pub(crate) fn original_expression(&self) -> Option<&'static str> {
        static TYPES: std::sync::LazyLock<Vec<Definition>> =
            std::sync::LazyLock::new(FilterId::types);
        if let Some(preset) = self.preset {
            return Some(preset.expression());
        }
        TYPES
            .iter()
            .find(|item| item.id == self.id)
            .map(|item| item.expression.as_str())
    }
}

impl Library {
    // v0.2.0 rewrites the file without optional template metadata. Recognize a
    // complete factory set by its IDs and values, never a lone user shortcut.
    fn recover_template_ids(&mut self) {
        let matches =
            |f: &Definition, p: Cleanup| f.name == p.name() && f.expression == p.expression();
        let Some(FilterId::Custom(first)) = self
            .filters
            .iter()
            .find(|f| matches(f, Cleanup::ALL[0]))
            .map(|f| f.id)
        else {
            return;
        };
        let template = |f: &Definition| {
            let FilterId::Custom(id) = f.id else {
                return None;
            };
            Cleanup::ALL
                .get(id.checked_sub(first)? as usize)
                .copied()
                .filter(|&p| matches(f, p))
        };
        if self.filters.iter().filter_map(template).count() != Cleanup::ALL.len() {
            return;
        }
        let snapshots = self
            .history
            .iter_mut()
            .chain(self.bookmarks.iter_mut().map(|b| &mut b.state));
        for f in self
            .filters
            .iter_mut()
            .chain(snapshots.filter_map(|s| s.filter.as_mut()))
        {
            if let Some(preset) = template(f) {
                f.preset = Some(preset);
            }
        }
    }

    // Keep v1 numeric IDs, saved snapshots, and any edits to the existing
    // types. Seeding is in memory only until the next successful library edit.
    pub(super) fn install_cleanup(&mut self) {
        if self.cleanup_installed {
            return;
        }
        if self.filters.iter().all(|f| f.preset.is_none()) {
            self.recover_template_ids();
        }
        let mut at = self
            .filters
            .iter()
            .rposition(|f| !f.is_custom())
            .map_or(0, |i| i + 1);
        for preset in Cleanup::ALL {
            let filter = preset.definition(self.next);
            if self.filters.iter().any(|f| f.preset == Some(preset))
                || self.filter_conflict(&filter).is_some()
            {
                continue;
            }
            let Some(next) = self.next.checked_add(1) else {
                break;
            };
            self.filters.insert(at, filter);
            self.next = next;
            at += 1;
        }
        self.cleanup_installed = true;
    }

    pub(super) fn restore_defaults(&mut self) -> Result<(), EditError> {
        let mut defaults = FilterId::types();
        let previous = Cleanup::ALL.map(|preset| {
            self.filters
                .iter()
                .find(|f| f.preset == Some(preset))
                .map(|f| f.id)
        });
        self.filters.retain(Definition::is_custom);
        for (preset, previous_id) in Cleanup::ALL.into_iter().zip(previous) {
            let mut filter = preset.definition(self.next);
            // A user-saved equivalent in an older library takes precedence.
            if self.filter_conflict(&filter).is_some() {
                continue;
            }
            filter.id = if let Some(id) = previous_id {
                id
            } else {
                FilterId::Custom(self.allocate()?)
            };
            defaults.push(filter);
        }
        for f in &defaults {
            if let Some(reason) = self.filter_conflict(f) {
                return Err(reason);
            }
        }
        self.filters.splice(..0, defaults);
        Ok(())
    }
}
