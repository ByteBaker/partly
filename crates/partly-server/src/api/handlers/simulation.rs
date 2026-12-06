// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::{flags::parse_json, session::session};
use crate::{ApiError, api::ErrorBody, state::App, store::Role};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
};
use partly::evaluator::{Context, Explanation, Flag, Policy};
use serde::Deserialize;
use std::collections::BTreeMap;
use utoipa::ToSchema;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SimulationInput {
    key: String,
    /// Omit to use the saved flag; supply a draft to test unsaved edits.
    #[serde(default)]
    flag: Option<Flag>,
    #[schema(value_type = BTreeMap<String, serde_json::Value>)]
    context: Context,
}

/// Explain a saved or draft flag with sample context, without saving or reporting usage.
#[utoipa::path(post, path = "/api/environments/{env}/simulate", tag = "Flags",
    params(("env" = String, Path)), security(("session" = [])), request_body = SimulationInput,
    responses((status = 200, description = "Result and rollout explanation", body = Explanation),
        (status = 400, description = "Invalid flag, named type or evaluation context", body = ErrorBody),
        (status = 415, description = "Expected JSON content type", body = ErrorBody),
        (status = 422, description = "Invalid JSON shape or number", body = ErrorBody)))]
pub(crate) async fn simulate(
    State(app): State<App>,
    headers: HeaderMap,
    Path(env): Path<String>,
    body: Bytes,
) -> Result<Json<Explanation>, ApiError> {
    let token = session(&headers);
    let (saved, types) = app
        .run(move |s| {
            s.authorize(&token)?.require(&env, Role::Viewer)?;
            Ok((s.policy(&env)?, s.result_types(&env)?))
        })
        .await?;
    tokio::task::spawn_blocking(move || {
        // Compile drafts and evaluate after releasing the database mutex.
        let input: SimulationInput = parse_json(&headers, &body).map_err(|error| {
            // JSON shape errors can contain supplied context values.
            ApiError(
                error.0,
                "Expected JSON with a flag key, optional draft flag, and flat context object"
                    .into(),
            )
        })?;
        let policy = if let Some(flag) = input.flag {
            let policy = Policy {
                schema_version: 2,
                project: "default".into(),
                environment: saved.environment,
                application_id: "simulator".into(),
                revision: 0,
                flags: BTreeMap::from([(input.key.clone(), flag)]),
                types,
            };
            policy.validate().map_err(ApiError::bad)?;
            policy
        } else {
            saved
        };
        policy
            .explain(&input.key, &input.context)
            .map(Json)
            .map_err(|error| ApiError::bad(error.to_string()))
    })
    .await
    .map_err(|_| ApiError::internal("Simulation task failed"))?
}
