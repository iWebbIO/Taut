use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionCondition, TransitionTarget, IDLE_CONTEXT_TOKENS};

const EDGE_AUDIT_USAGE: &str = "\
USAGE:
    taut edge-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --strict                   Fail on warnings (duplicate priorities, self-transition loops)
    --json                     Emit deterministic JSON transition edge audit report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct EdgeFinding {
    severity: &'static str,
    node_id: u32,
    code: &'static str,
    message: String,
}

#[derive(Debug, Clone)]
struct EdgeAuditReport {
    bundle_name: String,
    bundle_version: String,
    node_count: usize,
    edge_count: usize,
    error_count: usize,
    warning_count: usize,
    strict: bool,
    passed: bool,
    findings: Vec<EdgeFinding>,
}

/// Executes `taut edge-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_edge_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(EDGE_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut strict = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--strict" => strict = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut edge-audit'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut edge-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut edge-audit requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = audit_edges(&bundle, strict);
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

fn audit_edges(bundle: &TautBundle, strict: bool) -> EdgeAuditReport {
    let nodes = bundle.graph().nodes();
    let mut edge_count = 0usize;
    let mut findings = Vec::new();

    for node in nodes {
        edge_count += node.transitions.len();

        // Check duplicate priorities
        let mut prio_counts: BTreeMap<u16, usize> = BTreeMap::new();
        for tr in &node.transitions {
            *prio_counts.entry(tr.priority).or_insert(0) += 1;
        }
        for (prio, count) in prio_counts {
            if count > 1 {
                findings.push(EdgeFinding {
                    severity: if strict { "error" } else { "warning" },
                    node_id: node.node_id,
                    code: "DUPLICATE_PRIORITY",
                    message: format!(
                        "node_{} has {count} transitions sharing priority {prio}",
                        node.node_id
                    ),
                });
            }
        }

        // Check shadowed edges after Always & self-transition loops in priority order
        let mut ordered: Vec<(usize, &taut_format::Transition)> =
            node.transitions.iter().enumerate().collect();
        ordered.sort_by_key(|(idx, tr)| (tr.priority, *idx));

        let mut seen_always_prio: Option<u16> = None;
        for (_, tr) in ordered {
            if let Some(always_prio) = seen_always_prio {
                findings.push(EdgeFinding {
                    severity: "error",
                    node_id: node.node_id,
                    code: "SHADOWED_EDGE",
                    message: format!(
                        "node_{} transition at priority {} is shadowed by unconditional Always edge at priority {}",
                        node.node_id, tr.priority, always_prio
                    ),
                });
            }
            if matches!(tr.condition, TransitionCondition::Always) && seen_always_prio.is_none() {
                seen_always_prio = Some(tr.priority);
            }
            if let TransitionTarget::Node(target) = tr.target {
                if target == node.node_id {
                    findings.push(EdgeFinding {
                        severity: if strict { "error" } else { "warning" },
                        node_id: node.node_id,
                        code: "SELF_TRANSITION_LOOP",
                        message: format!(
                            "node_{} has self-transition loop at priority {}",
                            node.node_id, tr.priority
                        ),
                    });
                }
            }
        }
    }

    let error_count = findings.iter().filter(|f| f.severity == "error").count();
    let warning_count = findings.iter().filter(|f| f.severity == "warning").count();
    let passed = error_count == 0;

    EdgeAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_count: nodes.len(),
        edge_count,
        error_count,
        warning_count,
        strict,
        passed,
        findings,
    }
}

fn render_text(r: &EdgeAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut edge-audit: {} v{} | nodes={} edges={} | errors={} warnings={} | strict={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.node_count,
        r.edge_count,
        r.error_count,
        r.warning_count,
        r.strict,
        verdict
    );
    if r.findings.is_empty() {
        out.push_str("  no transition priority or dead-edge hazards detected");
    } else {
        for f in &r.findings {
            let _ = writeln!(out, "  [{}] {}: {}", f.severity, f.code, f.message);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &EdgeAuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_count\":{},\"edge_count\":{},\"error_count\":{},\"warning_count\":{},\"strict\":{},\"idle_context_tokens\":{},\"passed\":{},\"findings\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_count,
        r.edge_count,
        r.error_count,
        r.warning_count,
        r.strict,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, f) in r.findings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"severity\":{},\"node_id\":{},\"code\":{},\"message\":{}}}",
            json_str(f.severity),
            f.node_id,
            json_str(f.code),
            json_str(&f.message),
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
    fn json_str_escapes_newlines() {
        assert_eq!(json_str("a\nb"), "\"a\\nb\"");
    }
}
