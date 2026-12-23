//! Saved connections: what a connection is and what it may do. Where they
//! are stored is not decided here.

use serde::{Deserialize, Serialize};

pub type ConnId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriverKind {
    MySql,
    MariaDb,
}

impl DriverKind {
    pub const ALL: [DriverKind; 2] = [DriverKind::MySql, DriverKind::MariaDb];

    pub fn label(self) -> &'static str {
        match self {
            DriverKind::MySql => "MySQL",
            DriverKind::MariaDb => "MariaDB",
        }
    }

    pub fn default_port(self) -> u16 {
        3306
    }
}

/// What a connection may do. A guard rail against accidents (e.g. on
/// production), not a security boundary: use database grants for that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionMode {
    /// Only reads: writing SQL and row edits are refused, and the session is
    /// `READ ONLY` on the server too.
    ReadOnly,
    #[default]
    Normal,
    /// Reads and writes, but asks for confirmation before changing data.
    Cautious,
}

impl ConnectionMode {
    pub const ALL: [ConnectionMode; 3] = [
        ConnectionMode::ReadOnly,
        ConnectionMode::Normal,
        ConnectionMode::Cautious,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConnectionMode::ReadOnly => "Read only",
            ConnectionMode::Normal => "Normal",
            ConnectionMode::Cautious => "Cautious",
        }
    }

    /// Writing SQL and row edits are allowed at all.
    pub fn allows_writes(self) -> bool {
        self != ConnectionMode::ReadOnly
    }

    /// Changing data needs the user's confirmation first.
    pub fn confirms_writes(self) -> bool {
        self == ConnectionMode::Cautious
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: ConnId,
    pub name: String,
    pub driver: DriverKind,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// The password typed this session. Never written to the config file;
    /// saved passwords are in the OS keychain.
    #[serde(skip)]
    pub password: String,
    /// A plain-text password from an older config. Kept only until it has been
    /// moved to the keychain.
    #[serde(default, rename = "password", skip_serializing_if = "Option::is_none")]
    pub legacy_password: Option<String>,
    /// Keep the password in the OS keychain; when off, it is asked on connect.
    #[serde(default = "yes")]
    pub save_password: bool,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub use_tls: bool,
    #[serde(default)]
    pub tls_accept_invalid_certs: bool,
    #[serde(default)]
    pub mode: ConnectionMode,
}

fn yes() -> bool {
    true
}

/// Leaves the password out, so it can't end up in a log.
impl std::fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted = |set: bool| if set { "<redacted>" } else { "<none>" };
        f.debug_struct("ConnectionConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("driver", &self.driver)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &redacted(!self.password.is_empty()))
            .field("legacy_password", &redacted(self.legacy_password.is_some()))
            .field("save_password", &self.save_password)
            .field("database", &self.database)
            .field("use_tls", &self.use_tls)
            .field("tls_accept_invalid_certs", &self.tls_accept_invalid_certs)
            .field("mode", &self.mode)
            .finish()
    }
}

impl ConnectionConfig {
    pub fn new(driver: DriverKind) -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            driver,
            host: "localhost".into(),
            port: driver.default_port(),
            user: "root".into(),
            password: String::new(),
            legacy_password: None,
            save_password: true,
            database: None,
            use_tls: false,
            tls_accept_invalid_certs: false,
            mode: ConnectionMode::Normal,
        }
    }

    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            format!("{}@{}:{}", self.user, self.host, self.port)
        } else {
            self.name.clone()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppConfig {
    pub connections: Vec<ConnectionConfig>,
}

impl AppConfig {
    pub fn get(&self, id: ConnId) -> Option<&ConnectionConfig> {
        self.connections.iter().find(|c| c.id == id)
    }

    pub fn upsert(&mut self, cfg: ConnectionConfig) {
        match self.connections.iter_mut().find(|c| c.id == cfg.id) {
            Some(existing) => *existing = cfg,
            None => self.connections.push(cfg),
        }
    }

    pub fn remove(&mut self, id: ConnId) {
        self.connections.retain(|c| c.id != id);
    }
}

pub fn new_id() -> ConnId {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_is_never_serialized() {
        let mut cfg = ConnectionConfig::new(DriverKind::MySql);
        cfg.password = "hunter2".into();
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("hunter2"), "{json}");
        assert!(!json.contains("\"password\""), "{json}");
        assert!(!format!("{cfg:?}").contains("hunter2"));
    }

    #[test]
    fn old_plain_text_password_is_read_as_legacy() {
        let json = r#"{"id":1,"name":"x","driver":"MySql","host":"h","port":3306,
            "user":"u","password":"old-secret"}"#;
        let cfg: ConnectionConfig = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.legacy_password.as_deref(), Some("old-secret"));
        assert!(cfg.password.is_empty());
        assert!(cfg.save_password);
        assert_eq!(cfg.mode, ConnectionMode::Normal);
        // Written back as long as it has not been migrated.
        assert!(serde_json::to_string(&cfg).unwrap().contains("old-secret"));
    }

    #[test]
    fn mode_round_trips() {
        let mut cfg = ConnectionConfig::new(DriverKind::MySql);
        cfg.mode = ConnectionMode::ReadOnly;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains(r#""mode":"read_only""#), "{json}");
        let back: ConnectionConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.mode, ConnectionMode::ReadOnly);
    }
}
