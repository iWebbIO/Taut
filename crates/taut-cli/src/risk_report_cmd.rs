use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const RISK_REPORT_USAGE: &str = "\
USAGE:
    taut risk-report <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-risk-score <N>       Fail if total bundle risk score exceeds N
    --json                     Emit deterministic JSON side-effect risk report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct NodeRiskRow {
    node_id: u32,
    tool_count: usize,
    risk_score: u32,
    max_class: &'static str,
}

#[derive(Debug, Clone)]
struct RiskReport {
    bundle_name: String,
    bundle_version: String,
    read_only_tools: usize,
    idempotent_write_tools: usize,
    state_mutating_tools: usize,
    external_irreversible_tools: usize,
    total_risk_score: u32,
    max_node_risk_score: u32,
    max_risk_cap: Option<u32>,
    passed: bool,
    nodes: Vec<NodeRiskRow>,
}

/// Executes `taut risk-report <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_risk_report(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(RISK_REPORT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_risk_score: Option<u32> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-risk-score" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-risk-score".to_string())?;
                let parsed = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --max-risk-score '{val}'"))?;
                max_risk_score = Some(parsed);
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut risk-report'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut risk-report'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut risk-report requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_risk_report(&bundle, max_risk_score);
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

fn risk_weight(class: SideEffectClass) -> u32 {
    match class {
        SideEffectClass::ReadOnly => 0,
        SideEffectClass::IdempotentWrite => 1,
        SideEffectClass::StateMutating => 3,
        SideEffectClass::ExternalIrreversible => 5,
    }
}

fn class_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn build_risk_report(bundle: &TautBundle, cap: Option<u32>) -> RiskReport {
    let mut tool_class_by_id: BTreeMap<u32, SideEffectClass> = BTreeMap::new();
    let mut read_only_tools = 0usize;
    let mut idempotent_write_tools = 0usize;
    let mut state_mutating_tools = 0usize;
    let mut external_irreversible_tools = 0usize;

    for tool in bundle.tools().tools() {
        tool_class_by_id.insert(tool.tool_id, tool.side_effect_class);
        match tool.side_effect_class {
            SideEffectClass::ReadOnly => read_only_tools += 1,
            SideEffectClass::IdempotentWrite => idempotent_write_tools += 1,
            SideEffectClass::StateMutating => state_mutating_tools += 1,
            SideEffectClass::ExternalIrreversible => external_irreversible_tools += 1,
        }
    }

    let mut nodes = Vec::new();
    let mut total_risk_score = 0u32;
    let mut max_node_risk_score = 0u32;

    for node in bundle.graph().nodes() {
        let mut node_score = 0u32;
        let mut highest = SideEffectClass::ReadOnly;
        for tid in &node.tool_ids {
            if let Some(&cls) = tool_class_by_id.get(tid) {
                let w = risk_weight(cls);
                node_score = node_score.saturating_add(w);
                if w > risk_weight(highest) {
                    highest = cls;
                }
            }
        }
        total_risk_score = total_risk_score.saturating_add(node_score);
        if node_score > max_node_risk_score {
            max_node_risk_score = node_score;
        }
        nodes.push(NodeRiskRow {
            node_id: node.node_id,
            tool_count: node.tool_ids.len(),
            risk_score: node_score,
            max_class: class_label(highest),
        });
    }

    let passed = match cap {
        Some(limit) => total_risk_score <= limit,
        None => true,
    };
    RiskReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        read_only_tools,
        idempotent_write_tools,
        state_mutating_tools,
        external_irreversible_tools,
        total_risk_score,
        max_node_risk_score,
        max_risk_cap: cap,
        passed,
        nodes,
    }
}

fn render_text(r: &RiskReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let cap_str = r
        .max_risk_cap
        .map(|c| c.to_string())
        .unwrap_or_else(|| "none".to_string());
    let _ = writeln!(
        out,
        "taut risk-report: {} v{} | total_risk={} | max_node_risk={} | cap={} | idle_tokens={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.total_risk_score,
        r.max_node_risk_score,
        cap_str,
        IDLE_CONTEXT_TOKENS,
        verdict
    );
    let _ = writeln!(
        out,
        "  tools: read_only={} idempotent_write={} state_mutating={} external_irreversible={}",
        r.read_only_tools,
        r.idempotent_write_tools,
        r.state_mutating_tools,
        r.external_irreversible_tools
    );
    for n in &r.nodes {
        let _ = writeln!(
            out,
            "  node_{}: tools={} risk_score={} max_class={}",
            n.node_id, n.tool_count, n.risk_score, n.max_class
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &RiskReport) -> String {
    let mut out = String::new();
    let cap_json = r
        .max_risk_cap
        .map(|c| c.to_string())
        .unwrap_or_else(|| "null".to_string());
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"read_only_tools\":{},\"idempotent_write_tools\":{},\"state_mutating_tools\":{},\"external_irreversible_tools\":{},\"total_risk_score\":{},\"max_node_risk_score\":{},\"max_risk_cap\":{},\"idle_context_tokens\":{},\"passed\":{},\"nodes\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.read_only_tools,
        r.idempotent_write_tools,
        r.state_mutating_tools,
        r.external_irreversible_tools,
        r.total_risk_score,
        r.max_node_risk_score,
        cap_json,
        IDLE_CONTEXT_TOKENS,
        r.passed
    );
    for (idx, n) in r.nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"tool_count\":{},\"risk_score\":{},\"max_class\":{}}}",
            n.node_id,
            n.tool_count,
            n.risk_score,
            json_str(n.max_class)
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
    fn risk_weights_are_monotonic() {
        assert!(
            risk_weight(SideEffectClass::ReadOnly) < risk_weight(SideEffectClass::IdempotentWrite)
        );
        assert!(
            risk_weight(SideEffectClass::IdempotentWrite)
                < risk_weight(SideEffectClass::StateMutating)
        );
        assert!(
            risk_weight(SideEffectClass::StateMutating)
                < risk_weight(SideEffectClass::ExternalIrreversible)
        );
    }
}
