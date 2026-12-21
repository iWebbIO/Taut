use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use crate::sign_cmd::{default_sig_path, load_hmac_key, BundleSignature};
use taut_format::{
    crc32, SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS, MAX_SHARD_TOKENS, MAX_TOOLS_PER_NODE,
};

const VERIFY_USAGE: &str = "\
USAGE:
    taut verify <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-bundle-bytes <N>         Fail if the .taut file exceeds N bytes
    --max-shard-tokens <N>         Fail if any shard exceeds N tokens (default: 80)
    --max-tools-per-node <N>       Fail if any node binds more than N tools (default: 3)
    --deny-side-effect <CLASS>     Disallow tools with side-effect class (repeatable:
                                   read_only, idempotent_write, state_mutating, external_irreversible)
    --require-reproducible         Fail if compiled_at_epoch_secs is non-zero
    --sig <FILE>                   Path to detached .taut.sig file (default: <BUNDLE.taut>.sig)
    --hmac-key-file <FILE>         Verify detached HMAC-SHA256 signature using key file
    --hmac-key-env <VAR>           Verify detached HMAC-SHA256 signature using env var
    --json                         Emit machine-readable JSON audit report for CI pipelines
    -h, --help                     Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyPolicy {
    pub max_bundle_bytes: Option<usize>,
    pub max_shard_tokens: u16,
    pub max_tools_per_node: usize,
    pub denied_side_effects: BTreeSet<u8>,
    pub require_reproducible: bool,
}

