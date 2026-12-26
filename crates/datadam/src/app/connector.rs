//! Connecting with the adapter that fits a connection's type.

use std::sync::Arc;

use async_trait::async_trait;
use datadam_core::domain::{ConnectionConfig, DriverKind};
use datadam_core::error::DbError;
use datadam_core::ports::{Connector, Database};

/// Hands each connection to the connector for its [`DriverKind`]. `main.rs`
/// fills in the adapters.
pub struct DriverConnector {
    /// For MySQL and MariaDB.
    pub mysql: Arc<dyn Connector>,
    pub postgres: Arc<dyn Connector>,
}

#[async_trait]
impl Connector for DriverConnector {
    async fn connect(&self, cfg: &ConnectionConfig) -> Result<Arc<dyn Database>, DbError> {
        let connector = match cfg.driver {
            DriverKind::MySql | DriverKind::MariaDb => &self.mysql,
            DriverKind::Postgres => &self.postgres,
        };
        connector.connect(cfg).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::testing::{FakeConnector, FakeDatabase};

    #[tokio::test]
    async fn each_type_gets_its_own_connector() {
        for kind in [DriverKind::MySql, DriverKind::MariaDb, DriverKind::Postgres] {
            let fake = |flavor| {
                let db = FakeDatabase::with_flavor(flavor);
                Arc::new(FakeConnector::to(Arc::new(db)))
            };
            let (mysql, postgres) = (fake(DriverKind::MySql), fake(DriverKind::Postgres));
            let connector = DriverConnector {
                mysql: mysql.clone(),
                postgres: postgres.clone(),
            };
            let mut cfg = ConnectionConfig::new(kind);
            cfg.password = "secret".into();
            let db = connector.connect(&cfg).await.expect("connects");

            let is_postgres = kind == DriverKind::Postgres;
            assert_eq!(db.server_info().flavor == DriverKind::Postgres, is_postgres);
            let (used, other) = if is_postgres {
                (postgres, mysql)
            } else {
                (mysql, postgres)
            };
            assert_eq!(used.connects.lock().unwrap()[0].password, "secret");
            assert!(other.connects.lock().unwrap().is_empty(), "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_refusal_comes_through() {
        let connector = DriverConnector {
            mysql: Arc::new(FakeConnector::refusing()),
            postgres: Arc::new(FakeConnector::refusing()),
        };
        let cfg = ConnectionConfig::new(DriverKind::Postgres);
        let result = connector.connect(&cfg).await;
        assert!(matches!(result, Err(DbError::Unreachable(_))));
    }
}
