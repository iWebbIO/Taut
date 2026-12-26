use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS, MAX_TOOLS_PER_NODE};
use taut_router::local_routing_llm_tokens;

use crate::graph_check_cmd::analyze_graph;

const SARIF_USAGE: &str = "\
USAGE:
    taut sarif <BUNDLE.taut> [OPTIONS]

OPTIONS:
    -o, --out <FILE>            Write SARIF 2.1.0 JSON report to FILE (default: stdout)
    --max-schema-bytes <N>      Maximum allowed tool schema bytes (default: 512)
    --max-shard-tokens <N>      Maximum allowed shard tokens (default: 80)
    --max-tools-per-node <N>    Maximum allowed scoped tools per node (default: 3)
    --strict                    Promote warnings to errors and fail on any finding
    -h, --help                  Print help information";

const DEFAULT_MAX_SCHEMA_BYTES: usize = 512;
const DEFAULT_MAX_SHARD_TOKENS: u16 = 80;

#[derive(Debug, Clone, Copy)]
struct SarifRule {
    id: &'static str,
    name: &'static str,
    short_description: &'static str,
    default_level: &'static str,
}

const RULES: &[SarifRule] = &[
    SarifRule {
        id: "TAUT001",
        name: "UnreachableGraphNode",
        short_description:
            "State-graph node is not reachable from any bundle entry or trigger vector",
        default_level: "warning",
    },
    SarifRule {
        id: "TAUT002",
        name: "NonTerminatingGraphNode",
        short_description: "State-graph node cannot reach a terminal or bounded escape state",
        default_level: "error",
    },
    SarifRule {
        id: "TAUT003",
        name: "StateGraphCycle",
        short_description: "Directed cycle detected in bundle state graph",
        default_level: "warning",
    },
    SarifRule {
        id: "TAUT004",
        name: "UninitializedRegisterRead",
        short_description: "Node reads a state register that may not be initialized on all paths",
        default_level: "error",
    },
    SarifRule {
        id: "TAUT005",
        name: "ToolSchemaViolation",
        short_description: "Compiled tool schema is malformed or exceeds byte budget",
        default_level: "error",
    },
    SarifRule {
        id: "TAUT006",
        name: "IrreversibleToolRetries",
        short_description: "Node with an external_irreversible tool allows automatic retries",
        default_level: "warning",
    },
    SarifRule {
        id: "TAUT007",
        name: "NodeToolScopeExceeded",
        short_description: "Node declares more scoped tools than the configured per-node cap",
        default_level: "error",
    },
    SarifRule {
        id: "TAUT008",
        name: "ShardTokenBudgetExceeded",
        short_description: "Prompt shard exceeds configured token budget",
        default_level: "error",
    },
    SarifRule {
        id: "TAUT009",
        name: "OrphanTool",
        short_description: "Compiled tool is not referenced by any state-graph node",
        default_level: "warning",
    },
];

#[derive(Debug, Clone)]
struct SarifFinding {
    rule_id: &'static str,
    level: &'static str,
    message: String,
    logical_name: String,
    logical_kind: &'static str,
    fingerprint: String,
}

#[derive(Debug, Clone)]
struct SarifReport {
    bundle_uri: String,
    bundle_name: String,
    bundle_version: String,
    strict: bool,
    findings: Vec<SarifFinding>,
    error_count: usize,
    warning_count: usize,
}

/// Executes `taut sarif <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_sarif(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SARIF_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut max_schema_bytes: usize = DEFAULT_MAX_SCHEMA_BYTES;
    let mut max_shard_tokens: u16 = DEFAULT_MAX_SHARD_TOKENS;
    let mut max_tools_per_node: usize = MAX_TOOLS_PER_NODE;
    let mut strict = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            "--max-schema-bytes" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-schema-bytes".to_string())?;
                max_schema_bytes = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-schema-bytes '{val}'"))?;
            }
            "--max-shard-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-shard-tokens".to_string())?;
                max_shard_tokens = val
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --max-shard-tokens '{val}'"))?;
            }
            "--max-tools-per-node" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-tools-per-node".to_string())?;
                max_tools_per_node = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-tools-per-node '{val}'"))?;
            }
            "--strict" => strict = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut sarif'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut sarif'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut sarif requires a <BUNDLE.taut> file path".to_string())?;
    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let bundle_uri = bpath
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bundle.taut")
        .to_string();

    let report = build_sarif_report(
        &bundle,
        bundle_uri,
        max_schema_bytes,
        max_shard_tokens,
        max_tools_per_node,
        strict,
    );
    let sarif_json = render_sarif_json(&report);
    let failed = report.error_count > 0 || (strict && report.warning_count > 0);

    if let Some(out) = out_path {
        fs::write(&out, format!("{sarif_json}\n"))
            .map_err(|err| format!("failed to write '{}': {err}", out.display()))?;
        let summary = format!(
            "taut sarif: wrote {} (errors={}, warnings={}, total_results={})",
            out.display(),
            report.error_count,
            report.warning_count,
            report.findings.len()
        );
        if failed {
            Err(summary)
        } else {
            Ok(summary)
        }
    } else if failed {
        Err(sarif_json)
    } else {
        Ok(sarif_json)
    }
}

