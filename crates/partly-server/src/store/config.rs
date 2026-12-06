// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::{
    MAX_FLAG_WRITE_BYTES, Store,
    flags::{check_policy_size, policy_format},
    keys::key_name,
    types::referenced_types,
};
use crate::ApiError;
use partly::evaluator::{Flag, Policy, TypeDefinition, validate_types};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use utoipa::ToSchema;

pub(crate) const MAX_CONFIG_BYTES: usize = 2 * 1024 * 1024;

fn check_item_size(input: Value) -> Result<(), ApiError> {
    if input.to_string().len() > MAX_FLAG_WRITE_BYTES {
        return Err(ApiError::bad(
            "Each imported item must fit the 16 KiB dashboard write limit",
        ));
    }
    Ok(())
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnvironmentConfig {
    #[schema(minimum = 1, maximum = 1)]
    pub format_version: u32,
    pub types: BTreeMap<String, TypeDefinition>,
    // Parse all flags together through the evaluator's aggregate regex budget.
    #[schema(value_type = BTreeMap<String, Flag>)]
    pub flags: BTreeMap<String, Value>,
    pub applications: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConfigKind {
    Type,
    Flag,
    App,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConfigAction {
    Create,
    Update,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct ConfigChange {
    kind: ConfigKind,
    name: String,
    action: ConfigAction,
    before: Value,
    after: Value,
    applications: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct ConfigPreview {
    pub token: String,
    pub changes: Vec<ConfigChange>,
}

impl ConfigPreview {
    pub fn confirmations(&self, env: &str) -> BTreeSet<String> {
        self.changes
            .iter()
            .filter(|c| c.kind == ConfigKind::Flag && matches!(c.action, ConfigAction::Update))
            .map(|c| format!("{env}/{}", c.name))
            .collect()
    }
}

fn change(kind: ConfigKind, name: &str, before: Value, after: Value) -> ConfigChange {
    ConfigChange {
        kind,
        name: name.to_owned(),
        action: if before.is_null() {
            ConfigAction::Create
        } else {
            ConfigAction::Update
        },
        before,
        after,
        applications: Vec::new(),
    }
}

impl Store {
    pub fn export_config(&self, env: &str) -> Result<EnvironmentConfig, ApiError> {
        let policy = self.policy(env)?;
        let mut applications = BTreeMap::<String, Vec<String>>::new();
        let mut query = self.db()?.prepare(
            "SELECT a.name, f.flag_key FROM applications a LEFT JOIN application_flags f
             ON a.id = f.application_id WHERE a.environment = ?1 ORDER BY a.name, f.flag_key",
        )?;
        let mut rows = query.query([env])?;
        while let Some(row) = rows.next()? {
            let flags = applications.entry(row.get(0)?).or_default();
            if let Some(flag) = row.get(1)? {
                flags.push(flag);
            }
        }
        Ok(EnvironmentConfig {
            format_version: 1,
            types: self.result_types(env)?,
            flags: policy
                .flags
                .iter()
                .map(|(name, flag)| (name.clone(), json!(flag)))
                .collect(),
            applications,
        })
    }

    pub fn preview_config(
        &self,
        env: &str,
        config: &EnvironmentConfig,
    ) -> Result<(ConfigPreview, Policy), ApiError> {
        self.plan_config(env, config, None)
    }

    fn plan_config(
        &self,
        env: &str,
        config: &EnvironmentConfig,
        expected: Option<&str>,
    ) -> Result<(ConfigPreview, Policy), ApiError> {
        let mut current = self.export_config(env)?;
        let mut query = self
            .db()?
            .prepare("SELECT name, id FROM applications WHERE environment = ?1 ORDER BY name")?;
        let identities = query
            .query_map([env], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut query = self
            .db()?
            .prepare("SELECT name FROM result_types WHERE environment = ?1 AND deleted = 1")?;
        let reserved = query
            .query_map([env], |row| row.get::<_, String>(0))?
            .collect::<Result<BTreeSet<_>, _>>()?;
        // A restored database can retain the same watermark with different flags, apps or identities.
        let bytes = serde_json::to_vec(&(
            env,
            self.flag_version(env, None)?,
            &current,
            identities,
            &reserved,
            config,
        ))
        .map_err(|_| ApiError::internal("Cannot encode configuration preview"))?;
        let token = format!("{:x}", Sha256::digest(bytes));
        if expected.is_some_and(|expected| expected != token) {
            return Err(ApiError::conflict(
                "Configuration changed. Preview the import again.",
            ));
        }
        if config.format_version != 1 {
            return Err(ApiError::bad("Unsupported configuration format_version"));
        }
        let mut changes = Vec::new();
        for (name, definition) in &config.types {
            if let Some(previous) = current.types.get(name) {
                if previous != definition {
                    return Err(ApiError::conflict(format!("Type '{name}' is immutable")));
                }
            } else {
                if reserved.contains(name) {
                    return Err(ApiError::conflict(format!(
                        "Deleted type name '{name}' is reserved"
                    )));
                }
                check_item_size(json!({"name":name,"definition":definition}))?;
                current.types.insert(name.clone(), definition.clone());
                changes.push(change(
                    ConfigKind::Type,
                    name,
                    Value::Null,
                    json!(definition),
                ));
            }
        }
        validate_types(&current.types).map_err(ApiError::bad)?;
        for (name, flag) in &config.flags {
            if current.flags.get(name) == Some(flag) {
                continue;
            }
            let mut saved = flag
                .as_object()
                .cloned()
                .ok_or_else(|| ApiError::bad("Flag must be an object"))?;
            saved.insert("key".into(), json!(name));
            check_item_size(Value::Object(saved))?;
            let previous = current
                .flags
                .insert(name.clone(), flag.clone())
                .unwrap_or(Value::Null);
            if !previous.is_null() && previous.get("result_type") != flag.get("result_type") {
                return Err(ApiError::bad(
                    "A flag's result type cannot change; create a new flag",
                ));
            }
            changes.push(change(ConfigKind::Flag, name, previous, flag.clone()));
        }
        let mut policy: Policy = serde_json::from_value(json!({
            "schema_version": 2, "project": "default", "environment": env,
            "application_id": "environment", "revision": 0,
            "types": current.types, "flags": current.flags
        }))
        .map_err(|error| ApiError::bad(error.to_string()))?;
        policy.validate().map_err(ApiError::bad)?;
        policy.types = referenced_types(&policy.flags, &current.types)?;
        policy.schema_version = policy_format(&policy.flags);
        check_policy_size(&policy)?;
        for (name, selection) in &config.applications {
            if key_name(name)? != name {
                return Err(ApiError::bad(
                    "Application names cannot have surrounding whitespace",
                ));
            }
            let mut flags = selection.clone();
            flags.sort();
            if flags.windows(2).any(|pair| pair[0] == pair[1])
                || flags.iter().any(|flag| !policy.flags.contains_key(flag))
            {
                return Err(ApiError::bad(
                    "Select each flag once and use only flags present in the target environment",
                ));
            }
            if current.applications.get(name) != Some(&flags) {
                check_item_size(json!({"name":name,"flags":flags}))?;
                changes.push(change(
                    ConfigKind::App,
                    name,
                    json!(current.applications.get(name)),
                    json!(flags),
                ));
            }
        }
        // Include both currently affected applications and newly selected applications in the preview.
        let mut affected: BTreeMap<String, BTreeSet<&str>> = changes
            .iter()
            .filter(|c| c.kind == ConfigKind::Flag)
            .map(|c| (c.name.clone(), BTreeSet::new()))
            .collect();
        for (app, flags) in current.applications.iter().chain(&config.applications) {
            for flag in flags {
                if let Some(names) = affected.get_mut(flag.as_str()) {
                    names.insert(app);
                }
            }
        }
        for change in &mut changes {
            if change.kind == ConfigKind::Flag {
                change.applications = affected
                    .remove(&change.name)
                    .unwrap_or_default()
                    .into_iter()
                    .map(String::from)
                    .collect();
            }
        }
        Ok((ConfigPreview { token, changes }, policy))
    }

    pub fn import_config(
        &mut self,
        actor: &str,
        env: &str,
        config: &EnvironmentConfig,
        token: &str,
        confirmations: &[String],
    ) -> Result<ConfigPreview, ApiError> {
        // Read the preview and commit its writes against the same SQLite snapshot.
        let tx = self.db()?.unchecked_transaction()?;
        let (preview, policy) = self.plan_config(env, config, Some(token))?;
        let required = preview.confirmations(env);
        if confirmations.len() != required.len()
            || confirmations.iter().collect::<BTreeSet<_>>() != required.iter().collect()
        {
            return Err(ApiError::bad(
                "Confirm each changed flag's exact environment/flag name",
            ));
        }
        for change in &preview.changes {
            let name = &change.name;
            match change.kind {
                ConfigKind::Type => Self::insert_type(&tx, actor, env, name, &config.types[name])?,
                ConfigKind::Flag => {
                    Self::write_flag(
                        &tx,
                        actor,
                        env,
                        name,
                        &policy.flags[name],
                        matches!(change.action, ConfigAction::Create),
                    )?;
                }
                ConfigKind::App => {
                    let id: Option<String> = tx
                        .query_row(
                            "SELECT id FROM applications WHERE environment = ?1 AND name = ?2",
                            [env, name],
                            |row| row.get(0),
                        )
                        .optional()?;
                    Self::write_application(
                        &tx,
                        actor,
                        env,
                        id.as_deref(),
                        name,
                        &config.applications[name],
                    )?;
                }
            }
        }
        self.policy_reads.commit(tx, !preview.changes.is_empty())?;
        Ok(preview)
    }
}
