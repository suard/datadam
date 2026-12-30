//! Round trip through the real OS keychain.
//!
//! Skipped unless `DATADAM_TEST_KEYCHAIN=1`, because it writes (and removes)
//! an entry in the user's keychain:
//!
//! ```sh
//! DATADAM_TEST_KEYCHAIN=1 cargo test -p datadam-infra --test keychain
//! ```

use datadam_core::ports::SecretStore;
use datadam_infra::KeyringStore;

#[test]
fn keychain_round_trip() {
    if std::env::var("DATADAM_TEST_KEYCHAIN").as_deref() != Ok("1") {
        eprintln!("DATADAM_TEST_KEYCHAIN not set — test skipped");
        return;
    }
    let secrets = KeyringStore;
    // An id no real connection has.
    let id = u64::MAX - std::process::id() as u64;
    assert_eq!(secrets.get(id).unwrap(), None);
    secrets.set(id, "s3cret 'with' quotes").unwrap();
    assert_eq!(
        secrets.get(id).unwrap().as_deref(),
        Some("s3cret 'with' quotes")
    );
    secrets.set(id, "changed").unwrap();
    assert_eq!(secrets.get(id).unwrap().as_deref(), Some("changed"));
    // Known to be empty is not the same as nothing known.
    secrets.set(id, "").unwrap();
    assert_eq!(secrets.get(id).unwrap().as_deref(), Some(""));
    secrets.delete(id).unwrap();
    assert_eq!(secrets.get(id).unwrap(), None);
    // Deleting again is fine.
    secrets.delete(id).unwrap();
}
