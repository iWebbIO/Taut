use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{EscapeAction, TautBundle, IDLE_CONTEXT_TOKENS};

const ESCAPE_AUDIT_USAGE: &str = "\
USAGE:
    taut escape-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-retries <N>          Maximum allowed max_retries per node (default: 3)
    --min-confidence <F>       Minimum allowed min_confidence floor per node (default: 0.0)
    --json                     Emit deterministic JSON escape-policy audit report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct EscapeViolation {
    node_id: u32,
    code: &'static str,
    message: String,
}

#[derive(Debug, Clone)]
struct EscapeAuditReport {
    bundle_name: String,
    bundle_version: String,
    node_count: usize,
    escalate_count: usize,
    abort_count: usize,
    fallback_count: usize,
    max_observed_retries: u8,
    min_observed_confidence: f32,
    max_retries_cap: u8,
    min_confidence_floor: f32,
    passed: bool,
    violations: Vec<EscapeViolation>,
}

/// Executes `taut escape-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_escape_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(ESCAPE_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_retries_cap: u8 = 3;
    let mut min_confidence_floor: f32 = 0.0;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-retries" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-retries".to_string())?;
                max_retries_cap = val
                    .parse::<u8>()
                    .map_err(|_| format!("invalid --max-retries '{val}'"))?;
            }
            "--min-confidence" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-confidence".to_string())?;
                min_confidence_floor = val
                    .parse::<f32>()
                    .map_err(|_| format!("invalid --min-confidence '{val}'"))?;
                if !(0.0..=1.0).contains(&min_confidence_floor) {
                    return Err("--min-confidence must be in [0.0, 1.0]".to_string());
                }
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut escape-audit'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut escape-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut escape-audit requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = audit_escape_policies(&bundle, max_retries_cap, min_confidence_floor);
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

fn audit_escape_policies(
    bundle: &TautBundle,
    max_retries_cap: u8,
    min_confidence_floor: f32,
) -> EscapeAuditReport {
    let nodes = bundle.graph().nodes();
    let node_ids: BTreeSet<u32> = nodes.iter().map(|n| n.node_id).collect();

    let mut escalate_count = 0usize;
    let mut abort_count = 0usize;
    let mut fallback_count = 0usize;
    let mut max_observed_retries = 0u8;
    let mut min_observed_confidence = 1.0f32;
    let mut violations = Vec::new();

    for node in nodes {
        let ep = node.escape_policy;
        if ep.max_retries > max_observed_retries {
            max_observed_retries = ep.max_retries;
        }
        if ep.min_confidence < min_observed_confidence {
            min_observed_confidence = ep.min_confidence;
        }

        if ep.max_retries > max_retries_cap {
            violations.push(EscapeViolation {
                node_id: node.node_id,
                code: "RETRY_BUDGET_EXCEEDED",
                message: format!(
                    "node_{} max_retries={} exceeds --max-retries {}",
                    node.node_id, ep.max_retries, max_retries_cap
                ),
            });
        }

        if ep.min_confidence + 1e-6 < min_confidence_floor {
            violations.push(EscapeViolation {
                node_id: node.node_id,
                code: "CONFIDENCE_FLOOR_LOW",
                message: format!(
                    "node_{} min_confidence={:.3} is below --min-confidence {:.3}",
                    node.node_id, ep.min_confidence, min_confidence_floor
                ),
            });
        }

        match ep.action {
            EscapeAction::EscalateToLlm => escalate_count += 1,
            EscapeAction::Abort => abort_count += 1,
            EscapeAction::FallbackNode(target) => {
                fallback_count += 1;
                if target == node.node_id {
                    violations.push(EscapeViolation {
                        node_id: node.node_id,
                        code: "SELF_LOOP_FALLBACK",
                        message: format!("node_{} fallback target points to itself", node.node_id),
                    });
                } else if !node_ids.contains(&target) {
                    violations.push(EscapeViolation {
                        node_id: node.node_id,
                        code: "MISSING_FALLBACK_TARGET",
                        message: format!(
                            "node_{} fallback target node_{target} does not exist",
                            node.node_id
                        ),
                    });
                }
            }
        }
    }

    if nodes.is_empty() {
        min_observed_confidence = 0.0;
    }

    let passed = violations.is_empty();
    EscapeAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_count: nodes.len(),
        escalate_count,
        abort_count,
        fallback_count,
        max_observed_retries,
        min_observed_confidence,
        max_retries_cap,
        min_confidence_floor,
        passed,
        violations,
    }
}

fn render_text(r: &EscapeAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut escape-audit: {} v{} | nodes={} (escalate={}, abort={}, fallback={}) | max_retries={}/{} | min_conf={:.2}/{:.2} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.node_count,
        r.escalate_count,
        r.abort_count,
        r.fallback_count,
        r.max_observed_retries,
        r.max_retries_cap,
        r.min_observed_confidence,
        r.min_confidence_floor,
        verdict
    );
    if r.violations.is_empty() {
        out.push_str("  all node escape policies satisfy configured bounds");
    } else {
        for v in &r.violations {
            let _ = writeln!(out, "  [error] {}: {}", v.code, v.message);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &EscapeAuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_count\":{},\"escalate_count\":{},\"abort_count\":{},\"fallback_count\":{},\"max_observed_retries\":{},\"min_observed_confidence\":{:.4},\"idle_context_tokens\":{},\"passed\":{},\"violations\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_count,
        r.escalate_count,
        r.abort_count,
        r.fallback_count,
        r.max_observed_retries,
        r.min_observed_confidence,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, v) in r.violations.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"code\":{},\"message\":{}}}",
            v.node_id,
            json_str(v.code),
            json_str(&v.message),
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
