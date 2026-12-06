// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

const TAG: &str = "\"one\"";
const BODY: &[u8] = br#"{"schema_version":1,"project":"partly","application_id":"app","environment":"dev","revision":2,"flags":{}}"#;

fn client(dir: &Path, key: &str) -> PolicyCache {
    PolicyCache::new(dir, "https://example.test", "dev", "app", key).unwrap()
}

#[test]
fn private_atomic_restart_scope_and_revocation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("private");
    let owner = client(&dir, "first");
    let contender = client(&dir, "first");
    assert!(!dir.exists());
    owner.run("save", TAG, BODY).unwrap();
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(&owner.path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(contender.run("load", "", &[]).err(), Some(UNAVAILABLE));
    assert!(client(&dir, "next").run("load", "", &[]).unwrap().is_none());
    let temp = owner.path.with_extension("tmp");
    fs::create_dir(&temp).unwrap();
    assert_eq!(
        owner.run("save", "\"other\"", b"new").err(),
        Some(UNAVAILABLE)
    );
    assert_eq!(owner.run("load", "", &[]).unwrap().unwrap().etag, TAG);
    fs::remove_dir(&temp).unwrap();
    fs::write(temp, "interrupted").unwrap();
    owner.run("close", "", &[]).unwrap();
    let snapshot = contender.run("load", "", &[]).unwrap().unwrap();
    assert_eq!(snapshot.body.as_bytes(), BODY);
    contender.run("confirm", TAG, &[]).unwrap();
    assert!(contender.run("confirm", "\"other\"", &[]).is_err());
    client(&dir, "first").run("revoke", "", &[]).unwrap();
    assert_eq!(contender.run("save", TAG, BODY).err(), Some(REVOKED));
    assert_eq!(
        client(&dir, "first").run("load", "", &[]).err(),
        Some(REVOKED)
    );
}

#[test]
fn reject_corrupt_substituted_future_or_untrusted_files() {
    let dir = tempfile::tempdir().unwrap();
    let private = dir.path().join("cache");
    let cache = client(&private, "key");
    let other = client(&private, "other");
    cache.run("save", TAG, BODY).unwrap();
    fs::copy(&cache.path, &other.path).unwrap();
    assert_eq!(other.run("load", "", &[]).err(), Some(INVALID));
    File::open(&cache.path)
        .unwrap()
        .set_modified(SystemTime::now() + std::time::Duration::from_secs(120))
        .unwrap();
    assert_eq!(cache.run("load", "", &[]).err(), Some(INVALID));
    fs::write(&cache.path, b"truncated").unwrap();
    assert_eq!(cache.run("load", "", &[]).err(), Some(INVALID));
    fs::remove_file(&cache.path).unwrap();
    symlink(&other.path, &cache.path).unwrap();
    assert_eq!(cache.run("load", "", &[]).err(), Some(INVALID));
    // A late revocation must remain durable after shutdown releases the writer lock.
    cache.run("close", "", &[]).unwrap();
    cache.run("revoke", "", &[]).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        client(&private, "new").run("save", TAG, BODY).err(),
        Some(UNAVAILABLE)
    );
}

#[test]
fn equivalent_origins_share_the_credential_revocation_marker() {
    let dir = tempfile::tempdir().unwrap();
    let private = dir.path().join("cache");
    assert!(PolicyCache::new(&private, "broken", "dev", "app", "key").is_err());
    assert!(!private.exists());
    for (original, alias) in [
        ("https://example.test", "HTTPS://EXAMPLE.TEST:0443/"),
        ("http://[::1]", "http://[0:0:0:0:0:0:0:1]:080"),
        ("https://xn--bcher-kva.example", "https://bücher.example"),
    ] {
        let cache = |origin| PolicyCache::new(&private, origin, "dev", "app", "key").unwrap();
        cache(original).run("save", TAG, BODY).unwrap();
        assert_eq!(
            cache(alias).run("load", "", &[]).unwrap().unwrap().etag,
            TAG
        );
        cache(alias).run("revoke", "", &[]).unwrap();
        assert_eq!(cache(original).run("load", "", &[]).err(), Some(REVOKED));
    }
}
