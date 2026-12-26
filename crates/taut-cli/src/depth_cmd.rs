use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const DEPTH_USAGE: &str = "\
USAGE:
    taut depth <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON graph depth & diameter profile
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct EntryDepth {
    entry_node_id: u32,
    max_depth: usize,
    deepest_node_id: u32,
}

#[derive(Debug, Clone)]
struct DepthReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    diameter: usize,
    max_entry_depth: usize,
    entries: Vec<EntryDepth>,
}

/// Executes `taut depth <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_depth(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DEPTH_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut depth'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut depth'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut depth requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_depth_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_depth_report(bundle: &TautBundle) -> DepthReport {
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        let mut nexts: Vec<u32> = node
            .transitions
            .iter()
            .filter_map(|tr| match tr.target {
                TransitionTarget::Node(id) => Some(id),
                TransitionTarget::Terminal | TransitionTarget::EscapeHatch => None,
            })
            .collect();
        nexts.sort_unstable();
        nexts.dedup();
        adj.insert(node.node_id, nexts);
    }

    let mut diameter = 0usize;
    for &nid in adj.keys() {
        let (max_d, _) = bfs_max_depth(&adj, nid);
        if max_d > diameter {
            diameter = max_d;
        }
    }

    let entry_nodes: BTreeSet<u32> = bundle
        .vectors()
        .entries()
        .iter()
        .map(|v| v.target_node_id)
        .filter(|id| adj.contains_key(id))
        .collect();

    let mut entries = Vec::new();
    let mut max_entry_depth = 0usize;
    for &entry_node_id in &entry_nodes {
        let (max_depth, deepest_node_id) = bfs_max_depth(&adj, entry_node_id);
        if max_depth > max_entry_depth {
            max_entry_depth = max_depth;
        }
        entries.push(EntryDepth {
            entry_node_id,
            max_depth,
            deepest_node_id,
        });
    }

    DepthReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        diameter,
        max_entry_depth,
        entries,
    }
}

fn bfs_max_depth(adj: &BTreeMap<u32, Vec<u32>>, start: u32) -> (usize, u32) {
    let mut dist: BTreeMap<u32, usize> = BTreeMap::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    dist.insert(start, 0);
    queue.push_back(start);

    let mut max_d = 0usize;
    let mut deepest = start;

    while let Some(u) = queue.pop_front() {
        let d = dist[&u];
        if d > max_d || (d == max_d && u < deepest) {
            max_d = d;
            deepest = u;
        }
        if let Some(neighbors) = adj.get(&u) {
            for &v in neighbors {
                if adj.contains_key(&v) && !dist.contains_key(&v) {
                    dist.insert(v, d + 1);
                    queue.push_back(v);
                }
            }
        }
    }
    (max_d, deepest)
}

fn render_text(r: &DepthReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut depth: {} v{} | total_nodes={} | diameter={} | max_entry_depth={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.diameter,
        r.max_entry_depth,
        IDLE_CONTEXT_TOKENS
    );
    for e in &r.entries {
        let _ = writeln!(
            out,
            "  - entry_node={} | max_depth={} | deepest_node={}",
            e.entry_node_id, e.max_depth, e.deepest_node_id
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &DepthReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"diameter\":{},\"max_entry_depth\":{},\"idle_context_tokens\":{},\"entries\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.diameter,
        r.max_entry_depth,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, e) in r.entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"entry_node_id\":{},\"max_depth\":{},\"deepest_node_id\":{}}}",
            e.entry_node_id, e.max_depth, e.deepest_node_id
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
    fn bfs_max_depth_finds_deepest_node() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![3]);
        adj.insert(3, vec![]);
        assert_eq!(bfs_max_depth(&adj, 1), (2, 3));
    }
}
