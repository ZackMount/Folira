use super::{Configuration, Connection, Permissions, TOKEN, fingerprint};
use anyhow::{Context, Result, ensure};
use rand::{RngCore, rngs::OsRng};
use security_framework::{
    item::{ItemClass, ItemSearchOptions},
    passwords::{self, PasswordOptions},
};
use serde_json::json;
use std::{path::PathBuf, thread};
use zeroize::Zeroizing;

const SERVICE: &str = "com.folira.desktop.mcp";
const ITEM_NOT_FOUND: i32 = -25300;
type Key = Zeroizing<[u8; 32]>;

pub(crate) struct Assignment {
    pub access: Permissions,
    pub format: Configuration,
    pub name: String,
}

impl Assignment {
    pub fn from_connection(connection: &Connection) -> Self {
        Self {
            access: connection.access.clone(),
            format: connection.format(),
            name: connection.name.clone(),
        }
    }

    fn validate(&self) -> Result<()> {
        let rights = &self.access;
        ensure!(
            (!rights.desktop.library || rights.folder.is_none())
                && (!rights.desktop.save || rights.desktop.library),
            "Search Library requires all enabled locations."
        );
        Ok(())
    }

    fn name(&self) -> String {
        if self.name.trim().is_empty() {
            match self.format {
                Configuration::Json => "JSON",
                Configuration::Codex => "Codex",
            }
            .into()
        } else {
            self.name.trim().chars().take(96).collect()
        }
    }

    fn issue(self) -> Result<(Connection, Key)> {
        self.validate()?;
        let mut key = Zeroizing::new([0; 32]);
        OsRng
            .try_fill_bytes(key.as_mut())
            .context("Generate MCP token")?;
        let digest = fingerprint(&self.access, &key)?.to_hex().to_string();
        Ok((
            Connection {
                name: self.name(),
                digest,
                issued: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                access: self.access,
                format: Some(self.format),
                account: None,
            },
            key,
        ))
    }
}

impl Configuration {
    fn render(self, key: &[u8; 32]) -> Result<String> {
        let exe = std::env::current_exe()?;
        let token = blake3::Hash::from(*key).to_hex();
        let mut env = json!({(TOKEN):token.as_str()});
        if let Some(home) = std::env::var_os("FOLIRA_DATA_HOME") {
            env["FOLIRA_DATA_HOME"] = PathBuf::from(home)
                .canonicalize()?
                .to_str()
                .context("UTF-8 data home")?
                .into();
        }
        let command = exe.to_str().context("UTF-8 Folira executable path")?;
        Ok(match self {
            Self::Json => serde_json::to_string_pretty(&json!({"mcpServers":{"folira":{
                "command":command,"args":["--mcp"],"env":env
            }}}))?,
            Self::Codex => {
                let mut text = format!(
                    "[mcp_servers.folira]\ncommand = {}\nargs = [\"--mcp\"]\nstartup_timeout_sec = 20\n\n[mcp_servers.folira.env]\n",
                    json!(command)
                );
                for (key, value) in env.as_object().expect("config environment") {
                    use std::fmt::Write as _;
                    writeln!(&mut text, "{key} = {value}")?;
                }
                text
            }
        })
    }
}

impl Connection {
    #[cfg(test)]
    pub fn issue(access: Permissions, format: Configuration) -> Result<(Self, String)> {
        let (grant, key) = Assignment {
            access,
            format,
            name: String::new(),
        }
        .issue()?;
        Ok((grant, format.render(&key)?))
    }

    // Check only metadata. If the item is gone, offer replacement before
    // authenticating instead of prompting once to copy and again to replace.
    pub fn key_present(&self) -> Result<bool> {
        let Some(account) = &self.account else {
            return Ok(false);
        };
        match ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(SERVICE)
            .account(account)
            .load_attributes(true)
            .search()
        {
            Ok(items) => Ok(!items.is_empty()),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(false),
            Err(e) => Err(e).context("Check Folira MCP Keychain entry"),
        }
    }

    fn key(&self) -> Result<Option<Key>> {
        let Some(account) = &self.account else {
            return Ok(None);
        };
        let query = PasswordOptions::new_generic_password(SERVICE, account);
        let bytes = match passwords::generic_password(query) {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(e) if e.code() == ITEM_NOT_FOUND => return Ok(None),
            Err(e) => return Err(e).context("Read Folira MCP key from Keychain"),
        };
        let mut key = Zeroizing::new([0; 32]);
        ensure!(bytes.len() == key.len(), "Invalid Folira keychain entry");
        key.copy_from_slice(&bytes);
        ensure!(
            self.matches(&fingerprint(&self.access, &key)?),
            "MCP key and grant do not match"
        );
        Ok(Some(key))
    }

    pub fn forget_key(&self) {
        if let Some(account) = &self.account {
            remove_async(account.clone());
        }
    }

    pub(super) fn updated(
        &self,
        change: Assignment,
        key: Option<&[u8; 32]>,
    ) -> Result<Option<Self>> {
        change.validate()?;
        let mut grant = self.clone();
        if change.access != self.access {
            let Some(key) = key else { return Ok(None) };
            grant.digest = fingerprint(&change.access, key)?.to_hex().to_string();
        }
        grant.name = change.name();
        grant.format = Some(change.format);
        grant.access = change.access;
        Ok(Some(grant))
    }
}

pub(crate) enum Operation {
    Create(Assignment),
    Copy(Connection),
    Update(Connection, Assignment),
    Replace(Connection, Assignment),
}

pub(crate) struct Prepared {
    pub before: Option<Connection>,
    pub grant: Connection,
    config: Option<Zeroizing<String>>,
    staged: bool,
}

