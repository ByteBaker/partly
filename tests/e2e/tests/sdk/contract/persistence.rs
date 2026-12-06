// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;

pub(super) async fn restart(language: &str) -> Result {
    let (mut server, admin) = fixture().await?;
    let key = admin.key("development").await?;
    admin
        .flag("development", "offline", json!({"mode":"disabled"}))
        .await?;
    let backup = server.directory.path().join("backup.db");
    let output = crate::support::cli::command(
        &[
            "backup",
            "--db",
            server.db.to_str().unwrap(),
            "--output",
            backup.to_str().unwrap(),
        ],
        None,
    )
    .await?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    admin
        .flag("development", "offline", json!({"mode":"enabled"}))
        .await?;

    let cache = server.directory.path().join("cache");
    let config = json!({"url":server.url,"key":key["secret"],"environment":"development",
        "application_id":key["application_id"],"interval":3600,"timeout":1,"cache_dir":cache});
    let mut online = Driver::new(language, false).await?;
    assert_eq!(
        online.call("build", config.clone()).await?,
        json!({"ok":true})
    );
    online.simple("init", json!({"ok":true})).await?;
    online.kill().await?;
    server.signal("KILL").await?;

    let mut cold = Driver::new(language, false).await?;
    let corrupt = server.directory.path().join("corrupt");
    fs::create_dir(&corrupt)?;
    fs::set_permissions(&corrupt, fs::metadata(&cache)?.permissions())?;
    for file in fs::read_dir(&cache)? {
        let file = file?;
        let copy = corrupt.join(file.file_name());
        fs::copy(file.path(), &copy)?;
        fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(copy)?;
    }
    for (field, other) in [
        ("environment", json!("production")),
        ("application_id", json!("app_other")),
        ("key", json!("different-key")),
        ("url", json!(server.url.replace("127.0.0.1", "localhost"))),
        ("cache_dir", json!(server.directory.path().join("empty"))),
        ("cache_dir", json!(corrupt)),
    ] {
        let mut wrong = config.clone();
        wrong[field] = other;
        assert_eq!(cold.call("build", wrong).await?, json!({"ok":true}));
        cold.simple("init", json!({"error":"refresh"})).await?;
        assert_eq!(
            cold.evaluate("offline", json!({})).await?,
            json!({"error":"policy_not_ready"})
        );
        cold.simple("close", json!({"ok":true})).await?;
    }
    // A different spelling of the same numeric port remains the same origin.
    let mut equivalent = config.clone();
    equivalent["url"] = format!("http://127.0.0.1:0{}", server.port).into();
    assert_eq!(cold.call("build", equivalent).await?, json!({"ok":true}));
    cold.simple("init", json!({"ok":true})).await?;
    assert_eq!(
        cold.evaluate("offline", json!({})).await?,
        json!({"decision":"enabled"})
    );
    cold.finish().await?;

    let mut provider = Driver::new(language, true).await?;
    assert_eq!(
        provider.call("build", config.clone()).await?,
        json!({"ok":true})
    );
    provider.simple("init", json!({"ok":true})).await?;
    assert_eq!(
        provider.evaluate("offline", json!({})).await?,
        json!({"value":true,"error":"","variant":"enabled","reason":"CACHED"})
    );

    // Serve the older backup at the same origin. Its changed ETag is authoritative.
    server.db = backup;
    server.start().await?;
    provider.simple("refresh", json!({"updated":true})).await?;
    assert_eq!(
        provider
            .call(
                "evaluate",
                json!({"flag":"offline","context":{},"fallback":true})
            )
            .await?,
        json!({"value":false,"error":"","variant":"disabled","reason":"CACHED"})
    );
    provider.simple("refresh", json!({"updated":false})).await?;
    server
        .login("admin", PASSWORD)
        .await?
        .delete(&format!("/api/keys/{}", text(&key["id"])), 204)
        .await?;
    assert!(provider.call("refresh", json!({})).await?["error"].is_string());
    assert_eq!(
        provider.evaluate("offline", json!({})).await?["error"],
        "PROVIDER_FATAL"
    );
    provider.finish().await?;
    server.stop().await?;

    let mut revoked = Driver::new(language, false).await?;
    assert_eq!(revoked.call("build", config).await?, json!({"ok":true}));
    revoked
        .simple("init", json!({"error":"key_revoked"}))
        .await?;
    assert_eq!(
        revoked.evaluate("offline", json!({})).await?,
        json!({"error":"key_revoked"})
    );
    revoked.finish().await
}
