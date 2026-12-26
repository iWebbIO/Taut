use std::collections::BTreeMap;
use std::fmt::Write as _;

use taut_format::{GraphNode, SideEffectClass, TautBundle, MAX_TOOLS_PER_NODE};

use crate::{RegisterStore, RegisterValue, RuntimeError, ScopedTool, ToolExecutionResult};

/// Deterministic token estimator used for JIT context accounting and pruning metrics.
///
/// Mirrors the compiler's whitespace/punctuation tokenization heuristic so runtime
/// accounting stays zero-dependency and reproducible offline.
pub fn estimate_tokens(text: &str) -> usize {
    let mut count = 0usize;
    let mut in_word = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            in_word = false;
        } else if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else {
            in_word = false;
            count += 1;
        }
    }
    count
}

/// Token budget breakdown for a single JIT-assembled node context.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextAccounting {
    pub shard_tokens: usize,
    pub tool_schema_tokens: usize,
    pub register_tokens: usize,
    pub user_input_tokens: usize,
}

impl ContextAccounting {
    /// Total tokens injected for this bounded co-processor step.
    pub const fn total_prompt_tokens(&self) -> usize {
        self.shard_tokens + self.tool_schema_tokens + self.register_tokens + self.user_input_tokens
    }
}

/// Per-node context built just-in-time before invoking [`crate::CoProcessor::step`].
#[derive(Debug, Clone, PartialEq)]
pub struct AssembledContext {
    pub node_id: u32,
    pub shard_id: u32,
    pub shard_prompt: String,
    pub shard_token_count: u16,
    /// Canonical minimal prompt containing only the active shard, 0–3 scoped tools, and declared register reads.
    pub assembled_prompt: String,
    pub scoped_tools: Vec<ScopedTool>,
    pub registers: BTreeMap<String, RegisterValue>,
    pub accounting: ContextAccounting,
}

impl AssembledContext {
    /// Returns `true` if `needle` appears anywhere in the assembled prompt or projected registers.
    pub fn contains_substring(&self, needle: &str) -> bool {
        if self.assembled_prompt.contains(needle) {
            return true;
        }
        self.registers
            .values()
            .any(|value| value.to_string().contains(needle))
    }
}

/// Just-In-Time micro-prompt assembler enforcing strict node-scoped context boundaries.
#[derive(Debug, Default, Clone, Copy)]
pub struct JitContextAssembler;

impl JitContextAssembler {
    /// Builds the minimal per-node context from a validated [`TautBundle`] and [`RegisterStore`].
    ///
    /// Guarantees:
    /// - Only `node.shard_id` (30–80 tokens, or 1–80 for minimal guard) is loaded.
    /// - Only `node.tool_ids` (at most 3 tools) are exposed.
    /// - Only `node.register_reads` are projected from state memory.
    pub fn assemble(
        bundle: &TautBundle,
        node: &GraphNode,
        user_input: &str,
        registers: &RegisterStore,
    ) -> Result<AssembledContext, RuntimeError> {
        if node.tool_ids.len() > MAX_TOOLS_PER_NODE {
            return Err(RuntimeError::Format(
                taut_format::FormatError::TooManyToolsForNode {
                    node_id: node.node_id,
                    count: node.tool_ids.len(),
                    max: MAX_TOOLS_PER_NODE,
                },
            ));
        }

        let shard = bundle
            .shards()
            .get(node.shard_id)
            .ok_or(RuntimeError::MissingShard {
                node_id: node.node_id,
                shard_id: node.shard_id,
            })?;
        shard.validate()?;

        let mut scoped_tools = Vec::with_capacity(node.tool_ids.len());
        let mut tool_schema_tokens = 0usize;
        for &tool_id in &node.tool_ids {
            let record = bundle
                .tools()
                .get(tool_id)
                .ok_or(RuntimeError::MissingTool {
                    node_id: node.node_id,
                    tool_id,
                })?;
            let schema_text = String::from_utf8_lossy(&record.compact_schema);
            tool_schema_tokens += estimate_tokens(&record.name) + estimate_tokens(&schema_text);
            scoped_tools.push(ScopedTool::from(record));
        }

        let projected = registers.project(&node.register_reads);
        let mut register_tokens = 0usize;
        for (key, value) in &projected {
            register_tokens += estimate_tokens(key) + estimate_tokens(&value.to_string());
        }

        let mut assembled_prompt = String::new();
        let _ = writeln!(assembled_prompt, "[SHARD #{}]", shard.shard_id);
        assembled_prompt.push_str(&shard.prompt);

        if !scoped_tools.is_empty() {
            assembled_prompt.push_str("\n\n[SCOPED_TOOLS]");
            for tool in &scoped_tools {
                let schema_text = String::from_utf8_lossy(&tool.compact_schema);
                let _ = write!(
                    assembled_prompt,
                    "\n- {} (id={}, class={}): {}",
                    tool.name,
                    tool.tool_id,
                    side_effect_label(tool.side_effect_class),
                    schema_text
                );
            }
        }

        if !projected.is_empty() {
            assembled_prompt.push_str("\n\n[REGISTERS]");
            for (key, value) in &projected {
                let _ = write!(assembled_prompt, "\n- {key} = {value}");
            }
        }

        let accounting = ContextAccounting {
            shard_tokens: usize::from(shard.token_count),
            tool_schema_tokens,
            register_tokens,
            user_input_tokens: estimate_tokens(user_input),
        };

        Ok(AssembledContext {
            node_id: node.node_id,
            shard_id: shard.shard_id,
            shard_prompt: shard.prompt.clone(),
            shard_token_count: shard.token_count,
            assembled_prompt,
            scoped_tools,
            registers: projected,
            accounting,
        })
    }
}

const fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

/// Telemetry record for a single pruned intermediate tool output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruningRecord {
    pub step_index: usize,
    pub node_id: u32,
    pub tool_id: u32,
    pub pruned_bytes: usize,
    pub pruned_tokens: usize,
    pub retained_registers: Vec<String>,
    pub retained_tokens: usize,
}

impl PruningRecord {
    /// Net tokens saved by pruning the raw tool output and retaining only declared registers.
    pub const fn net_tokens_saved(&self) -> usize {
        self.pruned_tokens.saturating_sub(self.retained_tokens)
    }
}

/// Cumulative pruning statistics recorded over a deterministic execution turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruningStats {
    pub pruned_events: usize,
    pub total_pruned_bytes: usize,
    pub total_pruned_tokens: usize,
    pub total_retained_register_tokens: usize,
    pub records: Vec<PruningRecord>,
}

impl PruningStats {
    /// Total net tokens saved across all pruned tool outputs in the turn.
    pub const fn net_tokens_saved(&self) -> usize {
        self.total_pruned_tokens
            .saturating_sub(self.total_retained_register_tokens)
    }
}

/// Dynamic context pruner that extracts declared registers and immediately drops raw tool outputs.
#[derive(Debug, Default)]
pub struct ContextPruner {
    stats: PruningStats,
}

impl ContextPruner {
    /// Creates a new empty context pruner.
    pub fn new() -> Self {
        Self::default()
    }

    /// Extracts declared `register_writes` from `tool_result`, commits them to `registers`,
    /// and immediately drops `tool_result.raw_output` by value so it cannot leak across transitions.
    pub fn prune_tool_output(
        &mut self,
        step_index: usize,
        node_id: u32,
        tool_result: ToolExecutionResult,
        declared_writes: &[String],
        registers: &mut RegisterStore,
    ) -> Result<PruningRecord, RuntimeError> {
        let ToolExecutionResult {
            tool_id,
            raw_output,
            extracted_registers,
            ..
        } = tool_result;

        let pruned_bytes = raw_output.len();
        let pruned_tokens = estimate_tokens(&raw_output);
        let retained_tokens: usize = extracted_registers
            .iter()
            .map(|(k, v)| estimate_tokens(k) + estimate_tokens(&v.to_string()))
            .sum();

        let retained_registers =
            registers.apply_declared_writes(node_id, declared_writes, extracted_registers)?;

        // Explicitly drop raw tool output immediately after register extraction.
        drop(raw_output);

        let record = PruningRecord {
            step_index,
            node_id,
            tool_id,
            pruned_bytes,
            pruned_tokens,
            retained_registers,
            retained_tokens,
        };

        self.stats.pruned_events += 1;
        self.stats.total_pruned_bytes += record.pruned_bytes;
        self.stats.total_pruned_tokens += record.pruned_tokens;
        self.stats.total_retained_register_tokens += record.retained_tokens;
        self.stats.records.push(record.clone());

        Ok(record)
    }

    /// Returns cumulative pruning statistics recorded so far.
    pub fn stats(&self) -> &PruningStats {
        &self.stats
    }

    /// Consumes the pruner and returns its accumulated [`PruningStats`].
    pub fn into_stats(self) -> PruningStats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_format::{
        BundleMetadata, EscapeAction, EscapePolicy, ShardRecord, ShardTable, StateGraph,
        ToolRecord, ToolRegistry, Transition, TransitionCondition, TransitionTarget, VectorEntry,
        VectorIndex,
    };

