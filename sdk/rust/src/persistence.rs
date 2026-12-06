// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::{
    Error,
    cache::{Cached, REVOKED},
    evaluator::Policy,
    models::{Accepted, Inner},
};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

impl Inner {
    pub(super) async fn cache_op(
        &self,
        op: &'static str,
        tag: String,
        body: Vec<u8>,
    ) -> Result<Option<Cached>, Error> {
        let Some(cache) = self.cache.clone() else {
            return Ok(None);
        };
        let result = tokio::task::spawn_blocking(move || cache.run(op, &tag, &body))
            .await
            .unwrap_or(Err("cache unavailable"));
        if let Err(REVOKED) = result {
            self.mark_revoked();
            return Err(Error::KeyRevoked);
        }
        if op != "close" {
            *self.last_cache_error.lock().unwrap() = result.as_ref().err().copied();
        }
        Ok(result.unwrap_or(None))
    }

    pub(super) async fn restore_cache(&self) -> Result<bool, Error> {
        let Some(cached) = self.cache_op("load", String::new(), Vec::new()).await? else {
            return Ok(false);
        };
        let policy =
            tokio::task::spawn_blocking(move || Policy::from_json(cached.body.as_bytes())).await;
        let Ok(Ok(policy)) = policy else {
            *self.last_cache_error.lock().unwrap() = Some("invalid cache");
            return Ok(false);
        };
        if policy.environment != self.config.environment
            || policy.application_id != self.config.application_id
        {
            *self.last_cache_error.lock().unwrap() = Some("invalid cache");
            return Ok(false);
        }
        let mut accepted = self.accepted.write().unwrap();
        self.check_open()?;
        *accepted = Some(Accepted {
            policy: Arc::new(policy),
            etag: cached.etag,
        });
        *self.last_confirmed_at.lock().unwrap() =
            UNIX_EPOCH.checked_add(Duration::from_secs(cached.confirmed_at));
        Ok(true)
    }

    pub(super) fn confirmed(&self) {
        *self.last_confirmed_at.lock().unwrap() = Some(SystemTime::now());
        *self.last_error.write().unwrap() = None;
    }
}
