// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Elastic-2.0

use super::*;

#[tokio::test]
async fn isolated_rust_consumers_preserve_msrv_and_provider_features() -> Result {
    let temporary = tempfile::tempdir()?;
    for openfeature in [false, true] {
        let app = temporary
            .path()
            .join(if openfeature { "provider" } else { "native" });
        let sdk = root().join("sdk/rust");
        prepare_rust_consumer(&app, &sdk, openfeature)?;
        let mut cargo = Command::new("cargo");
        cargo.current_dir(&app).args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version",
            "1",
        ]);
        let result = checked(cargo, 30).await?;
        let metadata: Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(metadata["workspace_root"], json!(app.canonicalize()?));
        let driver = &metadata["packages"][0];
        assert_eq!(driver["rust_version"], env!("CARGO_PKG_RUST_VERSION"));
        let dependency = driver["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|dependency| dependency["name"] == "partly-rust")
            .unwrap();
        assert_eq!(dependency["path"], json!(sdk));
        assert_eq!(
            dependency["features"],
            if openfeature {
                json!(["openfeature"])
            } else {
                json!([])
            }
        );
    }
    Ok(())
}
