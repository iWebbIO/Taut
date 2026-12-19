use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use taut_format::SideEffectClass;
use taut_router::{cosine_similarity_f32, quantize_symmetric_i8, FeatureEncoder, QuantizedVector};

use crate::manifest::{
    ConditionSpec, EscapeActionSpec, EscapePolicySpec, SkillManifest, TargetSpec,
};
use crate::validator::{validate_manifest_strict, ValidationError};
use crate::CompileConfig;

/// Formats a canonical namespaced identifier `<skill_name>::<local_id>`.
pub fn qualify_id(skill_name: &str, local_id: &str) -> String {
    format!("{skill_name}::{local_id}")
}

/// A shard merged into the unified multi-skill graph under a canonical namespaced ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedShard {
    pub id: String,
    pub source_skill: String,
    pub prompt: String,
    pub minimal_guard: bool,
    pub token_count: u16,
}

/// A scoped tool merged into the unified multi-skill graph under a canonical namespaced name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedTool {
    pub name: String,
    pub source_skill: String,
    pub schema: String,
    pub side_effect: SideEffectClass,
}

/// A resolved transition inside a [`MergedNode`].
#[derive(Debug, Clone, PartialEq)]
pub struct MergedTransition {
    pub source_skill: String,
    pub priority: u16,
    pub condition: ConditionSpec,
    pub target: TargetSpec,
}

/// A state-machine node in the merged multi-skill graph.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedNode {
    pub id: String,
    pub source_skill: String,
    pub shard_id: String,
    pub tools: Vec<String>,
    pub register_reads: Vec<String>,
    pub register_writes: Vec<String>,
    pub escape_policy: EscapePolicySpec,
    pub transitions: Vec<MergedTransition>,
}

/// A compiled routing trigger with its quantized `int8` vector and canonical target/scope IDs.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedTrigger {
    pub source_skill: String,
    pub line: usize,
    pub phrase: String,
    pub target_node: String,
    pub scope_node: Option<String>,
    pub min_confidence: f32,
    pub priority: u16,
    pub vector: QuantizedVector,
}

/// Record of an explicit `merge_into` hook applied during multi-skill merging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedHook {
    pub source_node: String,
    pub target_node: String,
}

/// Diagnostic describing two triggers whose routing vectors exceed the collision threshold.
#[derive(Debug, Clone, PartialEq)]
pub struct TriggerCollision {
    pub scope_node: Option<String>,
    pub first_skill: String,
    pub first_line: usize,
    pub first_phrase: String,
    pub first_target: String,
    pub first_priority: u16,
    pub second_skill: String,
    pub second_line: usize,
    pub second_phrase: String,
    pub second_target: String,
    pub second_priority: u16,
    pub similarity: f32,
    pub threshold: f32,
}

impl fmt::Display for TriggerCollision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scope = self.scope_node.as_deref().unwrap_or("<root>");
        write!(
            f,
            "trigger collision in scope `{scope}` (cosine {:.4} > threshold {:.2}): \
             `{}` line {} \"{}\" -> `{}` (priority {}) collides with \
             `{}` line {} \"{}\" -> `{}` (priority {}); \
             resolve by differentiating phrases, assigning distinct priorities, \
             adding a `scope_node` sub-rule, or merging with `merge_into`",
            self.similarity,
            self.threshold,
            self.first_skill,
            self.first_line,
            self.first_phrase,
            self.first_target,
            self.first_priority,
            self.second_skill,
            self.second_line,
            self.second_phrase,
            self.second_target,
            self.second_priority,
        )
    }
}

/// Deterministic output of merging one or more validated [`SkillManifest`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct MergedGraph {
    pub skill_names: Vec<String>,
    pub entry_node: String,
    pub vector_dim: u16,
    pub shards: Vec<MergedShard>,
    pub tools: Vec<MergedTool>,
    pub nodes: Vec<MergedNode>,
    pub triggers: Vec<MergedTrigger>,
    pub merged_hooks: Vec<MergedHook>,
    pub priority_resolved_overlaps: Vec<TriggerCollision>,
}

