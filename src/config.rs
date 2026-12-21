//! Saved connections (JSON in the OS config directory).

use std::path::PathBuf;

use anyhow::{Context, Result};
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: ConnId,
    pub name: String,
    pub driver: DriverKind,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// NOTE: currently stored as plain text (see README, roadmap).
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub use_tls: bool,
    #[serde(default)]
    pub tls_accept_invalid_certs: bool,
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
            database: None,
            use_tls: false,
            tls_accept_invalid_certs: false,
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
    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("dev", "datadam", "datadam")
            .map(|d| d.config_dir().join("connections.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!("Could not read {}: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path().context("No config directory found")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("Writing to {} failed", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // It contains passwords: readable by the owner only.
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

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

fn new_id() -> ConnId {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
}
