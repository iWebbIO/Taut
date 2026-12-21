#![forbid(unsafe_code)]
#![deny(warnings)]

//! Skill manifest parser, static validator, graph/vector merger, optimizer, and `.taut` emitter.

pub mod extractor;
pub mod formatter;
pub mod manifest;
pub mod merger;
pub mod optimizer;
pub mod pipeline;
pub mod validator;

pub use extractor::{
    extract_bundle, split_bundle_by_skills, ExtractArtifact, ExtractError, ExtractSpec,
    ExtractStats,
};
pub use formatter::{format_manifest, format_manifest_source, FormatOptions};
pub use manifest::{
    estimate_token_count, parse_manifest, ConditionSpec, EscapeActionSpec, EscapePolicySpec,
    NodeSpec, ParseError, ShardSpec, SkillManifest, SkillMeta, TargetSpec, ToolSpec,
    TransitionSpec, TriggerSpec,
};
pub use merger::{
    merge_manifests, qualify_id, MergeError, MergedGraph, MergedHook, MergedNode, MergedShard,
    MergedTool, MergedTransition, MergedTrigger, TriggerCollision,
};
pub use optimizer::{optimize_bundle, OptimizeArtifact, OptimizeConfig, OptimizeStats};
pub use pipeline::{
    compile_manifests, compile_sources, emit_bundle, CompileArtifact, CompileError, CompileOptions,
    SymbolTable,
};
pub use validator::{
    validate_manifest, validate_manifest_strict, DiagnosticCode, DiagnosticSeverity,
    ValidationDiagnostic, ValidationError, ValidationReport,
};

use taut_format::{
    DEFAULT_COLLISION_THRESHOLD, MAX_SHARD_TOKENS, MAX_TOOLS_PER_NODE, MIN_SHARD_TOKENS,
};

/// Default dimension for quantized local routing vectors.
pub const DEFAULT_VECTOR_DIM: u16 = 128;

/// Compile-time configuration enforcing `SPEC.md` guardrails.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompileConfig {
    pub vector_dim: u16,
    pub collision_threshold: f32,
    pub min_shard_tokens: u16,
    pub max_shard_tokens: u16,
    pub max_tools_per_node: usize,
}

impl Default for CompileConfig {
    fn default() -> Self {
        Self {
            vector_dim: DEFAULT_VECTOR_DIM,
            collision_threshold: DEFAULT_COLLISION_THRESHOLD,
            min_shard_tokens: MIN_SHARD_TOKENS,
            max_shard_tokens: MAX_SHARD_TOKENS,
            max_tools_per_node: MAX_TOOLS_PER_NODE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_compile_config_matches_spec() {
        let cfg = CompileConfig::default();
        assert_eq!(cfg.vector_dim, 128);
        assert!((cfg.collision_threshold - 0.92).abs() < f32::EPSILON);
        assert_eq!(cfg.min_shard_tokens, 30);
        assert_eq!(cfg.max_shard_tokens, 80);
        assert_eq!(cfg.max_tools_per_node, 3);
    }
}