    fn sample_bundle() -> TautBundle {
        let metadata = BundleMetadata::new(
            "demo",
            "0.1.0",
            "0.1.0",
            1_700_000_000_000,
            vec!["s1".into()],
        )
        .expect("metadata");
        let shards = ShardTable::new(vec![
            ShardRecord::standard(
                1,
                32,
                "Active shard instruction for node one to inspect deployment health concisely using only the scoped status tool.",
            )
            .expect("shard 1"),
            ShardRecord::standard(
                2,
                32,
                "INACTIVE_SHARD_SENTINEL_NEVER_LOAD_IN_NODE_ONE_CONTEXT_PROMPT_PAYLOAD_FOR_SECOND_NODE",
            )
            .expect("shard 2"),
        ])
        .expect("shards");
        let tools = ToolRegistry::new(vec![
            ToolRecord::new(
                10,
                "deploy::status",
                br#"{"service":"string"}"#.to_vec(),
                SideEffectClass::ReadOnly,
            )
            .expect("tool 10"),
            ToolRecord::new(
                20,
                "billing::charge_card",
                br#"{"INACTIVE_TOOL_SENTINEL":true}"#.to_vec(),
                SideEffectClass::ExternalIrreversible,
            )
            .expect("tool 20"),
        ])
        .expect("tools");
        let vectors = VectorIndex::new(
            4,
            vec![VectorEntry::new(1, 1.0, 0.5, 1, vec![127, 0, 0, 0]).expect("vec")],
        )
        .expect("vectors");
        let graph = StateGraph::new(vec![
            GraphNode {
                node_id: 1,
                shard_id: 1,
                tool_ids: vec![10],
                register_reads: vec!["env".to_string()],
                register_writes: vec!["status".to_string()],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Node(2),
                }],
                escape_policy: EscapePolicy::new(1, 0.5, EscapeAction::Abort).expect("policy"),
            },
            GraphNode {
                node_id: 2,
                shard_id: 2,
                tool_ids: vec![20],
                register_reads: vec!["status".to_string()],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(0, 0.5, EscapeAction::Abort).expect("policy"),
            },
        ])
        .expect("graph");
        TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
    }

    #[test]
    fn assembler_injects_only_active_shard_scoped_tools_and_declared_reads() {
        let bundle = sample_bundle();
        let node = bundle.graph().get(1).expect("node 1");
        let mut registers = RegisterStore::new();
        registers.set("env", "production");
        registers.set("undeclared_secret", "UNDECLARED_REGISTER_SENTINEL");

        let ctx = JitContextAssembler::assemble(&bundle, node, "check deploy", &registers)
            .expect("assemble");

        assert_eq!(ctx.node_id, 1);
        assert_eq!(ctx.scoped_tools.len(), 1);
        assert_eq!(ctx.scoped_tools[0].tool_id, 10);
        assert!(ctx.assembled_prompt.contains("deploy::status"));
        assert!(ctx.assembled_prompt.contains("env = production"));
        assert!(!ctx.contains_substring("INACTIVE_SHARD_SENTINEL"));
        assert!(!ctx.contains_substring("INACTIVE_TOOL_SENTINEL"));
        assert!(!ctx.contains_substring("billing::charge_card"));
        assert!(!ctx.contains_substring("UNDECLARED_REGISTER_SENTINEL"));
        assert_eq!(ctx.accounting.shard_tokens, 32);
        assert!(ctx.accounting.total_prompt_tokens() > 32);
    }

    #[test]
    fn pruner_drops_raw_tool_output_and_records_token_savings() {
        let mut pruner = ContextPruner::new();
        let mut registers = RegisterStore::new();
        let raw_dump = "INFO 2026-12-19 verbose pod log line ".repeat(40);
        let result =
            ToolExecutionResult::success(10, raw_dump).with_extracted_register("status", "healthy");

        let record = pruner
            .prune_tool_output(0, 1, result, &["status".to_string()], &mut registers)
            .expect("prune");

        assert!(record.pruned_bytes > 1_000);
        assert!(record.pruned_tokens > 100);
        assert_eq!(record.retained_registers, vec!["status".to_string()]);
        assert!(record.net_tokens_saved() > 100);
        assert_eq!(
            registers.get("status").and_then(RegisterValue::as_str),
            Some("healthy")
        );
        assert_eq!(pruner.stats().pruned_events, 1);
        assert_eq!(pruner.stats().net_tokens_saved(), record.net_tokens_saved());
    }
}
