// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::Store;
use crate::ApiError;
use axum::{body::Bytes, http::HeaderValue};
use rand::Rng;
use rusqlite::Transaction;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, RwLock},
};

pub(super) const MAX_APP_POLICIES: usize = 32;
pub(super) const MAX_HOT_KEYS: usize = 256;
pub(crate) type KeyDigest = sha2::digest::Output<Sha256>;

pub(crate) fn key_digest(key: &str) -> KeyDigest {
    Sha256::digest(key.as_bytes())
}

#[derive(Clone)]
pub(crate) struct EncodedPolicy {
    pub body: Bytes,
    pub etag: HeaderValue,
}

#[derive(Default)]
struct Entries {
    apps: VecDeque<(String, i64, EncodedPolicy)>,
    keys: HashMap<KeyDigest, (String, String)>,
}

#[derive(Clone, Default)]
pub(crate) struct PolicyReads(Arc<RwLock<Entries>>);

impl PolicyReads {
    pub fn lookup(&self, digest: &KeyDigest, env: &str, app: &str) -> Option<EncodedPolicy> {
        // Never wait for a SQLite commit on an async runtime thread.
        let entries = self.0.try_read().ok()?;
        let (key_env, key_app) = entries.keys.get(digest)?;
        if key_env != env || key_app != app {
            return None;
        }
        entries
            .apps
            .iter()
            .rev()
            .find(|(id, _, _)| id == app)
            .map(|(_, _, p)| p.clone())
    }

    pub(super) fn commit(&self, tx: Transaction<'_>, changed: bool) -> Result<(), ApiError> {
        if !changed {
            return Ok(tx.commit()?);
        }
        let mut entries = self
            .0
            .write()
            .map_err(|_| ApiError::internal("Policy read lock failed"))?;
        tx.commit()?;
        entries.apps.clear();
        entries.keys.clear();
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn sizes(&self) -> (usize, usize) {
        let entries = self.0.read().unwrap();
        (entries.apps.len(), entries.keys.len())
    }
}

impl Store {
    pub fn app_policy(
        &self,
        digest: &KeyDigest,
        env: &str,
        app: &str,
    ) -> Result<EncodedPolicy, ApiError> {
        let (_, revision) = Self::authorize_key(self.db()?, digest, env, app)?;
        // Only the store mutex holder can fill or invalidate entries. Other callers read them.
        let reads = &self.policy_reads.0;
        let cached = reads
            .read()
            .map_err(|_| ApiError::internal("Policy read lock failed"))?
            .apps
            .iter()
            .rev()
            .find(|(id, version, _)| id == app && *version == revision)
            .map(|(_, _, cached)| cached.clone());
        let response = match cached {
            Some(policy) => policy,
            None => self.encode_app_policy(env, app, revision)?,
        };
        let mut entries = reads
            .write()
            .map_err(|_| ApiError::internal("Policy read lock failed"))?;
        if !entries.keys.contains_key(digest) && entries.keys.len() == MAX_HOT_KEYS {
            let evict = *entries.keys.keys().next().expect("nonempty key cache");
            entries.keys.remove(&evict);
        }
        entries
            .keys
            .insert(*digest, (env.to_owned(), app.to_owned()));
        entries.apps.retain(|(id, _, _)| id != app);
        if entries.apps.len() == MAX_APP_POLICIES {
            // FIFO misses every read when apps cycle just beyond capacity.
            let victim = rand::thread_rng().gen_range(0..entries.apps.len());
            entries.apps.swap_remove_back(victim);
        }
        entries
            .apps
            .push_back((app.to_owned(), revision, response.clone()));
        Ok(response)
    }

    fn encode_app_policy(
        &self,
        env: &str,
        app: &str,
        revision: i64,
    ) -> Result<EncodedPolicy, ApiError> {
        let mut policy = self.policy(env)?;
        let selected = self
            .db()?
            .prepare_cached("SELECT flag_key FROM application_flags WHERE application_id = ?1")?
            .query_map([app], |row| row.get::<_, String>(0))?
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        policy.flags.retain(|key, _| selected.contains(key));
        policy.schema_version = super::flags::policy_format(&policy.flags);
        policy.types = super::types::referenced_types(&policy.flags, &policy.types)?;
        policy.application_id = app.into();
        policy.revision = u64::try_from(revision)
            .map_err(|_| ApiError::internal("Invalid application revision"))?;

        let body = Bytes::from(
            serde_json::to_vec(&policy).map_err(|_| ApiError::internal("Cannot encode policy"))?,
        );
        let etag = HeaderValue::from_str(&format!("\"{:x}\"", Sha256::digest(&body)))
            .expect("Quoted SHA-256 is a valid header");
        Ok(EncodedPolicy { body, etag })
    }
}