impl Operation {
    pub fn original(&self) -> Option<&Connection> {
        match self {
            Self::Update(c, _) | Self::Copy(c) | Self::Replace(c, _) => Some(c),
            Self::Create(_) => None,
        }
    }

    // Keychain can wait for a user decision. All reads and writes run outside
    // the UI thread and outside the listener's connection and index locks.
    pub fn prepare(self) -> Result<Option<Prepared>> {
        match self {
            Self::Create(change) => Prepared::issue(None, change).map(Some),
            Self::Replace(old, change) => Prepared::issue(Some(old), change).map(Some),
            Self::Copy(old) => {
                let Some(key) = old.key()? else {
                    return Ok(None);
                };
                let text = old.format().render(&key)?;
                Ok(Some(Prepared {
                    before: Some(old.clone()),
                    grant: old,
                    config: Some(Zeroizing::new(text)),
                    staged: false,
                }))
            }
            Self::Update(old, change) => {
                let key = if old.access == change.access {
                    None
                } else {
                    old.key()?
                };
                let grant = old.updated(change, key.as_deref())?;
                Ok(grant.map(|grant| Prepared {
                    before: Some(old),
                    grant,
                    config: None,
                    staged: false,
                }))
            }
        }
    }
}

impl Prepared {
    fn issue(before: Option<Connection>, change: Assignment) -> Result<Self> {
        let (mut grant, key) = change.issue()?;
        let config = Zeroizing::new(grant.format().render(&key)?);
        // The initial digest is a unique, non-secret Keychain account. It
        // remains stable as the scope-bound authorization digest changes.
        let account = grant.digest.clone();
        passwords::set_generic_password(SERVICE, &account, key.as_ref())
            .context("Store Folira MCP key in Keychain")?;
        grant.account = Some(account);
        Ok(Self {
            before,
            grant,
            config: Some(config),
            staged: true,
        })
    }

    pub fn copy_only(&self) -> bool {
        self.config.is_some() && !self.staged
    }

    pub fn committed(mut self) -> Option<Zeroizing<String>> {
        if self.staged
            && let Some(old) = &self.before
        {
            old.forget_key();
        }
        self.staged = false;
        self.config.take()
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // Failed save, cancelled editor or a dropped completion channel.
        if self.staged {
            self.grant.forget_key();
        }
    }
}

fn remove_async(account: String) {
    if let Err(e) = thread::Builder::new()
        .name("MCP key removal".into())
        .spawn(move || {
            let query = PasswordOptions::new_generic_password(SERVICE, &account);
            if let Err(e) = passwords::delete_generic_password_options(query)
                && e.code() != ITEM_NOT_FOUND
            {
                crate::logging::warn("mcp", &format!("Remove Folira key from Keychain: {e}"));
            }
        })
    {
        crate::logging::warn("mcp", &format!("Start Keychain cleanup: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::super::identify;
    use super::*;

    #[test]
    fn legacy_permissions_require_confirmation_before_replacement() -> Result<()> {
        let (grant, _) = Connection::issue(Permissions::default(), Configuration::Codex)?;
        let mut json = serde_json::to_value(&grant)?;
        json.as_object_mut().unwrap().remove("format");
        let old = serde_json::from_value::<Connection>(json)?;
        assert!(matches!(old.format(), Configuration::Codex));
        assert!(!old.stored());
        assert!(Operation::Copy(old.clone()).prepare()?.is_none());
        let mut change = Assignment::from_connection(&old);
        change.name = "New name".to_owned();
        let saved = Operation::Update(old.clone(), change).prepare()?.unwrap();
        assert_eq!(saved.grant.id(), old.id());
        assert_eq!(saved.grant.name, "New name");
        assert_eq!(saved.grant.issued, old.issued);
        assert!(saved.committed().is_none());
        let mut change = Assignment::from_connection(&old);
        change.access.content = true;
        assert!(Operation::Update(old, change).prepare()?.is_none());
        Ok(())
    }

    #[test]
    fn reformat_and_scope_edit_preserve_the_client_key_and_only_persist_a_reference() -> Result<()>
    {
        let change = Assignment {
            name: "Test".to_owned(),
            access: Permissions::default(),
            format: Configuration::Json,
        };
        let (mut grant, key) = change.issue()?;
        grant.account = Some(grant.id().to_owned());
        let config = grant.format().render(&key)?;
        let config: serde_json::Value = serde_json::from_str(&config)?;
        let secret = config["mcpServers"]["folira"]["env"][TOKEN]
            .as_str()
            .unwrap();
        let mut edit = Assignment::from_connection(&grant);
        edit.format = Configuration::Codex;
        edit.access.desktop.show = true;
        let updated = grant.updated(edit, Some(&key))?.unwrap();
        assert_ne!(grant.id(), updated.id());
        assert_eq!(grant.row_id(), updated.row_id());
        assert_eq!(grant.issued, updated.issued);
        assert!(!serde_json::to_string(&updated)?.contains(secret));
        assert!(updated.format().render(&key)?.contains(secret));
        let (digest, rights) = identify(std::slice::from_ref(&updated), &key)?.unwrap();
        assert!(rights.desktop.show);
        assert!(updated.matches(&digest));
        assert!(!grant.matches(&digest));
        Ok(())
    }

    #[test]
    fn invalid_permission_combinations_never_reach_storage() -> Result<()> {
        let (grant, _) = Connection::issue(Permissions::default(), Configuration::Json)?;
        let mut edit = Assignment::from_connection(&grant);
        edit.access.desktop.save = true;
        assert!(grant.updated(edit, None).is_err());
        Ok(())
    }
}
