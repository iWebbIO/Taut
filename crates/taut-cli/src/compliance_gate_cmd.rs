use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const COMPLIANCE_GATE_USAGE: &str = "\
USAGE:
    taut compliance-gate <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --forbid-irreversible      Fail if any tool has SideEffectClass::ExternalIrreversible
    --max-shard-tokens <N>     Maximum allowed token budget per prompt shard (default: 512)
    --max-retries <N>          Maximum allowed escape_policy.max_retries per node (default: 3)
    --max-tools-per-node <N>   Maximum allowed tools per node (default: 8)
    --json                     Emit deterministic JSON compliance gate report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct ComplianceCheck {
    id: &'static str,
    passed: bool,
    detail: String,
}

#[derive(Debug, Clone)]
struct ComplianceReport {
    bundle_name: String,
    bundle_version: String,
    passed_checks: usize,
    total_checks: usize,
    passed: bool,
    checks: Vec<ComplianceCheck>,
}

/// Executes `taut compliance-gate <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_compliance_gate(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(COMPLIANCE_GATE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut forbid_irreversible = false;
    let mut max_shard_tokens: u32 = 512;
    let mut max_retries: u16 = 3;
    let mut max_tools_per_node: usize = 8;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--forbid-irreversible" => forbid_irreversible = true,
            "--max-shard-tokens" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-shard-tokens".to_string())?;
                max_shard_tokens = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --max-shard-tokens '{val}'"))?;
            }
            "--max-retries" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-retries".to_string())?;
                max_retries = val
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --max-retries '{val}'"))?;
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
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!(
                    "unknown option '{flag}' for 'taut compliance-gate'"
                ));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut compliance-gate'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path = bundle_path
        .ok_or_else(|| "taut compliance-gate requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = evaluate_compliance(
        &bundle,
        forbid_irreversible,
        max_shard_tokens,
        max_retries,
        max_tools_per_node,
    );
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn evaluate_compliance(
    bundle: &TautBundle,
    forbid_irreversible: bool,
    max_shard_tokens: u32,
    max_retries: u16,
    max_tools_per_node: usize,
) -> ComplianceReport {
    let sum = bundle.summary();
    let mut checks = Vec::with_capacity(5);

    // 1. Zero-idle invariant
    let zero_idle_ok = sum.idle_context_tokens == IDLE_CONTEXT_TOKENS;
    checks.push(ComplianceCheck {
        id: "ZERO_IDLE_INVARIANT",
        passed: zero_idle_ok,
        detail: format!(
            "idle_context_tokens={} (required: {})",
            sum.idle_context_tokens, IDLE_CONTEXT_TOKENS
        ),
    });

    // 2. Shard token ceiling
    let max_seen_shard = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);
    let shard_ok = u32::from(max_seen_shard) <= max_shard_tokens;
    checks.push(ComplianceCheck {
        id: "SHARD_TOKEN_CEILING",
        passed: shard_ok,
        detail: format!("max_shard_tokens={max_seen_shard} (cap: {max_shard_tokens})"),
    });

    // 3. Escape retry bound
    let max_seen_retries = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| n.escape_policy.max_retries)
        .max()
        .unwrap_or(0);
    let retry_ok = u16::from(max_seen_retries) <= max_retries;
    checks.push(ComplianceCheck {
        id: "ESCAPE_RETRY_BOUND",
        passed: retry_ok,
        detail: format!("max_node_retries={max_seen_retries} (cap: {max_retries})"),
    });

    // 4. Node tool cap
    let max_seen_tools = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| n.tool_ids.len())
        .max()
        .unwrap_or(0);
    let tools_ok = max_seen_tools <= max_tools_per_node;
    checks.push(ComplianceCheck {
        id: "NODE_TOOL_CAP",
        passed: tools_ok,
        detail: format!("max_tools_per_node={max_seen_tools} (cap: {max_tools_per_node})"),
    });

    // 5. Irreversible tool policy
    let irrev_count = bundle
        .tools()
        .tools()
        .iter()
        .filter(|t| t.side_effect_class == SideEffectClass::ExternalIrreversible)
        .count();
    let irrev_ok = !forbid_irreversible || irrev_count == 0;
    checks.push(ComplianceCheck {
        id: "IRREVERSIBLE_POLICY",
        passed: irrev_ok,
        detail: format!(
            "external_irreversible_tools={irrev_count} (forbid_irreversible={forbid_irreversible})"
        ),
    });

    let passed_checks = checks.iter().filter(|c| c.passed).count();
    let total_checks = checks.len();
    let passed = passed_checks == total_checks;

    ComplianceReport {
        bundle_name: sum.bundle_name,
        bundle_version: sum.bundle_version,
        passed_checks,
        total_checks,
        passed,
        checks,
    }
}

fn render_text(r: &ComplianceReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut compliance-gate: {} v{} | checks={}/{} | verdict={}",
        r.bundle_name, r.bundle_version, r.passed_checks, r.total_checks, verdict
    );
    for c in &r.checks {
        let tag = if c.passed { "PASS" } else { "FAIL" };
        let _ = writeln!(out, "  [{tag}] {}: {}", c.id, c.detail);
    }
    out.trim_end().to_string()
}

fn render_json(r: &ComplianceReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"passed_checks\":{},\"total_checks\":{},\"idle_context_tokens\":{},\"passed\":{},\"checks\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.passed_checks,
        r.total_checks,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, c) in r.checks.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"id\":{},\"passed\":{},\"detail\":{}}}",
            json_str(c.id),
            c.passed,
            json_str(&c.detail),
        );
    }
    out.push_str("]}");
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
    fn json_str_escapes_backslashes() {
        assert_eq!(json_str("a\\b"), "\"a\\\\b\"");
    }
}
