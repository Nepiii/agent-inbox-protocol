//! RUSTSEC-2026-0459: the SQLite linked into the agent (bundled through
//! matrix-sdk-sqlite) must be 3.54.0 or newer. This asks the library itself at run
//! time, so it fails if the build ever links an older copy.

#[test]
fn the_linked_sqlite_is_3_54_or_newer() {
    let version = rusqlite::version();
    println!("linked SQLite {version}");
    assert!(
        rusqlite::version_number() >= 3_054_000,
        "linked SQLite {version} is older than 3.54.0"
    );
}
