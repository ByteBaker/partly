// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::ApiError;
use partly::evaluator::Flag;
use serde_json::json;
use std::collections::BTreeMap;

fn memory_store() -> Result<Store, ApiError> {
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(include_str!("../../migrations/000_initial.sql"))?;
    Ok(Store {
        path: PathBuf::new(),
        connection: Some(connection),
        sessions: HashMap::new(),
        lock: None,
        policy_reads: Default::default(),
        policies: Default::default(),
    })
}

#[test]
fn failed_writes_preserve_cached_policy_and_committed_changes_replace_it() -> Result<(), ApiError> {
    let mut store = memory_store()?;
    let flag: Flag = serde_json::from_value(json!({"mode":"typed","result_type":"string","selected":"yes","other":"no","rollout":{"mode":"enabled"}})).unwrap();
    store.save_flag("admin", "development", "flag", &flag, true)?;
    let app = store.save_application("admin", "development", None, "App", &["flag".into()])?;
    let version = store.flag_version("development", Some("flag"))?;
    let secret = &key_digest(app.keys[0].secret.as_deref().unwrap());
    let before = store.app_policy(secret, "development", &app.id)?;
    let mut changed = flag;
    if let Flag::Typed { rollout, .. } = &mut changed {
        **rollout = Flag::Disabled {};
    }
    store.db()?.execute_batch("CREATE TRIGGER reject_audit BEFORE INSERT ON audits BEGIN SELECT RAISE(ABORT, 'test failure'); END;")?;
    assert!(
        store
            .save_flag("admin", "development", "flag", &changed, false)
            .is_err()
    );
    assert_eq!(
        store
            .app_policy(secret, "development", &app.id)?
            .body
            .as_ptr(),
        before.body.as_ptr()
    );
    assert_eq!(
        store
            .policy_reads
            .lookup(secret, "development", &app.id)
            .unwrap()
            .body
            .as_ptr(),
        before.body.as_ptr()
    );
    assert_eq!(store.flag_version("development", Some("flag"))?, version);
    store.db()?.execute_batch("DROP TRIGGER reject_audit;")?;
    store.save_flag("admin", "development", "flag", &changed, false)?;
    assert!(store.flag_version("development", Some("flag"))? > version);
    assert!(
        store
            .policy_reads
            .lookup(secret, "development", &app.id)
            .is_none()
    );
    let saved: partly::evaluator::Policy =
        serde_json::from_slice(&store.app_policy(secret, "development", &app.id)?.body).unwrap();
    assert_eq!(
        serde_json::to_value(&saved.flags["flag"]).unwrap(),
        serde_json::to_value(changed).unwrap()
    );
    assert_eq!(saved.schema_version, 2);
    store.delete_flag("admin", "development", "flag")?;
    let deleted: partly::evaluator::Policy =
        serde_json::from_slice(&store.app_policy(secret, "development", &app.id)?.body).unwrap();
    assert!(deleted.flags.is_empty());
    assert_eq!(deleted.schema_version, 1);
    Ok(())
}