fn build_sarif_report(
    bundle: &TautBundle,
    bundle_uri: String,
    max_schema_bytes: usize,
    max_shard_tokens: u16,
    max_tools_per_node: usize,
    strict: bool,
) -> SarifReport {
    let mut findings: Vec<SarifFinding> = Vec::new();
    let warn_level = if strict { "error" } else { "warning" };

    // 1. State-graph reachability, termination, cycles, and register dataflow.
    let graph_report = analyze_graph(bundle, None, strict, strict);
    for nid in &graph_report.unreachable_nodes {
        findings.push(SarifFinding {
            rule_id: "TAUT001",
            level: warn_level,
            message: format!("State-graph node #{nid} is unreachable from all entry points"),
            logical_name: format!("node#{nid}"),
            logical_kind: "node",
            fingerprint: format!("TAUT001:node#{nid}"),
        });
    }
    for nid in &graph_report.non_terminating_nodes {
        findings.push(SarifFinding {
            rule_id: "TAUT002",
            level: "error",
            message: format!("State-graph node #{nid} has no path to a terminal or escape state"),
            logical_name: format!("node#{nid}"),
            logical_kind: "node",
            fingerprint: format!("TAUT002:node#{nid}"),
        });
    }
    for cycle in &graph_report.cycles {
        let cycle_str = cycle
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join("->");
        let first = cycle.first().copied().unwrap_or(0);
        findings.push(SarifFinding {
            rule_id: "TAUT003",
            level: warn_level,
            message: format!("Directed cycle detected in state graph: {cycle_str}"),
            logical_name: format!("node#{first}"),
            logical_kind: "node",
            fingerprint: format!("TAUT003:{cycle_str}"),
        });
    }
    for issue in &graph_report.uninitialized_register_reads {
        findings.push(SarifFinding {
            rule_id: "TAUT004",
            level: "error",
            message: format!(
                "Node #{} reads register '{}' without a guaranteed prior write",
                issue.node_id, issue.register
            ),
            logical_name: format!("node#{}", issue.node_id),
            logical_kind: "node",
            fingerprint: format!("TAUT004:node#{}:{}", issue.node_id, issue.register),
        });
    }

    // 2. Tool schema & capability checks.
    let tools_by_id: BTreeMap<u32, &taut_format::ToolRecord> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t))
        .collect();
    let mut referenced_tools: BTreeSet<u32> = BTreeSet::new();

    for node in bundle.graph().nodes() {
        if node.tool_ids.len() > max_tools_per_node {
            findings.push(SarifFinding {
                rule_id: "TAUT007",
                level: "error",
                message: format!(
                    "Node #{} declares {} scoped tools (max allowed: {})",
                    node.node_id,
                    node.tool_ids.len(),
                    max_tools_per_node
                ),
                logical_name: format!("node#{}", node.node_id),
                logical_kind: "node",
                fingerprint: format!("TAUT007:node#{}", node.node_id),
            });
        }
        for &tid in &node.tool_ids {
            referenced_tools.insert(tid);
            if let Some(tool) = tools_by_id.get(&tid) {
                if tool.side_effect_class == SideEffectClass::ExternalIrreversible
                    && node.escape_policy.max_retries > 0
                {
                    findings.push(SarifFinding {
                        rule_id: "TAUT006",
                        level: warn_level,
                        message: format!(
                            "Node #{} attaches external_irreversible tool '{}' with max_retries={}",
                            node.node_id, tool.name, node.escape_policy.max_retries
                        ),
                        logical_name: format!("node#{}", node.node_id),
                        logical_kind: "node",
                        fingerprint: format!("TAUT006:node#{}:{}", node.node_id, tool.name),
                    });
                }
            }
        }
    }

    for tool in bundle.tools().tools() {
        let valid_obj = std::str::from_utf8(&tool.compact_schema)
            .map(|s| {
                let trimmed = s.trim();
                trimmed.starts_with('{') && trimmed.ends_with('}')
            })
            .unwrap_or(false);
        if !valid_obj {
            findings.push(SarifFinding {
                rule_id: "TAUT005",
                level: "error",
                message: format!("Tool '{}' compact_schema is not a JSON object", tool.name),
                logical_name: tool.name.clone(),
                logical_kind: "tool",
                fingerprint: format!("TAUT005:malformed:{}", tool.name),
            });
        } else if tool.compact_schema.len() > max_schema_bytes {
            findings.push(SarifFinding {
                rule_id: "TAUT005",
                level: "error",
                message: format!(
                    "Tool '{}' compact_schema is {} bytes (max allowed: {})",
                    tool.name,
                    tool.compact_schema.len(),
                    max_schema_bytes
                ),
                logical_name: tool.name.clone(),
                logical_kind: "tool",
                fingerprint: format!("TAUT005:size:{}", tool.name),
            });
        }

        if !referenced_tools.contains(&tool.tool_id) {
            findings.push(SarifFinding {
                rule_id: "TAUT009",
                level: warn_level,
                message: format!(
                    "Tool '{}' (id #{}) is not referenced by any state-graph node",
                    tool.name, tool.tool_id
                ),
                logical_name: tool.name.clone(),
                logical_kind: "tool",
                fingerprint: format!("TAUT009:{}", tool.name),
            });
        }
    }

    // 3. Shard token budget checks.
    for shard in bundle.shards().shards() {
        if shard.token_count > max_shard_tokens {
            findings.push(SarifFinding {
                rule_id: "TAUT008",
                level: "error",
                message: format!(
                    "Shard #{} has {} tokens (max allowed: {})",
                    shard.shard_id, shard.token_count, max_shard_tokens
                ),
                logical_name: format!("shard#{}", shard.shard_id),
                logical_kind: "shard",
                fingerprint: format!("TAUT008:shard#{}", shard.shard_id),
            });
        }
    }

    findings.sort_by(|a, b| {
        a.rule_id
            .cmp(b.rule_id)
            .then_with(|| a.fingerprint.cmp(&b.fingerprint))
    });

    let error_count = findings.iter().filter(|f| f.level == "error").count();
    let warning_count = findings.iter().filter(|f| f.level == "warning").count();

    SarifReport {
        bundle_uri,
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        strict,
        findings,
        error_count,
        warning_count,
    }
}

