use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const LINEAGE_USAGE: &str = "\
USAGE:
    taut lineage <BUNDLE.taut> --node <ID> [OPTIONS]

OPTIONS:
    --node <ID>                Target graph node ID to inspect (required)
    --json                     Emit deterministic JSON ancestor & descendant report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct LineageReport {
    bundle_name: String,
    bundle_version: String,
    node_id: u32,
    ancestors: Vec<u32>,
    descendants: Vec<u32>,
}

/// Executes `taut lineage <BUNDLE.taut> --node <ID> [OPTIONS]`.
pub fn cmd_lineage(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(LINEAGE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut node_id: Option<u32> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--node" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --node".to_string())?;
                node_id = Some(
                    val.parse::<u32>()
                        .map_err(|_| format!("invalid --node ID '{val}'"))?,
                );
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut lineage'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut lineage'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut lineage requires a <BUNDLE.taut> path".to_string())?;
    let target = node_id.ok_or_else(|| "taut lineage requires --node <ID>".to_string())?;

    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_lineage_report(&bundle, target)?;
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_lineage_report(bundle: &TautBundle, target: u32) -> Result<LineageReport, String> {
    let mut fwd: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut rev: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

    for node in bundle.graph().nodes() {
        fwd.entry(node.node_id).or_default();
        rev.entry(node.node_id).or_default();
    }

    if !fwd.contains_key(&target) {
        return Err(format!("node {target} not found in bundle state graph"));
    }

    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            if let TransitionTarget::Node(next_id) = tr.target {
                if fwd.contains_key(&next_id) {
                    fwd.entry(node.node_id).or_default().push(next_id);
                    rev.entry(next_id).or_default().push(node.node_id);
                }
            }
        }
    }

    for list in fwd.values_mut() {
        list.sort_unstable();
        list.dedup();
    }
    for list in rev.values_mut() {
        list.sort_unstable();
        list.dedup();
    }

    let ancestors = bfs_proper_reachable(&rev, target);
    let descendants = bfs_proper_reachable(&fwd, target);

    Ok(LineageReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_id: target,
        ancestors,
        descendants,
    })
}

fn bfs_proper_reachable(adj: &BTreeMap<u32, Vec<u32>>, start: u32) -> Vec<u32> {
    let mut visited: BTreeSet<u32> = BTreeSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);

    let mut reached: BTreeSet<u32> = BTreeSet::new();
    while let Some(u) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&u) {
            for &v in neighbors {
                if visited.insert(v) {
                    reached.insert(v);
                    queue.push_back(v);
                }
            }
        }
    }
    reached.into_iter().collect()
}

fn render_text(r: &LineageReport) -> String {
    let anc: Vec<String> = r.ancestors.iter().map(ToString::to_string).collect();
    let desc: Vec<String> = r.descendants.iter().map(ToString::to_string).collect();
    format!(
        "taut lineage: {} v{} | node={} | ancestors({})=[{}] | descendants({})=[{}] | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.node_id,
        r.ancestors.len(),
        anc.join(", "),
        r.descendants.len(),
        desc.join(", "),
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &LineageReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_id\":{},\"ancestor_count\":{},\"descendant_count\":{},\"idle_context_tokens\":{},\"ancestors\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_id,
        r.ancestors.len(),
        r.descendants.len(),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, id) in r.ancestors.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{id}");
    }
    out.push_str("],\"descendants\":[");
    for (idx, id) in r.descendants.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{id}");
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
    fn bfs_proper_reachable_finds_chain() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![3]);
        adj.insert(3, vec![]);
        assert_eq!(bfs_proper_reachable(&adj, 1), vec![2, 3]);
    }
}
