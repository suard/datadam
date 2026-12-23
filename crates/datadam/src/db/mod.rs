//! Database adapters: each implements the [`datadam_core::ports::Database`]
//! and [`datadam_core::ports::Connector`] ports for one kind of server (MySQL
//! and MariaDB for now, later e.g. PostgreSQL or SQLite).

pub mod mysql;