fn render_sarif_json(report: &SarifReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"$schema\":\"https://json.schemastore.org/sarif-2.1.0.json\",\"version\":\"2.1.0\",\"runs\":[{{\"tool\":{{\"driver\":{{\"name\":\"taut\",\"version\":{},\"informationUri\":\"https://github.com/iWebbIO/Taut\",\"rules\":[",
        json_str(env!("CARGO_PKG_VERSION")),
    );
    for (idx, rule) in RULES.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"id\":{},\"name\":{},\"shortDescription\":{{\"text\":{}}},\"defaultConfiguration\":{{\"level\":{}}}}}",
            json_str(rule.id),
            json_str(rule.name),
            json_str(rule.short_description),
            json_str(rule.default_level),
        );
    }
    out.push_str("]}},\"results\":[");
    for (idx, f) in report.findings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"ruleId\":{},\"level\":{},\"message\":{{\"text\":{}}},\"locations\":[{{\"physicalLocation\":{{\"artifactLocation\":{{\"uri\":{}}}}},\"logicalLocations\":[{{\"name\":{},\"kind\":{}}}]}}],\"partialFingerprints\":{{\"tautFindingId/v1\":{}}}}}",
            json_str(f.rule_id),
            json_str(f.level),
            json_str(&f.message),
            json_str(&report.bundle_uri),
            json_str(&f.logical_name),
            json_str(f.logical_kind),
            json_str(&f.fingerprint),
        );
    }
    let _ = write!(
        out,
        "],\"properties\":{{\"bundle_name\":{},\"bundle_version\":{},\"idle_context_tokens\":{},\"local_routing_llm_tokens\":{},\"strict\":{},\"error_count\":{},\"warning_count\":{}}}}}]}}",
        json_str(&report.bundle_name),
        json_str(&report.bundle_version),
        IDLE_CONTEXT_TOKENS,
        local_routing_llm_tokens(),
        report.strict,
        report.error_count,
        report.warning_count,
    );
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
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
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_catalog_has_unique_ids() {
        let mut ids = BTreeSet::new();
        for r in RULES {
            assert!(ids.insert(r.id), "duplicate rule id {}", r.id);
        }
        assert_eq!(RULES.len(), 9);
    }

    #[test]
    fn sarif_json_contains_required_envelope_fields() {
        let report = SarifReport {
            bundle_uri: "demo.taut".to_string(),
            bundle_name: "demo".to_string(),
            bundle_version: "1.4.0".to_string(),
            strict: false,
            findings: Vec::new(),
            error_count: 0,
            warning_count: 0,
        };
        let rendered = render_sarif_json(&report);
        assert!(rendered.contains("\"version\":\"2.1.0\""));
        assert!(rendered.contains("sarif-2.1.0.json"));
        assert!(rendered.contains("\"idle_context_tokens\":0"));
        assert!(rendered.contains("\"local_routing_llm_tokens\":0"));
    }
}
