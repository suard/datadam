//! Where a connection's password lives: in memory for the session, in the
//! keychain when it is saved, and never in the config file.

use crate::domain::ConnectionConfig;

/// What to do in the keychain after the connection dialog is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeychainChange {
    Keep,
    Store(String),
    Remove,
}

/// Applies a saved connection dialog to `cfg`: the password in memory is
/// the one typed, else the one from this session. Returns what the keychain
/// needs.
pub fn on_dialog_saved(
    cfg: &mut ConnectionConfig,
    typed: Option<String>,
    was_saving: bool,
    session: Option<String>,
) -> KeychainChange {
    cfg.password = typed.clone().or(session).unwrap_or_default();
    if !cfg.save_password {
        return KeychainChange::Remove;
    }
    let store = match typed {
        Some(p) => Some(p),
        // Saving was just turned on: store what we know.
        None if !was_saving && !cfg.password.is_empty() => Some(cfg.password.clone()),
        None => None,
    };
    match store {
        Some(p) => KeychainChange::Store(p),
        None => KeychainChange::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::DriverKind;

    fn cfg() -> ConnectionConfig {
        ConnectionConfig::new(DriverKind::MySql)
    }

    #[test]
    fn typed_password_is_stored() {
        let mut c = cfg();
        let change = on_dialog_saved(&mut c, Some("new".into()), true, Some("s".into()));
        assert_eq!(change, KeychainChange::Store("new".into()));
        assert_eq!(c.password, "new");
    }

    #[test]
    fn untouched_password_stays_where_it_is() {
        let mut c = cfg();
        let change = on_dialog_saved(&mut c, None, true, Some("session".into()));
        assert_eq!(change, KeychainChange::Keep);
        assert_eq!(c.password, "session");
    }

    #[test]
    fn turning_saving_on_stores_the_session_password() {
        let mut c = cfg();
        let change = on_dialog_saved(&mut c, None, false, Some("session".into()));
        assert_eq!(change, KeychainChange::Store("session".into()));
    }

    #[test]
    fn turning_saving_off_removes_it() {
        let mut c = cfg();
        c.save_password = false;
        let change = on_dialog_saved(&mut c, Some("typed".into()), true, None);
        assert_eq!(change, KeychainChange::Remove);
        assert_eq!(c.password, "typed");
    }
}
