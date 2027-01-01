//! Saved connections: what a connection is and what it may do. Where they
//! are stored is not decided here.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

pub type ConnId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriverKind {
    MySql,
    MariaDb,
    Postgres,
}

impl DriverKind {
    /// The kinds a user can pick.
    pub const ALL: [DriverKind; 3] = [DriverKind::MySql, DriverKind::MariaDb, DriverKind::Postgres];

    pub fn label(self) -> &'static str {
        match self {
            DriverKind::MySql => "MySQL",
            DriverKind::MariaDb => "MariaDB",
            DriverKind::Postgres => "PostgreSQL",
        }
    }

    /// Whether its protocol can compress. That of PostgreSQL can't.
    pub fn can_compress(self) -> bool {
        matches!(self, DriverKind::MySql | DriverKind::MariaDb)
    }

    pub fn default_port(self) -> u16 {
        match self {
            DriverKind::MySql | DriverKind::MariaDb => 3306,
            DriverKind::Postgres => 5432,
        }
    }

    pub fn default_user(self) -> &'static str {
        match self {
            DriverKind::MySql | DriverKind::MariaDb => "root",
            DriverKind::Postgres => "postgres",
        }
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

    /// The one of the two that allows less without a question.
    pub fn stricter(self, other: Self) -> Self {
        let strictest = [Self::ReadOnly, Self::Cautious];
        let either = strictest.into_iter().find(|m| [self, other].contains(m));
        either.unwrap_or(Self::Normal)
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
    /// saved passwords are in the [`crate::ports::SecretStore`].
    #[serde(skip)]
    pub password: String,
    /// Keep the password in the OS keychain; when off, it is asked on connect.
    #[serde(default = "yes")]
    pub save_password: bool,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub use_tls: bool,
    #[serde(default)]
    pub tls_accept_invalid_certs: bool,
    /// Sessions, which are for SQL tabs and exports, may ask the server to compress
    /// what it sends: see [`DriverKind::can_compress`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compress: bool,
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
            .field("save_password", &self.save_password)
            .field("database", &self.database)
            .field("use_tls", &self.use_tls)
            .field("tls_accept_invalid_certs", &self.tls_accept_invalid_certs)
            .field("compress", &self.compress)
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
            user: driver.default_user().into(),
            password: String::new(),
            save_password: true,
            database: None,
            use_tls: false,
            tls_accept_invalid_certs: false,
            compress: false,
            mode: ConnectionMode::Normal,
        }
    }

    pub fn display_name(&self) -> String {
        if self.has_name() {
            self.name.clone()
        } else {
            format!("{}@{}", self.user, self.address())
        }
    }

    /// Without one, [`Self::display_name`] has the user and the server.
    pub fn has_name(&self) -> bool {
        !self.name.trim().is_empty()
    }

    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// The one database that a PostgreSQL connection is to: without a choice
    /// the server takes the one named after the user. `None` for MySQL and
    /// MariaDB, where a connection reaches them all.
    pub fn server_database(&self) -> Option<&str> {
        match self.driver {
            DriverKind::MySql | DriverKind::MariaDb => None,
            DriverKind::Postgres => {
                let chosen = self.database.as_deref().filter(|d| !d.is_empty());
                Some(chosen.unwrap_or(&self.user))
            }
        }
    }

    /// The server in words, with the database that belongs to it.
    pub fn server(&self) -> String {
        match self.server_database() {
            Some(database) => format!("{database} on {}", self.address()),
            None => self.address(),
        }
    }

    /// Whether a session made with `old` has to be replaced for these settings
    /// to apply: all that the server gets to see. A new field has to be put
    /// on one of the two sides here.
    pub fn needs_new_session(&self, old: &Self) -> bool {
        let Self {
            driver,
            host,
            port,
            user,
            password,
            database,
            use_tls,
            tls_accept_invalid_certs,
            compress,
            mode,
            // Only Datadam uses these.
            id: _,
            name: _,
            save_password: _,
        } = self;
        *driver != old.driver
            || *host != old.host
            || *port != old.port
            || *user != old.user
            || *password != old.password
            || *database != old.database
            || *use_tls != old.use_tls
            || *tls_accept_invalid_certs != old.tls_accept_invalid_certs
            || *compress != old.compress
            // Read only is set on the server too; asking first is not.
            || mode.allows_writes() != old.mode.allows_writes()
    }

    /// The schema a new SQL tab starts in. A PostgreSQL connection names a
    /// database, which holds schemas and is not one: the server's own search
    /// path applies.
    pub fn default_schema(&self) -> Option<String> {
        match self.driver {
            DriverKind::MySql | DriverKind::MariaDb => self.database.clone(),
            DriverKind::Postgres => None,
        }
    }
}

