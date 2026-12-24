use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const ORPHAN_AUDIT_USAGE: &str = "\
USAGE:
    taut orphan-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --strict                   Exit non-zero if any unreachable node, shard, or tool is found
    --json                     Emit deterministic JSON orphan audit report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct OrphanAuditReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    reachable_nodes: usize,
    unreachable_node_ids: Vec<u32>,
    unreferenced_shard_ids: Vec<u32>,
    orphan_tool_ids: Vec<u32>,
    total_orphans: usize,
    passed: bool,
}

/// Executes `taut orphan-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_orphan_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(ORPHAN_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut strict = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--strict" => strict = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut orphan-audit'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut orphan-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut orphan-audit requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = audit_orphans(&bundle, strict);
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

fn audit_orphans(bundle: &TautBundle, strict: bool) -> OrphanAuditReport {
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        let entry = adj.entry(node.node_id).or_default();
        for t in &node.transitions {
            if let TransitionTarget::Node(target_id) = t.target {
                entry.push(target_id);
            }
        }
    }

    let mut queue: VecDeque<u32> = VecDeque::new();
    let mut reachable: BTreeSet<u32> = BTreeSet::new();

    for vec_entry in bundle.vectors().entries() {
        match vec_entry.scope_node_id {
            None => {
                if reachable.insert(vec_entry.target_node_id) {
                    queue.push_back(vec_entry.target_node_id);
                }
            }
            Some(parent) => {
                adj.entry(parent)
                    .or_default()
                    .push(vec_entry.target_node_id);
            }
        }
    }

    while let Some(u) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&u) {
            for &v in neighbors {
                if reachable.insert(v) {
                    queue.push_back(v);
                }
            }
        }
    }

    let mut used_shards: BTreeSet<u32> = BTreeSet::new();
    let mut used_tools: BTreeSet<u32> = BTreeSet::new();
    let mut unreachable_node_ids = Vec::new();

    for node in bundle.graph().nodes() {
        if reachable.contains(&node.node_id) {
            used_shards.insert(node.shard_id);
            for &tid in &node.tool_ids {
                used_tools.insert(tid);
            }
        } else {
            unreachable_node_ids.push(node.node_id);
        }
    }

    let unreferenced_shard_ids: Vec<u32> = bundle
        .shards()
        .shards()
        .iter()
        .filter(|s| !used_shards.contains(&s.shard_id))
        .map(|s| s.shard_id)
        .collect();

    let orphan_tool_ids: Vec<u32> = bundle
        .tools()
        .tools()
        .iter()
        .filter(|t| !used_tools.contains(&t.tool_id))
        .map(|t| t.tool_id)
        .collect();

    let total_orphans =
        unreachable_node_ids.len() + unreferenced_shard_ids.len() + orphan_tool_ids.len();
    let passed = !strict || total_orphans == 0;

    OrphanAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: bundle.graph().nodes().len(),
        reachable_nodes: reachable.len(),
        unreachable_node_ids,
        unreferenced_shard_ids,
        orphan_tool_ids,
        total_orphans,
        passed,
    }
}

fn render_text(r: &OrphanAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut orphan-audit: {} v{} | reachable={}/{} | unreachable_nodes={} | unreferenced_shards={} | orphan_tools={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.reachable_nodes,
        r.total_nodes,
        r.unreachable_node_ids.len(),
        r.unreferenced_shard_ids.len(),
        r.orphan_tool_ids.len(),
        verdict
    );
    if r.total_orphans == 0 {
        out.push_str("  zero unreachable nodes, unreferenced shards, or orphan tools detected");
    } else {
        if !r.unreachable_node_ids.is_empty() {
            let _ = writeln!(out, "  unreachable_nodes: {:?}", r.unreachable_node_ids);
        }
        if !r.unreferenced_shard_ids.is_empty() {
            let _ = writeln!(out, "  unreferenced_shards: {:?}", r.unreferenced_shard_ids);
        }
        if !r.orphan_tool_ids.is_empty() {
            let _ = writeln!(out, "  orphan_tools: {:?}", r.orphan_tool_ids);
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &OrphanAuditReport) -> String {
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"reachable_nodes\":{},\"unreachable_node_ids\":{},\"unreferenced_shard_ids\":{},\"orphan_tool_ids\":{},\"total_orphans\":{},\"idle_context_tokens\":{},\"passed\":{}}}",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.reachable_nodes,
        json_u32_array(&r.unreachable_node_ids),
        json_u32_array(&r.unreferenced_shard_ids),
        json_u32_array(&r.orphan_tool_ids),
        r.total_orphans,
        IDLE_CONTEXT_TOKENS,
        r.passed
    )
}

fn json_u32_array(vals: &[u32]) -> String {
    let mut out = String::from("[");
    for (idx, v) in vals.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{v}");
    }
    out.push(']');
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
    fn json_u32_array_formats_empty_and_non_empty() {
        assert_eq!(json_u32_array(&[]), "[]");
        assert_eq!(json_u32_array(&[1, 4, 9]), "[1,4,9]");
    }
}
