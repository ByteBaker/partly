// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::{MatchAction, Operator, Resolution};
use serde::Serialize;

/// A native Partly diagnostic for one local evaluation.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize)]
pub struct Explanation {
    pub result: Resolution,
    pub rollout: RolloutExplanation,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RolloutExplanation {
    Enabled,
    Disabled,
    Percentage {
        #[cfg_attr(feature = "openapi", schema(maximum = 9999))]
        bucket: u32,
        #[cfg_attr(feature = "openapi", schema(maximum = 10000))]
        threshold: u32,
    },
    Custom {
        action: MatchAction,
        groups: Vec<GroupExplanation>,
    },
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize)]
pub struct GroupExplanation {
    pub matched: bool,
    pub conditions: Vec<ConditionExplanation>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize)]
pub struct ConditionExplanation {
    pub k: String,
    pub op: Operator,
    /// Configured operand in JSON notation, preserving exact integers and quoted strings.
    pub expected: String,
    pub matched: bool,
}