impl Default for VerifyPolicy {
    fn default() -> Self {
        Self {
            max_bundle_bytes: None,
            max_shard_tokens: MAX_SHARD_TOKENS,
            max_tools_per_node: MAX_TOOLS_PER_NODE,
            denied_side_effects: BTreeSet::new(),
            require_reproducible: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyViolation {
    pub rule: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub passed: bool,
    pub bundle_name: String,
    pub bundle_version: String,
    pub bundle_bytes: usize,
    pub file_crc32: u32,
    pub crc32_verified: bool,
    pub signature_verified: Option<bool>,
    pub idle_context_tokens: usize,
    pub shard_count: usize,
    pub max_shard_tokens_observed: u16,
    pub tool_count: usize,
    pub max_tools_per_node_observed: usize,
    pub node_count: usize,
    pub vector_count: usize,
    pub violations: Vec<PolicyViolation>,
}

pub fn cmd_verify(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(VERIFY_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut policy = VerifyPolicy::default();
    let mut sig_path: Option<PathBuf> = None;
    let mut hmac_key_file: Option<PathBuf> = None;
    let mut hmac_key_env: Option<String> = None;
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--max-bundle-bytes" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-bundle-bytes".to_string())?;
                let bytes: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --max-bundle-bytes '{val}' (expected usize)"))?;
                policy.max_bundle_bytes = Some(bytes);
            }
            "--max-shard-tokens" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-shard-tokens".to_string())?;
                policy.max_shard_tokens = val
                    .parse()
                    .map_err(|_| format!("invalid --max-shard-tokens '{val}' (expected u16)"))?;
            }
            "--max-tools-per-node" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-tools-per-node".to_string())?;
                policy.max_tools_per_node = val.parse().map_err(|_| {
                    format!("invalid --max-tools-per-node '{val}' (expected usize)")
                })?;
            }
            "--deny-side-effect" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --deny-side-effect".to_string())?;
                let class = parse_side_effect(val)?;
                policy.denied_side_effects.insert(class as u8);
            }
            "--require-reproducible" => {
                policy.require_reproducible = true;
            }
            "--sig" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --sig".to_string())?;
                sig_path = Some(PathBuf::from(val));
            }
            "--hmac-key-file" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --hmac-key-file".to_string())?;
                hmac_key_file = Some(PathBuf::from(val));
            }
            "--hmac-key-env" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --hmac-key-env".to_string())?;
                hmac_key_env = Some(val.clone());
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut verify'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut verify'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let path = bundle_path.ok_or_else(|| {
        "taut verify requires a <BUNDLE.taut> path. Run 'taut verify --help'.".to_string()
    })?;
    let raw = fs::read(&path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw).map_err(|err| {
        format!(
            "CRC32/integrity verification failed for '{}': {err}",
            path.display()
        )
    })?;

    let mut report = evaluate_policy(&bundle, &raw, &policy);
    if sig_path.is_some() || hmac_key_file.is_some() || hmac_key_env.is_some() {
        let key_bytes = load_hmac_key(hmac_key_file.as_deref(), hmac_key_env.as_deref())?;
        let spath = sig_path.unwrap_or_else(|| default_sig_path(&path));
        match fs::read_to_string(&spath)
            .map_err(|err| format!("failed to read signature '{}': {err}", spath.display()))
            .and_then(|txt| BundleSignature::parse_toml(&txt))
            .and_then(|sig| sig.verify(&bundle, &raw, &key_bytes))
        {
            Ok(()) => {
                report.signature_verified = Some(true);
            }
            Err(detail) => {
                report.signature_verified = Some(false);
                report.passed = false;
                report.violations.push(PolicyViolation {
                    rule: "hmac_signature",
                    detail,
                });
            }
        }
    }
    let rendered = if json_mode {
        render_json(&report)
    } else {
        render_human(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

pub fn evaluate_policy(
    bundle: &TautBundle,
    raw_bytes: &[u8],
    policy: &VerifyPolicy,
) -> VerifyReport {
    let mut violations = Vec::new();
    let meta = bundle.metadata();

    if let Some(limit) = policy.max_bundle_bytes {
        if raw_bytes.len() > limit {
            violations.push(PolicyViolation {
                rule: "max_bundle_bytes",
                detail: format!(
                    "bundle size {} bytes exceeds limit {} bytes",
                    raw_bytes.len(),
                    limit
                ),
            });
        }
    }

    if policy.require_reproducible && meta.compiled_at_epoch_secs != 0 {
        violations.push(PolicyViolation {
            rule: "require_reproducible",
            detail: format!(
                "compiled_at_epoch_secs is {} (expected 0 for reproducible builds)",
                meta.compiled_at_epoch_secs
            ),
        });
    }

    let mut max_shard_tokens_observed = 0u16;
    for shard in bundle.shards().shards() {
        max_shard_tokens_observed = max_shard_tokens_observed.max(shard.token_count);
        if shard.token_count > policy.max_shard_tokens {
            violations.push(PolicyViolation {
                rule: "max_shard_tokens",
                detail: format!(
                    "shard #{} has {} tokens (limit {})",
                    shard.shard_id, shard.token_count, policy.max_shard_tokens
                ),
            });
        }
    }

    for tool in bundle.tools().tools() {
        let tag = tool.side_effect_class as u8;
        if policy.denied_side_effects.contains(&tag) {
            violations.push(PolicyViolation {
                rule: "deny_side_effect",
                detail: format!(
                    "tool '{}' (#{}) uses disallowed side_effect '{}'",
                    tool.name,
                    tool.tool_id,
                    side_effect_label(tool.side_effect_class)
                ),
            });
        }
    }

    let mut max_tools_per_node_observed = 0usize;
    for node in bundle.graph().nodes() {
        max_tools_per_node_observed = max_tools_per_node_observed.max(node.tool_ids.len());
        if node.tool_ids.len() > policy.max_tools_per_node {
            violations.push(PolicyViolation {
                rule: "max_tools_per_node",
                detail: format!(
                    "node N{} binds {} tool(s) (limit {})",
                    node.node_id,
                    node.tool_ids.len(),
                    policy.max_tools_per_node
                ),
            });
        }
    }

    VerifyReport {
        passed: violations.is_empty(),
        bundle_name: meta.bundle_name.clone(),
        bundle_version: meta.bundle_version.clone(),
        bundle_bytes: raw_bytes.len(),
        file_crc32: crc32(raw_bytes),
        crc32_verified: true,
        signature_verified: None,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        shard_count: bundle.shards().shards().len(),
        max_shard_tokens_observed,
        tool_count: bundle.tools().tools().len(),
        max_tools_per_node_observed,
        node_count: bundle.graph().nodes().len(),
        vector_count: bundle.vectors().entries().len(),
        violations,
    }
}

fn parse_side_effect(raw: &str) -> Result<SideEffectClass, String> {
    match raw.to_ascii_lowercase().as_str() {
        "read_only" => Ok(SideEffectClass::ReadOnly),
        "idempotent_write" => Ok(SideEffectClass::IdempotentWrite),
        "state_mutating" => Ok(SideEffectClass::StateMutating),
        "external_irreversible" => Ok(SideEffectClass::ExternalIrreversible),
        other => Err(format!(
            "unknown side-effect class '{other}'. Expected: read_only, idempotent_write, state_mutating, external_irreversible"
        )),
    }
}

fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn render_human(r: &VerifyReport) -> String {
    let mut out = String::new();
    let status = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "TAUT VERIFY: {status} ({} v{}, {} bytes, CRC32 0x{:08x})",
        r.bundle_name, r.bundle_version, r.bundle_bytes, r.file_crc32
    );
    let _ = writeln!(
        out,
        "Integrity: crc32_verified={} | signature_verified={} | idle_context_tokens={} | shards={} (max {} tok) | tools={} (max {}/node) | nodes={} | vectors={}",
        r.crc32_verified,
        r.signature_verified.map(|v| v.to_string()).unwrap_or_else(|| "unchecked".to_string()),
        r.idle_context_tokens,
        r.shard_count,
        r.max_shard_tokens_observed,
        r.tool_count,
        r.max_tools_per_node_observed,
        r.node_count,
        r.vector_count
    );

    if r.violations.is_empty() {
        let _ = writeln!(out, "Policy: all integrity and budget gates passed");
    } else {
        let _ = writeln!(out, "Policy Violations ({}):", r.violations.len());
        for v in &r.violations {
            let _ = writeln!(out, "  [{}] {}", v.rule, v.detail);
        }
    }

    out.trim_end().to_string()
}

fn render_json(r: &VerifyReport) -> String {
    let violations = r
        .violations
        .iter()
        .map(|v| {
            format!(
                r#"{{"rule":"{}","detail":"{}"}}"#,
                v.rule,
                escape_json(&v.detail)
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"{{"passed":{},"bundle_name":"{}","bundle_version":"{}","bundle_bytes":{},"file_crc32":"0x{:08x}","crc32_verified":{},"signature_verified":{},"idle_context_tokens":{},"shard_count":{},"max_shard_tokens_observed":{},"tool_count":{},"max_tools_per_node_observed":{},"node_count":{},"vector_count":{},"violations":[{}]}}"#,
        r.passed,
        escape_json(&r.bundle_name),
        escape_json(&r.bundle_version),
        r.bundle_bytes,
        r.file_crc32,
        r.crc32_verified,
        r.signature_verified
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".to_string()),
        r.idle_context_tokens,
        r.shard_count,
        r.max_shard_tokens_observed,
        r.tool_count,
        r.max_tools_per_node_observed,
        r.node_count,
        r.vector_count,
        violations
    )
}

fn escape_json(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_format::{
        BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable, StateGraph,
        ToolRecord, ToolRegistry, Transition, TransitionCondition, TransitionTarget, VectorEntry,
        VectorIndex,
    };

    fn sample_bundle() -> (TautBundle, Vec<u8>) {
        let metadata = BundleMetadata::new(
            "policy-sample",
            "0.4.0",
            "0.1.0",
            0,
            vec!["billing".to_string()],
        )
        .expect("meta");
        let shards = ShardTable::new(vec![ShardRecord::standard(
            1,
            42,
            "Issue a bounded refund through the scoped billing tool and write only the receipt register.",
        )
        .expect("shard")])
        .expect("shards");
        let tools = ToolRegistry::new(vec![ToolRecord::new(
            1,
            "billing::refund",
            br#"{"type":"object"}"#.to_vec(),
            SideEffectClass::ExternalIrreversible,
        )
        .expect("tool")])
        .expect("tools");
        let mut vec_vals = vec![0_i8; 16];
        vec_vals[0] = 127;
        let vectors = VectorIndex::new(
            16,
            vec![VectorEntry::new(1, 1.0 / 127.0, 0.55, 10, vec_vals).expect("vec")],
        )
        .expect("vectors");
        let graph = StateGraph::new(vec![GraphNode {
            node_id: 1,
            shard_id: 1,
            tool_ids: vec![1],
            register_reads: vec![],
            register_writes: vec!["receipt_id".to_string()],
            transitions: vec![Transition {
                priority: 1,
                condition: TransitionCondition::ToolSuccess,
                target: TransitionTarget::Terminal,
            }],
            escape_policy: EscapePolicy::new(1, 0.65, EscapeAction::EscalateToLlm).expect("policy"),
        }])
        .expect("graph");

        let bundle = TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle");
        let bytes = bundle.encode().expect("encode");
        (bundle, bytes)
    }

    #[test]
    fn default_policy_passes_and_restrictive_policy_catches_violations() {
        let (bundle, bytes) = sample_bundle();

        let ok = evaluate_policy(&bundle, &bytes, &VerifyPolicy::default());
        assert!(ok.passed);
        assert!(ok.crc32_verified);
        assert_eq!(ok.idle_context_tokens, 0);

        let mut strict = VerifyPolicy {
            max_bundle_bytes: Some(10),
            max_shard_tokens: 35,
            max_tools_per_node: 0,
            require_reproducible: true,
            ..VerifyPolicy::default()
        };
        strict
            .denied_side_effects
            .insert(SideEffectClass::ExternalIrreversible as u8);

        let failed = evaluate_policy(&bundle, &bytes, &strict);
        assert!(!failed.passed);
        assert_eq!(failed.violations.len(), 4);
        assert!(failed
            .violations
            .iter()
            .any(|v| v.rule == "max_bundle_bytes"));
        assert!(failed
            .violations
            .iter()
            .any(|v| v.rule == "max_shard_tokens"));
        assert!(failed
            .violations
            .iter()
            .any(|v| v.rule == "deny_side_effect"));
        assert!(failed
            .violations
            .iter()
            .any(|v| v.rule == "max_tools_per_node"));
    }
}