#[test]
fn repeated_reads_use_the_cached_revision_without_decoding_rules() -> Result<(), ApiError> {
    let mut store = memory_store()?;
    store.save_flag("admin", "development", "flag", &Flag::Enabled {}, true)?;
    let app = store.save_application("admin", "development", None, "App", &["flag".into()])?;
    // An invalid stored regex detects read-time compilation; only this test bypasses writes.
    store.db()?.execute(
        "UPDATE flags SET config = ?1",
        [r#"{"mode":"custom","action":"enable","groups":[[{"k":"id","op":"regex","v":"["}]]}"#],
    )?;
    assert!(store.policy("development")?.flags.contains_key("flag"));
    let response = store.app_policy(
        &key_digest(app.keys[0].secret.as_deref().unwrap()),
        "development",
        &app.id,
    )?;
    assert!(
        serde_json::from_slice::<partly::evaluator::Policy>(&response.body)
            .unwrap()
            .flags
            .contains_key("flag")
    );
    store.db()?.execute(
        "UPDATE environments SET revision = revision + 1 WHERE name = 'development'",
        [],
    )?;
    assert!(store.policy("development").is_err());
    Ok(())
}

#[test]
fn encoded_app_policies_remain_bounded_and_evicted_apps_rebuild_identical_content()
-> Result<(), ApiError> {
    let mut store = memory_store()?;
    let env = "development";
    let mut apps = Vec::new();
    for n in 0..=app_policy::MAX_APP_POLICIES {
        let app = store.save_application("admin", env, None, &format!("App {n}"), &[])?;
        apps.push((app.id, key_digest(app.keys[0].secret.as_deref().unwrap())));
    }
    let mut warmed = Vec::new();
    for (id, key) in &apps {
        warmed.push(store.app_policy(key, env, id)?);
    }
    assert_eq!(store.policy_reads.sizes().0, app_policy::MAX_APP_POLICIES);
    let mut evicted = apps
        .iter()
        .zip(warmed)
        .filter(|((id, key), _)| store.policy_reads.lookup(key, env, id).is_none());
    let ((id, key), previous) = evicted.next().expect("one cache entry was evicted");
    assert!(evicted.next().is_none());
    let rebuilt = store.app_policy(key, env, id)?;
    assert_ne!(rebuilt.body.as_ptr(), previous.body.as_ptr());
    assert_eq!(rebuilt.body, previous.body);
    assert_eq!(rebuilt.etag, previous.etag);
    Ok(())
}

#[test]
fn only_successful_exact_credentials_enter_the_bounded_hot_cache() -> Result<(), ApiError> {
    let mut store = memory_store()?;
    let env = "development";
    let app = store.save_application("admin", env, None, "Service", &[])?;
    let mut digests = vec![];
    for n in 0..=app_policy::MAX_HOT_KEYS {
        let key = store.create_key("admin", env, &app.id, &format!("key{n}"))?;
        digests.push(key_digest(key.secret.as_deref().unwrap()));
    }
    for digest in &digests {
        store.app_policy(digest, env, &app.id)?;
    }
    assert_eq!(store.policy_reads.sizes(), (1, app_policy::MAX_HOT_KEYS));
    let last = digests.last().unwrap();
    assert!(store.policy_reads.lookup(last, env, &app.id).is_some());
    assert!(
        store
            .policy_reads
            .lookup(last, "production", &app.id)
            .is_none()
    );
    assert!(store.policy_reads.lookup(last, env, "unknown").is_none());
    let unknown = key_digest("unknown bearer");
    assert!(store.app_policy(&unknown, env, &app.id).is_err());
    assert!(store.policy_reads.lookup(&unknown, env, &app.id).is_none());
    Ok(())
}

#[tokio::test]
async fn cancelled_cold_fill_cannot_publish_past_a_revocation() -> Result<(), ApiError> {
    let mut store = memory_store()?;
    let app = store.save_application("admin", "development", None, "Service", &[])?;
    let digest = key_digest(app.keys[0].secret.as_deref().unwrap());
    let key_id = app.keys[0].id.clone();
    let state = crate::state::App::new(store);
    let cold = state.clone();
    let app_id = app.id.clone();
    let (locked, acquired) = tokio::sync::oneshot::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let reader = tokio::spawn(async move {
        cold.run(move |s| {
            locked.send(()).unwrap();
            wait.recv().unwrap();
            s.app_policy(&digest, "development", &app_id)
        })
        .await
    });
    acquired.await.unwrap();
    let writer = state.clone();
    let revoke = tokio::spawn(async move {
        writer
            .run(move |s| s.change_key("admin", &key_id, None))
            .await
    });
    reader.abort();
    resume.send(()).unwrap();
    revoke.await.unwrap()?;
    assert!(
        state
            .policy_reads
            .lookup(&digest, "development", &app.id)
            .is_none()
    );
    let rejected = state
        .run(move |s| s.app_policy(&digest, "development", &app.id))
        .await;
    assert_eq!(rejected.err().expect("revoked key").1, "key_revoked");
    Ok(())
}

#[test]
fn aggregate_regex_limit_rolls_back_the_flag_revision_and_audit() -> Result<(), ApiError> {
    let mut store = memory_store()?;
    let flag: Flag = serde_json::from_value(
        json!({"mode":"custom","action":"enable","groups":[[{"k":"id","op":"regex","v":"^user"}]]}),
    )
    .unwrap();
    for i in 0..64 {
        store.save_flag("admin", "development", &format!("f_{i}"), &flag, true)?;
    }
    let before = serde_json::to_value(store.policy("development")?).unwrap();
    assert!(
        store
            .save_flag("admin", "development", "too_many", &flag, true)
            .unwrap_err()
            .1
            .contains("64 regex")
    );
    assert_eq!(
        serde_json::to_value(store.policy("development")?).unwrap(),
        before
    );
    let count: i64 = store
        .db()?
        .query_row("SELECT COUNT(*) FROM audits", [], |row| row.get(0))?;
    assert_eq!(count, 64);
    assert!(!store.db()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM flags WHERE key = 'too_many')",
        [],
        |row| row.get::<_, bool>(0)
    )?);
    Ok(())
}

