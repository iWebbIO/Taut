use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const REGISTER_AUDIT_USAGE: &str = "\
USAGE:
    taut register-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --strict                   Fail with non-zero exit on dead/unread register write warnings
    --json                     Emit deterministic JSON register-flow report
    -h, --help                 Print help information";

const BUILTIN_INPUT_REGISTERS: &[&str] = &["user_query", "input", "query", "session_id"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Severity {
    Error,
    Warning,
}

impl Severity {
    fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone)]
struct RegisterFinding {
    severity: Severity,
    code: &'static str,
    register: String,
    node_id: u32,
    message: String,
}

#[derive(Debug, Clone)]
struct RegisterAuditReport {
    bundle_name: String,
    bundle_version: String,
    node_count: usize,
    distinct_registers: usize,
    total_reads: usize,
    total_writes: usize,
    error_count: usize,
    warning_count: usize,
    strict: bool,
    passed: bool,
    findings: Vec<RegisterFinding>,
}

/// Executes `taut register-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_register_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(REGISTER_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut strict = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--strict" => strict = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut register-audit'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut register-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path
        .ok_or_else(|| "taut register-audit requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = audit_registers(&bundle, strict);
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

fn is_builtin_input(reg: &str) -> bool {
    BUILTIN_INPUT_REGISTERS.contains(&reg)
}

fn audit_registers(bundle: &TautBundle, strict: bool) -> RegisterAuditReport {
    let mut readers: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    let mut writers: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    let mut distinct: BTreeSet<&str> = BTreeSet::new();
    let mut total_reads = 0usize;
    let mut total_writes = 0usize;

    for node in bundle.graph().nodes() {
        for r in &node.register_reads {
            distinct.insert(r.as_str());
            readers.entry(r.as_str()).or_default().push(node.node_id);
            total_reads += 1;
        }
        for w in &node.register_writes {
            distinct.insert(w.as_str());
            writers.entry(w.as_str()).or_default().push(node.node_id);
            total_writes += 1;
        }
    }

    let mut findings: Vec<RegisterFinding> = Vec::new();

    // 1. Read-before-write / never-written register hazard
    for (reg, r_nodes) in &readers {
        if !is_builtin_input(reg) && !writers.contains_key(reg) {
            for &nid in r_nodes {
                findings.push(RegisterFinding {
                    severity: Severity::Error,
                    code: "READ_NEVER_WRITTEN",
                    register: (*reg).to_string(),
                    node_id: nid,
                    message: format!(
                        "node_{nid} reads register '{reg}' which is never written by any node"
                    ),
                });
            }
        }
    }

    // 2. Dead / unread register write warning
    for (reg, w_nodes) in &writers {
        if !readers.contains_key(reg) {
            for &nid in w_nodes {
                findings.push(RegisterFinding {
                    severity: Severity::Warning,
                    code: "DEAD_REGISTER_WRITE",
                    register: (*reg).to_string(),
                    node_id: nid,
                    message: format!(
                        "node_{nid} writes register '{reg}' which is never read by any node"
                    ),
                });
            }
        }
    }

    let error_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warning_count = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();
    let passed = error_count == 0 && (!strict || warning_count == 0);

    RegisterAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_count: bundle.graph().nodes().len(),
        distinct_registers: distinct.len(),
        total_reads,
        total_writes,
        error_count,
        warning_count,
        strict,
        passed,
        findings,
    }
}

fn render_text(r: &RegisterAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut register-audit: {} v{} | nodes={} | registers={} (reads={}, writes={}) | errors={} warnings={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.node_count,
        r.distinct_registers,
        r.total_reads,
        r.total_writes,
        r.error_count,
        r.warning_count,
        verdict
    );
    if r.findings.is_empty() {
        out.push_str("  no register dataflow hazards detected");
    } else {
        for f in &r.findings {
            let _ = writeln!(out, "  [{}] {}: {}", f.severity.as_str(), f.code, f.message);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &RegisterAuditReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_count\":{},\"distinct_registers\":{},\"total_reads\":{},\"total_writes\":{},\"error_count\":{},\"warning_count\":{},\"strict\":{},\"idle_context_tokens\":{},\"passed\":{},\"findings\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_count,
        r.distinct_registers,
        r.total_reads,
        r.total_writes,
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
            "{{\"severity\":{},\"code\":{},\"register\":{},\"node_id\":{},\"message\":{}}}",
            json_str(f.severity.as_str()),
            json_str(f.code),
            json_str(&f.register),
            f.node_id,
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
    fn recognizes_builtin_input_registers() {
        assert!(is_builtin_input("user_query"));
        assert!(is_builtin_input("input"));
        assert!(!is_builtin_input("custom_state"));
    }
}
