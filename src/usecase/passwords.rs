//! Where a connection's password lives: in memory for the session, in the
//! keychain when it is saved, and never in the config file.

use crate::domain::{ConnId, ConnectionConfig};

/// Plain-text passwords from an older config: they are used this session,
/// and the ones to be saved are returned so they can move to the keychain.
/// They stay in the config until the keychain has them.
pub fn take_legacy(connections: &mut [ConnectionConfig]) -> Vec<(ConnId, String)> {
    let mut to_move = Vec::new();
    for cfg in connections {
        if let Some(p) = &cfg.legacy_password {
            cfg.password = p.clone();
            if cfg.save_password {
                to_move.push((cfg.id, p.clone()));
            }
        }
    }
    to_move
}

/// What to do in the keychain after the connection dialog is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeychainChange {
    Keep,
    Store(String),
    Remove,
}

/// Applies a saved connection dialog to `cfg`: the password in memory is
/// the one typed, else the one from this session. Returns what the keychain
/// needs. A plain-text copy from an old config goes once a new password is
/// on its way to the keychain, or saving is turned off; an untouched one
/// stays until the migration succeeds.
pub fn on_dialog_saved(
    cfg: &mut ConnectionConfig,
    typed: Option<String>,
    was_saving: bool,
    session: Option<String>,
) -> KeychainChange {
    cfg.password = typed.clone().or(session).unwrap_or_default();
    if !cfg.save_password {
        cfg.legacy_password = None;
        return KeychainChange::Remove;
    }
    let store = match typed {
        Some(p) => Some(p),
        // Saving was just turned on: store what we know.
        None if !was_saving && !cfg.password.is_empty() => Some(cfg.password.clone()),
        None => None,
    };
    match store {
        Some(p) => {
            cfg.legacy_password = None;
            KeychainChange::Store(p)
        }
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
    fn legacy_passwords_are_used_and_moved_when_saved() {
        let mut a = cfg();
        a.legacy_password = Some("old".into());
        let mut b = cfg();
        b.id = a.id + 1;
        b.legacy_password = Some("other".into());
        b.save_password = false;
        let c = cfg();
        let mut all = [a.clone(), b, c];
        assert_eq!(take_legacy(&mut all), [(a.id, "old".to_string())]);
        assert_eq!(all[0].password, "old");
        assert_eq!(all[1].password, "other");
        assert_eq!(all[0].legacy_password.as_deref(), Some("old"));
    }

    #[test]
    fn typed_password_is_stored() {
        let mut c = cfg();
        c.legacy_password = Some("old".into());
        let change = on_dialog_saved(&mut c, Some("new".into()), true, Some("s".into()));
        assert_eq!(change, KeychainChange::Store("new".into()));
        assert_eq!(c.password, "new");
        assert_eq!(c.legacy_password, None);
    }

    #[test]
    fn untouched_password_stays_where_it_is() {
        let mut c = cfg();
        c.legacy_password = Some("old".into());
        let change = on_dialog_saved(&mut c, None, true, Some("session".into()));
        assert_eq!(change, KeychainChange::Keep);
        assert_eq!(c.password, "session");
        assert_eq!(c.legacy_password.as_deref(), Some("old"));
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
        c.legacy_password = Some("old".into());
        let change = on_dialog_saved(&mut c, Some("typed".into()), true, None);
        assert_eq!(change, KeychainChange::Remove);
        assert_eq!(c.password, "typed");
        assert_eq!(c.legacy_password, None);
    }
}