/// Whether `host` is certainly the computer Datadam runs on, going by how it is
/// written: nothing is looked up. A tunnel to another server looks local too.
pub fn is_this_computer(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let address = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        // A path to a socket.
        || host.starts_with('/')
        || (address.unwrap_or(&host).parse()).is_ok_and(|ip: IpAddr| ip.is_loopback())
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
    fn old_plain_text_password_is_dropped() {
        let json = r#"{"id":1,"name":"x","driver":"MySql","host":"h","port":3306,
            "user":"u","password":"old-secret"}"#;
        let cfg: ConnectionConfig = serde_json::from_str(json).unwrap();
        assert!(cfg.password.is_empty());
        assert!(cfg.save_password);
        assert_eq!(cfg.mode, ConnectionMode::Normal);
        assert!(!serde_json::to_string(&cfg).unwrap().contains("old-secret"));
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

    #[test]
    fn a_postgres_connection_starts_with_its_own_defaults() {
        let cfg = ConnectionConfig::new(DriverKind::Postgres);
        assert_eq!((cfg.port, cfg.user.as_str()), (5432, "postgres"));
        assert_eq!(cfg.driver.label(), "PostgreSQL");
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        assert_eq!((cfg.port, cfg.user.as_str()), (3306, "root"));
    }

    #[test]
    fn every_kind_is_offered() {
        use DriverKind::{MariaDb, MySql, Postgres};
        assert_eq!(DriverKind::ALL, [MySql, MariaDb, Postgres]);
    }

    #[test]
    fn only_a_mysql_database_is_a_schema() {
        let schema = |driver| {
            let mut cfg = ConnectionConfig::new(driver);
            cfg.database = Some("shop".into());
            cfg.default_schema()
        };
        assert_eq!(schema(DriverKind::MySql).as_deref(), Some("shop"));
        assert_eq!(schema(DriverKind::MariaDb).as_deref(), Some("shop"));
        assert_eq!(schema(DriverKind::Postgres), None);
    }

    #[test]
    fn a_postgres_server_is_named_with_its_database() {
        let server = |driver, database: Option<&str>| {
            let mut cfg = ConnectionConfig::new(driver);
            cfg.host = "db.example.com".into();
            cfg.user = "bob".into();
            cfg.database = database.map(str::to_string);
            cfg.server()
        };
        let postgres = |database| server(DriverKind::Postgres, database);
        assert_eq!(postgres(Some("shop")), "shop on db.example.com:5432");
        // The server takes the name of the user then.
        assert_eq!(postgres(None), "bob on db.example.com:5432");
        assert_eq!(postgres(Some("")), "bob on db.example.com:5432");
        for driver in [DriverKind::MySql, DriverKind::MariaDb] {
            assert_eq!(server(driver, Some("shop")), "db.example.com:3306");
        }
    }

    #[test]
    fn what_the_server_sees_needs_a_new_session() {
        let old = ConnectionConfig::new(DriverKind::MySql);
        let changed = |change: fn(&mut ConnectionConfig)| {
            let mut new = old.clone();
            change(&mut new);
            new.needs_new_session(&old)
        };
        assert!(!changed(|_| {}));
        assert!(!changed(|c| c.name = "Shop".into()));
        assert!(!changed(|c| c.save_password = false));
        assert!(!changed(|c| c.mode = ConnectionMode::Cautious));

        assert!(changed(|c| c.driver = DriverKind::MariaDb));
        assert!(changed(|c| c.host = "db.example".into()));
        assert!(changed(|c| c.port = 3307));
        assert!(changed(|c| c.user = "app".into()));
        assert!(changed(|c| c.password = "secret".into()));
        assert!(changed(|c| c.database = Some("shop".into())));
        assert!(changed(|c| c.use_tls = !c.use_tls));
        assert!(changed(|c| c.tls_accept_invalid_certs = true));
        assert!(changed(|c| c.compress = true));
        assert!(changed(|c| c.mode = ConnectionMode::ReadOnly));
    }

    #[test]
    fn only_this_computer_is_this_computer() {
        for host in [
            "",
            "  ",
            "localhost",
            " LocalHost ",
            "db.localhost",
            "127.0.0.1",
            "127.8.9.1",
            "::1",
            "[::1]",
            "/tmp/mysql.sock",
        ] {
            assert!(is_this_computer(host), "{host:?}");
        }
        for host in [
            "localhost.example.com",
            "notlocalhost",
            "127.example.com",
            "127.0.0.1.example.com",
            "10.0.0.1",
            "192.168.1.5",
            "mymac.local",
            "db",
            "0.0.0.0",
            "::2",
        ] {
            assert!(!is_this_computer(host), "{host:?}");
        }
    }

    #[test]
    fn the_stricter_mode_does_not_depend_on_the_order() {
        use ConnectionMode::{Cautious, Normal, ReadOnly};
        for (a, b, stricter) in [
            (Normal, Normal, Normal),
            (Normal, Cautious, Cautious),
            (Normal, ReadOnly, ReadOnly),
            (Cautious, Cautious, Cautious),
            (Cautious, ReadOnly, ReadOnly),
            (ReadOnly, ReadOnly, ReadOnly),
        ] {
            assert_eq!((a.stricter(b), b.stricter(a)), (stricter, stricter));
        }
    }

    #[test]
    fn leaving_read_only_needs_a_new_session() {
        let mut old = ConnectionConfig::new(DriverKind::Postgres);
        old.mode = ConnectionMode::ReadOnly;
        for mode in [ConnectionMode::Normal, ConnectionMode::Cautious] {
            let new = ConnectionConfig {
                mode,
                ..old.clone()
            };
            assert!(new.needs_new_session(&old));
        }
    }
}