#[test]
fn role_hierarchy_is_environment_scoped_and_disabled_users_have_no_access() {
    for role in [Role::Viewer, Role::Editor, Role::Manager] {
        let mut user = User {
            id: 2,
            username: "teammate".into(),
            enabled: true,
            is_admin: false,
            permissions: BTreeMap::from([("development".into(), role)]),
        };
        assert!(user.allows("development", Role::Viewer));
        assert_eq!(
            user.allows("development", Role::Editor),
            role != Role::Viewer
        );
        assert_eq!(
            user.allows("development", Role::Manager),
            role == Role::Manager
        );
        assert!(!user.allows("production", Role::Viewer));
        assert!(user.require_admin().is_err());
        user.is_admin = true;
        assert!(user.allows("production", Role::Manager));
        user.enabled = false;
        assert!(!user.allows("development", Role::Viewer));
        assert!(!user.allows("production", Role::Manager));
        assert!(user.require_admin().is_err());
    }
}

#[test]
fn failed_import_rolls_back_types_flags_assignments_audits_and_policy() -> Result<(), ApiError> {
    let mut store = memory_store()?;
    let env = "development";
    let original = store.export_config(env)?;
    let revision = store.policy(env)?.revision;
    let config = serde_json::from_value(json!({
        "format_version": 1, "types": {"Layout": {"kind":"enum","values":["wide"]}},
        "flags": {"layout": {"mode":"enabled"}}, "applications": {"Store": ["layout"]}
    }))
    .unwrap();
    let preview = store.preview_config(env, &config)?.0;
    store.db()?.execute_batch("CREATE TRIGGER fail_last_audit BEFORE INSERT ON audits WHEN NEW.item_type='app' BEGIN SELECT RAISE(ABORT,'test'); END;")?;
    assert!(
        store
            .import_config("admin", env, &config, &preview.token, &[])
            .is_err()
    );
    assert_eq!(json!(store.export_config(env)?), json!(original));
    assert_eq!(store.policy(env)?.revision, revision);
    assert_eq!(store.flag_version(env, None)?, 0);
    store.db()?.execute_batch("DROP TRIGGER fail_last_audit")?;
    store.import_config("admin", env, &config, &preview.token, &[])?;
    assert_eq!(json!(store.export_config(env)?), json!(config));
    Ok(())
}

#[test]
fn configuration_preview_detects_a_restored_branch_with_the_same_watermark() -> Result<(), ApiError>
{
    let env = "development";
    let mut first = memory_store()?;
    let mut restored = memory_store()?;
    first.save_flag(
        "admin",
        env,
        "checkout",
        &Flag::Percentage { percentage: 50 },
        true,
    )?;
    restored.save_flag(
        "admin",
        env,
        "checkout",
        &Flag::Percentage { percentage: 90 },
        true,
    )?;
    assert_eq!(
        first.flag_version(env, None)?,
        restored.flag_version(env, None)?
    );
    let mut config = first.export_config(env)?;
    config
        .flags
        .insert("checkout".into(), json!({"mode":"enabled"}));
    let token = first.preview_config(env, &config)?.0.token;
    let error = restored
        .import_config(
            "admin",
            env,
            &config,
            &token,
            &["development/checkout".into()],
        )
        .err()
        .expect("stale preview");
    assert_eq!(error.0, axum::http::StatusCode::CONFLICT);
    assert_eq!(
        restored.export_config(env)?.flags["checkout"]["percentage"],
        90
    );
    Ok(())
}
