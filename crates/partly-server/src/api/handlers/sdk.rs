// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::{ApiError, api, state::App, store};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};

fn bearer_key(headers: &HeaderMap) -> Result<&str, ApiError> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(ApiError::unauthorized)
}

/// Report distinct known flag checks; ignore names no longer assigned; receipt time is stored without changing policy or audits.
#[utoipa::path(
    post,
    path = "/api/usage",
    tag = "SDK",
    request_body = store::UsageInput,
    security(("api_key" = [])),
    responses(
        (status = 204, description = "No content"),
        (status = 401, description = "Invalid key/scope, or confirmed revocation with code key_revoked and X-Partly-Error header", body = api::ErrorBody, headers(("X-Partly-Error" = String, description = "key_revoked only for confirmed revocation"))),
        (status = 413, description = "Request exceeds 16 KiB", body = api::ErrorBody)
    )
)]
pub(crate) async fn report_usage(
    State(app): State<App>,
    headers: HeaderMap,
    input: Result<Json<store::UsageInput>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let key = bearer_key(&headers)?.to_owned();
    let Json(input) = input.map_err(|error| {
        ApiError(
            if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            },
            "Supply a JSON object containing only a flags array".into(),
        )
    })?;
    app.run(move |s| {
        let env = headers
            .get("x-partly-environment")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let application = headers
            .get("x-partly-application")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        s.record_usage(&key, env, application, input)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
/// Download the application policy; authenticate before checking If-None-Match.
///
/// A 200 contains the complete selected policy and a quoted SHA-256 content ETag.
/// Identical saves and changes outside the application selection keep its ETag unchanged.
/// The revision increases only when that application's selected policy changes.
/// A confirmed key_revoked response clears SDK policy even if the ETag matched;
/// ordinary errors preserve the last accepted snapshot.
#[utoipa::path(
    get,
    path = "/api/policy",
    tag = "SDK",
    params(("If-None-Match" = Option<String>, Header, description = "Previously accepted quoted ETag; weak tags, lists and wildcard are supported")),
    security(("api_key" = [])),
    responses(
        (status = 200, description = "Success", body = partly::evaluator::Policy, headers(("ETag" = String, description = "Quoted SHA-256 content hash"))),
        (status = 304, description = "Unchanged policy; no body", headers(("ETag" = String))),
        (status = 401, description = "Invalid key/scope, or confirmed revocation with code key_revoked and X-Partly-Error header", body = api::ErrorBody, headers(("X-Partly-Error" = String, description = "key_revoked only for confirmed revocation")))
    )
)]
pub(crate) async fn policy(State(app): State<App>, request: Request) -> Result<Response, ApiError> {
    let headers = request.into_parts().0.headers;
    let digest = store::key_digest(bearer_key(&headers)?);
    let env = headers
        .get("x-partly-environment")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let application = headers
        .get("x-partly-application")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let policy = match app.policy_reads.lookup(&digest, env, application) {
        Some(cached) => cached,
        None => {
            let (env, application) = (env.to_owned(), application.to_owned());
            app.run(move |s| s.app_policy(&digest, &env, &application))
                .await?
        }
    };
    let matches = headers.get(header::IF_NONE_MATCH).is_some_and(|value| {
        value == policy.etag
            || value.to_str().ok().is_some_and(|list| {
                list.split(',')
                    .map(str::trim)
                    .any(|tag| tag == "*" || tag.trim_start_matches("W/") == policy.etag)
            })
    });
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, "application/json")], policy.body).into_response()
    };
    response.headers_mut().insert(header::ETAG, policy.etag);
    Ok(response)
}