/// Errors produced during multi-skill graph and vector merging.
#[derive(Debug, Clone, PartialEq)]
pub enum MergeError {
    EmptySkillSet,
    InvalidConfig(String),
    DuplicateSkillName {
        skill_name: String,
    },
    ValidationFailed {
        skill_name: String,
        error: ValidationError,
    },
    UnknownMergeHookTarget {
        source_node: String,
        target: String,
    },
    SelfMergeHook {
        source_node: String,
    },
    ChainedMergeHook {
        source_node: String,
        target: String,
    },
    MergedNodeExceedsToolLimit {
        target_node: String,
        count: usize,
        max: usize,
    },
    TriggerEncodingFailed {
        skill_name: String,
        line: usize,
        phrase: String,
        reason: String,
    },
    TriggerCollisions(Vec<TriggerCollision>),
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySkillSet => f.write_str("cannot merge an empty skill manifest list"),
            Self::InvalidConfig(msg) => write!(f, "invalid compile configuration: {msg}"),
            Self::DuplicateSkillName { skill_name } => {
                write!(f, "duplicate skill name `{skill_name}` in merge input")
            }
            Self::ValidationFailed { skill_name, error } => {
                write!(f, "skill `{skill_name}` failed static validation: {error}")
            }
            Self::UnknownMergeHookTarget {
                source_node,
                target,
            } => write!(
                f,
                "node `{source_node}` declares `merge_into = \"{target}\"`, which does not match any canonical `<skill>::<node>`"
            ),
            Self::SelfMergeHook { source_node } => {
                write!(f, "node `{source_node}` cannot `merge_into` itself")
            }
            Self::ChainedMergeHook {
                source_node,
                target,
            } => write!(
                f,
                "node `{source_node}` cannot `merge_into` `{target}` because `{target}` is itself a merge hook"
            ),
            Self::MergedNodeExceedsToolLimit {
                target_node,
                count,
                max,
            } => write!(
                f,
                "merged node `{target_node}` has {count} tools after applying `merge_into` hooks, exceeding SPEC limit of {max}"
            ),
            Self::TriggerEncodingFailed {
                skill_name,
                line,
                phrase,
                reason,
            } => write!(
                f,
                "failed to encode trigger in `{skill_name}` line {line} (\"{phrase}\"): {reason}"
            ),
            Self::TriggerCollisions(collisions) => {
                writeln!(
                    f,
                    "detected {} unresolved trigger collision(s):",
                    collisions.len()
                )?;
                for collision in collisions {
                    writeln!(f, "  - {collision}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for MergeError {}

/// Merges one or more [`SkillManifest`]s into a single namespaced [`MergedGraph`],
/// applying explicit `merge_into` hooks and enforcing cosine-similarity trigger collision detection.
pub fn merge_manifests(
    manifests: &[SkillManifest],
    config: &CompileConfig,
) -> Result<MergedGraph, MergeError> {
    if manifests.is_empty() {
        return Err(MergeError::EmptySkillSet);
    }
    if !config.collision_threshold.is_finite()
        || config.collision_threshold <= 0.0
        || config.collision_threshold > 1.0
    {
        return Err(MergeError::InvalidConfig(format!(
            "collision_threshold ({}) must be finite and within (0.0, 1.0]",
            config.collision_threshold
        )));
    }
    let encoder = FeatureEncoder::new(config.vector_dim)
        .map_err(|err| MergeError::InvalidConfig(err.to_string()))?;

    let mut seen_skills = BTreeSet::new();
    let mut skill_names = Vec::with_capacity(manifests.len());
    for manifest in manifests {
        if !seen_skills.insert(manifest.skill.name.as_str()) {
            return Err(MergeError::DuplicateSkillName {
                skill_name: manifest.skill.name.clone(),
            });
        }
        validate_manifest_strict(manifest, config).map_err(|error| {
            MergeError::ValidationFailed {
                skill_name: manifest.skill.name.clone(),
                error,
            }
        })?;
        skill_names.push(manifest.skill.name.clone());
    }

    let mut all_canonical_nodes = BTreeSet::new();
    let mut hook_targets: BTreeMap<String, String> = BTreeMap::new();
    for manifest in manifests {
        for node in &manifest.nodes {
            let canonical = qualify_id(&manifest.skill.name, &node.id);
            all_canonical_nodes.insert(canonical.clone());
            if let Some(target) = &node.merge_into {
                let resolved_target = if target.contains("::") {
                    target.clone()
                } else {
                    qualify_id(&manifest.skill.name, target)
                };
                hook_targets.insert(canonical, resolved_target);
            }
        }
    }

    for (source_node, target) in &hook_targets {
        if source_node == target {
            return Err(MergeError::SelfMergeHook {
                source_node: source_node.clone(),
            });
        }
        if !all_canonical_nodes.contains(target) {
            return Err(MergeError::UnknownMergeHookTarget {
                source_node: source_node.clone(),
                target: target.clone(),
            });
        }
        if hook_targets.contains_key(target) {
            return Err(MergeError::ChainedMergeHook {
                source_node: source_node.clone(),
                target: target.clone(),
            });
        }
    }

    let resolve_node = |skill: &str, local_id: &str| -> String {
        let canonical = qualify_id(skill, local_id);
        hook_targets.get(&canonical).cloned().unwrap_or(canonical)
    };

    let mut shards = Vec::new();
    let mut tools = Vec::new();
    for manifest in manifests {
        let skill = &manifest.skill.name;
        for shard in &manifest.shards {
            shards.push(MergedShard {
                id: qualify_id(skill, &shard.id),
                source_skill: skill.clone(),
                prompt: shard.prompt.clone(),
                minimal_guard: shard.minimal_guard,
                token_count: shard.token_count,
            });
        }
        for tool in &manifest.tools {
            tools.push(MergedTool {
                name: qualify_id(skill, &tool.name),
                source_skill: skill.clone(),
                schema: tool.schema.clone(),
                side_effect: tool.side_effect,
            });
        }
    }

    let mut node_map: BTreeMap<String, MergedNode> = BTreeMap::new();
    for manifest in manifests {
        let skill = &manifest.skill.name;
        for node in &manifest.nodes {
            let canonical = qualify_id(skill, &node.id);
            if hook_targets.contains_key(&canonical) {
                continue;
            }
            let escape_action = match &node.escape_policy.action {
                EscapeActionSpec::EscalateToLlm => EscapeActionSpec::EscalateToLlm,
                EscapeActionSpec::ReturnError => EscapeActionSpec::ReturnError,
                EscapeActionSpec::FallbackNode(target) => {
                    EscapeActionSpec::FallbackNode(resolve_node(skill, target))
                }
            };
            let transitions = node
                .transitions
                .iter()
                .map(|tr| MergedTransition {
                    source_skill: skill.clone(),
                    priority: tr.priority,
                    condition: tr.condition.clone(),
                    target: match &tr.target {
                        TargetSpec::Node(t) => TargetSpec::Node(resolve_node(skill, t)),
                        TargetSpec::Terminal => TargetSpec::Terminal,
                        TargetSpec::EscapeHatch => TargetSpec::EscapeHatch,
                    },
                })
                .collect();

            node_map.insert(
                canonical.clone(),
                MergedNode {
                    id: canonical,
                    source_skill: skill.clone(),
                    shard_id: qualify_id(skill, &node.shard),
                    tools: node.tools.iter().map(|t| qualify_id(skill, t)).collect(),
                    register_reads: node.register_reads.clone(),
                    register_writes: node.register_writes.clone(),
                    escape_policy: EscapePolicySpec {
                        max_retries: node.escape_policy.max_retries,
                        min_confidence: node.escape_policy.min_confidence,
                        action: escape_action,
                    },
                    transitions,
                },
            );
        }
    }

    let mut merged_hooks = Vec::with_capacity(hook_targets.len());
    for manifest in manifests {
        let skill = &manifest.skill.name;
        for node in &manifest.nodes {
            let canonical = qualify_id(skill, &node.id);
            let Some(target_id) = hook_targets.get(&canonical) else {
                continue;
            };
            let target_node = node_map
                .get_mut(target_id)
                .expect("validated merge_into target must exist in node_map");

            for tool in &node.tools {
                let qtool = qualify_id(skill, tool);
                if !target_node.tools.contains(&qtool) {
                    target_node.tools.push(qtool);
                }
            }
            if target_node.tools.len() > config.max_tools_per_node {
                return Err(MergeError::MergedNodeExceedsToolLimit {
                    target_node: target_id.clone(),
                    count: target_node.tools.len(),
                    max: config.max_tools_per_node,
                });
            }

            for reg in &node.register_reads {
                if !target_node.register_reads.contains(reg) {
                    target_node.register_reads.push(reg.clone());
                }
            }
            for reg in &node.register_writes {
                if !target_node.register_writes.contains(reg) {
                    target_node.register_writes.push(reg.clone());
                }
            }

            for tr in &node.transitions {
                target_node.transitions.push(MergedTransition {
                    source_skill: skill.clone(),
                    priority: tr.priority,
                    condition: tr.condition.clone(),
                    target: match &tr.target {
                        TargetSpec::Node(t) => TargetSpec::Node(resolve_node(skill, t)),
                        TargetSpec::Terminal => TargetSpec::Terminal,
                        TargetSpec::EscapeHatch => TargetSpec::EscapeHatch,
                    },
                });
            }

            merged_hooks.push(MergedHook {
                source_node: canonical,
                target_node: target_id.clone(),
            });
        }
    }

    for node in node_map.values_mut() {
        node.transitions.sort_by_key(|tr| tr.priority);
    }

    let mut triggers = Vec::new();
    let mut dense_vectors: Vec<Vec<f32>> = Vec::new();
    for manifest in manifests {
        let skill = &manifest.skill.name;
        for tr in &manifest.triggers {
            let dense = encoder.encode_f32(&tr.phrase);
            let quantized =
                quantize_symmetric_i8(&dense).map_err(|err| MergeError::TriggerEncodingFailed {
                    skill_name: skill.clone(),
                    line: tr.line,
                    phrase: tr.phrase.clone(),
                    reason: err.to_string(),
                })?;

            dense_vectors.push(dense);
            triggers.push(MergedTrigger {
                source_skill: skill.clone(),
                line: tr.line,
                phrase: tr.phrase.clone(),
                target_node: resolve_node(skill, &tr.target_node),
                scope_node: tr
                    .scope_node
                    .as_deref()
                    .map(|scope| resolve_node(skill, scope)),
                min_confidence: tr.min_confidence,
                priority: tr.priority,
                vector: quantized,
            });
        }
    }

    let mut unresolved_collisions = Vec::new();
    let mut priority_resolved_overlaps = Vec::new();

    for i in 0..triggers.len() {
        for j in (i + 1)..triggers.len() {
            let a = &triggers[i];
            let b = &triggers[j];

            if a.scope_node != b.scope_node || a.target_node == b.target_node {
                continue;
            }

            let similarity = cosine_similarity_f32(&dense_vectors[i], &dense_vectors[j])
                .map_err(|err| MergeError::InvalidConfig(err.to_string()))?;
            if similarity > config.collision_threshold {
                let record = TriggerCollision {
                    scope_node: a.scope_node.clone(),
                    first_skill: a.source_skill.clone(),
                    first_line: a.line,
                    first_phrase: a.phrase.clone(),
                    first_target: a.target_node.clone(),
                    first_priority: a.priority,
                    second_skill: b.source_skill.clone(),
                    second_line: b.line,
                    second_phrase: b.phrase.clone(),
                    second_target: b.target_node.clone(),
                    second_priority: b.priority,
                    similarity,
                    threshold: config.collision_threshold,
                };
                if a.priority == b.priority {
                    unresolved_collisions.push(record);
                } else {
                    priority_resolved_overlaps.push(record);
                }
            }
        }
    }

    if !unresolved_collisions.is_empty() {
        return Err(MergeError::TriggerCollisions(unresolved_collisions));
    }

    let entry_node = resolve_node(&manifests[0].skill.name, &manifests[0].skill.entry_node);
    let nodes: Vec<MergedNode> = node_map.into_values().collect();

    Ok(MergedGraph {
        skill_names,
        entry_node,
        vector_dim: config.vector_dim,
        shards,
        tools,
        nodes,
        triggers,
        merged_hooks,
        priority_resolved_overlaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::parse_manifest;

    fn billing_skill() -> SkillManifest {
        parse_manifest(
            r#"
[skill]
name = "billing"
version = "1.0.0"
entry_node = "start"

[[triggers]]
phrase = "refund my billing invoice payment"
target_node = "start"
min_confidence = 0.75
priority = 1

[[shards]]
id = "s1"
tokens = 40
prompt = "Look up the billing invoice using lookup_invoice and confirm refund eligibility."

[[tools]]
name = "lookup_invoice"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "start"
shard = "s1"
tools = ["lookup_invoice"]
register_writes = ["invoice_id"]

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
"#,
        )
        .expect("parse billing")
    }

    fn shipping_skill() -> SkillManifest {
        parse_manifest(
            r#"
[skill]
name = "shipping"
version = "1.0.0"
entry_node = "start"

[[triggers]]
phrase = "track package delivery courier shipment"
target_node = "start"
min_confidence = 0.75
priority = 1

[[shards]]
id = "s1"
tokens = 42
prompt = "Fetch live parcel tracking status using track_parcel and report the courier ETA."

[[tools]]
name = "track_parcel"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "start"
shard = "s1"
tools = ["track_parcel"]
register_writes = ["tracking_number"]

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "terminal"
"#,
        )
        .expect("parse shipping")
    }

    #[test]
    fn merges_distinct_skills_with_namespace_isolation() {
        let merged = merge_manifests(
            &[billing_skill(), shipping_skill()],
            &CompileConfig::default(),
        )
        .expect("distinct skills should merge cleanly");

        assert_eq!(merged.skill_names, vec!["billing", "shipping"]);
        assert_eq!(merged.entry_node, "billing::start");
        assert_eq!(merged.nodes.len(), 2);
        assert!(merged.nodes.iter().any(|n| n.id == "billing::start"));
        assert!(merged.nodes.iter().any(|n| n.id == "shipping::start"));
        assert!(merged.shards.iter().any(|s| s.id == "billing::s1"));
        assert!(merged.shards.iter().any(|s| s.id == "shipping::s1"));
        assert!(merged
            .tools
            .iter()
            .any(|t| t.name == "billing::lookup_invoice"));
        assert!(merged
            .tools
            .iter()
            .any(|t| t.name == "shipping::track_parcel"));
        assert_eq!(merged.triggers.len(), 2);
        assert!(merged.priority_resolved_overlaps.is_empty());
    }

    #[test]
    fn detects_trigger_collision_above_threshold_with_actionable_diagnostic() {
        let conflicting = parse_manifest(
            r#"
[skill]
name = "finance"
version = "1.0.0"
entry_node = "refund"

[[triggers]]
phrase = "refund my billing invoice payment"
target_node = "refund"
min_confidence = 0.75
priority = 1

[[shards]]
id = "s1"
tokens = 40
prompt = "Issue finance refund for invoice payment."

[[nodes]]
id = "refund"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
        )
        .expect("parse conflicting");

        let err = merge_manifests(&[billing_skill(), conflicting], &CompileConfig::default())
            .expect_err("identical trigger phrases for distinct nodes must collide");

        match err {
            MergeError::TriggerCollisions(collisions) => {
                assert_eq!(collisions.len(), 1);
                let c = &collisions[0];
                assert!(c.similarity > 0.92);
                assert_eq!(c.first_target, "billing::start");
                assert_eq!(c.second_target, "finance::refund");
                let msg = c.to_string();
                assert!(msg.contains("billing::start"));
                assert!(msg.contains("finance::refund"));
            }
            other => panic!("expected TriggerCollisions, got {other:?}"),
        }
    }

    #[test]
    fn allows_overlapping_triggers_with_priority_override_or_distinct_scope() {
        let prioritized = parse_manifest(
            r#"
[skill]
name = "finance"
version = "1.0.0"
entry_node = "refund"

[[triggers]]
phrase = "refund my billing invoice payment"
target_node = "refund"
min_confidence = 0.75
priority = 2

[[shards]]
id = "s1"
tokens = 40
prompt = "Issue finance refund with lower priority fallback."

[[nodes]]
id = "refund"
shard = "s1"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
        )
        .expect("parse prioritized");

        let merged = merge_manifests(&[billing_skill(), prioritized], &CompileConfig::default())
            .expect("distinct priority should resolve collision");
        assert_eq!(merged.priority_resolved_overlaps.len(), 1);
        assert_eq!(merged.priority_resolved_overlaps[0].first_priority, 1);
        assert_eq!(merged.priority_resolved_overlaps[0].second_priority, 2);
    }

    #[test]
    fn applies_explicit_merge_into_hook_and_enforces_tool_cap() {
        let hook_skill = parse_manifest(
            r#"
[skill]
name = "audit"
version = "1.0.0"
entry_node = "hook_start"

[[triggers]]
phrase = "audit billing compliance ledger"
target_node = "hook_start"

[[shards]]
id = "audit_shard"
tokens = 38
prompt = "Append an audit log entry after billing invoice lookup."

[[tools]]
name = "write_audit_log"
side_effect = "state_mutating"
schema = '{"type":"object"}'

[[nodes]]
id = "hook_start"
shard = "audit_shard"
tools = ["write_audit_log"]
register_writes = ["audit_id"]
merge_into = "billing::start"

[[nodes.transitions]]
priority = 2
condition = "tool_failure"
target = "escape_hatch"
"#,
        )
        .expect("parse hook skill");

        let merged = merge_manifests(&[billing_skill(), hook_skill], &CompileConfig::default())
            .expect("valid merge_into hook should succeed");

        assert_eq!(merged.nodes.len(), 1);
        assert_eq!(merged.merged_hooks.len(), 1);
        assert_eq!(merged.merged_hooks[0].source_node, "audit::hook_start");
        assert_eq!(merged.merged_hooks[0].target_node, "billing::start");

        let host = &merged.nodes[0];
        assert_eq!(host.id, "billing::start");
        assert_eq!(
            host.tools,
            vec!["billing::lookup_invoice", "audit::write_audit_log"]
        );
        assert_eq!(host.register_writes, vec!["invoice_id", "audit_id"]);
        assert_eq!(host.transitions.len(), 2);
        assert_eq!(host.transitions[0].priority, 1);
        assert_eq!(host.transitions[1].priority, 2);
        assert!(merged
            .triggers
            .iter()
            .all(|t| t.target_node == "billing::start"));
    }

    #[test]
    fn rejects_merge_into_hook_that_exceeds_three_tool_limit() {
        let heavy_hook = parse_manifest(
            r#"
[skill]
name = "heavy"
version = "1.0.0"
entry_node = "extra"

[[triggers]]
phrase = "heavy compliance workflow"
target_node = "extra"

[[shards]]
id = "s1"
tokens = 38
prompt = "Attach three extra tools to billing start."

[[tools]]
name = "t1"
schema = '{}'
[[tools]]
name = "t2"
schema = '{}'
[[tools]]
name = "t3"
schema = '{}'

[[nodes]]
id = "extra"
shard = "s1"
tools = ["t1", "t2", "t3"]
merge_into = "billing::start"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
        )
        .expect("parse heavy hook");

        let err = merge_manifests(&[billing_skill(), heavy_hook], &CompileConfig::default())
            .expect_err("1 + 3 = 4 tools must fail SPEC limit");
        assert_eq!(
            err,
            MergeError::MergedNodeExceedsToolLimit {
                target_node: "billing::start".to_owned(),
                count: 4,
                max: 3,
            }
        );
    }

    #[test]
    fn rejects_duplicate_skill_names_and_invalid_hooks() {
        let err = merge_manifests(
            &[billing_skill(), billing_skill()],
            &CompileConfig::default(),
        )
        .expect_err("duplicate skill names must fail");
        assert_eq!(
            err,
            MergeError::DuplicateSkillName {
                skill_name: "billing".to_owned()
            }
        );

        let bad_hook = parse_manifest(
            r#"
[skill]
name = "bad"
version = "1.0.0"
entry_node = "n1"

[[triggers]]
phrase = "something unrelated"
target_node = "n1"

[[shards]]
id = "s1"
tokens = 35
prompt = "Attempt to hook into a nonexistent node."

[[nodes]]
id = "n1"
shard = "s1"
merge_into = "ghost::missing"
[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#,
        )
        .expect("parse bad hook");

        let err = merge_manifests(&[billing_skill(), bad_hook], &CompileConfig::default())
            .expect_err("unknown merge_into target must fail");
        assert_eq!(
            err,
            MergeError::UnknownMergeHookTarget {
                source_node: "bad::n1".to_owned(),
                target: "ghost::missing".to_owned(),
            }
        );
    }
}
