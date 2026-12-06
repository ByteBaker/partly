// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::{flags::parse_json, session::session};
use crate::{
    ApiError,
    api::ErrorBody,
    state::App,
    store::{
        Role,
        config::{ConfigPreview, EnvironmentConfig, MAX_CONFIG_BYTES},
    },
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error, MapAccess, Visitor},
};
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use utoipa::ToSchema;

fn unique_names<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Names<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Names<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object with unique names")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
            let mut result = BTreeMap::new();
            while let Some((key, value)) = input.next_entry()? {
                if result.insert(key, value).is_some() {
                    return Err(A::Error::custom("Duplicate configuration object member"));
                }
            }
            Ok(result)
        }
    }
    input.deserialize_map(Names(std::marker::PhantomData))
}

fn config_json<T: DeserializeOwned>(headers: &HeaderMap, body: &[u8]) -> Result<T, ApiError> {
    let parsed = parse_json(headers, body)?;
    // Policy compilation accepts a JSON value. Reject repeated members before they can
    // silently choose a different flag, rule operand, record field, or assignment.
    fn check(body: &[u8]) -> Result<(), serde_json::Error> {
        let mut pending = vec![serde_json::from_slice::<&RawValue>(body)?];
        while let Some(value) = pending.pop() {
            let raw = value.get();
            match raw.as_bytes()[0] {
                b'{' => {
                    let members: BTreeMap<String, &RawValue> =
                        unique_names(&mut serde_json::Deserializer::from_str(raw))?;
                    pending.extend(members.into_values());
                }
                b'[' => pending.extend(serde_json::from_str::<Vec<&RawValue>>(raw)?),
                _ => {}
            }
        }
        Ok(())
    }
    check(body).map_err(|error| {
        ApiError(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            error.to_string(),
        )
    })?;
    Ok(parsed)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConfigImport {
    config: EnvironmentConfig,
    token: String,
    confirmations: Vec<String>,
}

/// Export this environment's portable flag, type and application configuration.
#[utoipa::path(get, path = "/api/environments/{env}/config", tag = "Configuration",
    params(("env" = String, Path)), security(("session" = [])),
    responses((status = 200, description = "Portable configuration without credentials", body = EnvironmentConfig)))]
pub(crate) async fn export_config(
    State(app): State<App>,
    headers: HeaderMap,
    Path(env): Path<String>,
) -> Result<Json<EnvironmentConfig>, ApiError> {
    app.run(move |s| {
        s.authorize(&session(&headers))?
            .require(&env, Role::Viewer)?;
        s.export_config(&env).map(Json)
    })
    .await
}

/// Validate a portable configuration and review changes against this environment.
#[utoipa::path(post, path = "/api/environments/{env}/config/preview", tag = "Configuration",
    params(("env" = String, Path)), security(("session" = [])), request_body = EnvironmentConfig,
    responses((status = 200, description = "Current changes and confirmation token", body = ConfigPreview),
        (status = 400, description = "Invalid configuration", body = ErrorBody),
        (status = 409, description = "Immutable type conflict", body = ErrorBody),
        (status = 413, description = "Request exceeds 2 MiB", body = ErrorBody),
        (status = 415, description = "Expected JSON content type", body = ErrorBody),
        (status = 422, description = "Invalid JSON shape, duplicate member, or number", body = ErrorBody)))]
pub(crate) async fn preview_config(
    State(app): State<App>,
    headers: HeaderMap,
    Path(env): Path<String>,
    body: Bytes,
) -> Result<Json<ConfigPreview>, ApiError> {
    app.run(move |s| {
        s.authorize(&session(&headers))?.require(&env, Role::Manager)?;
        let config = config_json(&headers, &body)?;
        let preview = s.preview_config(&env, &config)?.0;
        // Leave room for this file, its review token and exact flag confirmations at apply.
        let envelope = serde_json::json!({"config":null,"token":preview.token,"confirmations":preview.confirmations(&env)});
        if body.len() + envelope.to_string().len() - "null".len() > MAX_CONFIG_BYTES {
            return Err(ApiError(axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "Configuration and confirmations exceed 2 MiB. Split the configuration into smaller imports.".into()));
        }
        Ok(Json(preview))
    }).await
}

/// Apply a reviewed configuration atomically to the target environment.
#[utoipa::path(post, path = "/api/environments/{env}/config/import", tag = "Configuration",
    params(("env" = String, Path)), security(("session" = [])), request_body = ConfigImport,
    responses((status = 200, description = "Applied changes", body = ConfigPreview),
        (status = 400, description = "Invalid configuration or flag confirmation", body = ErrorBody),
        (status = 409, description = "Conflict or stale preview", body = ErrorBody),
        (status = 413, description = "Request exceeds 2 MiB", body = ErrorBody),
        (status = 415, description = "Expected JSON content type", body = ErrorBody),
        (status = 422, description = "Invalid JSON shape, duplicate member, or number", body = ErrorBody)))]
pub(crate) async fn import_config(
    State(app): State<App>,
    headers: HeaderMap,
    Path(env): Path<String>,
    body: Bytes,
) -> Result<Json<ConfigPreview>, ApiError> {
    app.run(move |s| {
        let user = s.authorize(&session(&headers))?;
        user.require(&env, Role::Manager)?;
        let input: ConfigImport = config_json(&headers, &body)?;
        s.import_config(
            &user.username,
            &env,
            &input.config,
            &input.token,
            &input.confirmations,
        )
        .map(Json)
    })
    .await
}
