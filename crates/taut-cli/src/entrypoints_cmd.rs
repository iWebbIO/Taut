use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const ENTRYPOINTS_USAGE: &str = "\
USAGE:
    taut entrypoints <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON entrypoint & reachability map
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct EntrypointRow {
    node_id: u32,
    vector_count: usize,
    outgoing_degree: usize,
    reachable_nodes: usize,
}

#[derive(Debug, Clone)]
struct EntrypointsReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    unreachable_node_count: usize,
    entrypoints: Vec<EntrypointRow>,
}

/// Executes `taut entrypoints <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_entrypoints(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(ENTRYPOINTS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut entrypoints'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut entrypoints'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut entrypoints requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_entrypoints_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_entrypoints_report(bundle: &TautBundle) -> EntrypointsReport {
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

    let mut vec_counts: BTreeMap<u32, usize> = BTreeMap::new();
    for v in bundle.vectors().entries() {
        *vec_counts.entry(v.target_node_id).or_insert(0) += 1;
    }

    let mut global_reachable: BTreeSet<u32> = BTreeSet::new();
    let mut entrypoints = Vec::new();
    for (&node_id, &vector_count) in &vec_counts {
        let reached = reachable_from(&adj, node_id);
        for &r in &reached {
            global_reachable.insert(r);
        }
        let outgoing_degree = adj.get(&node_id).map_or(0, Vec::len);
        entrypoints.push(EntrypointRow {
            node_id,
            vector_count,
            outgoing_degree,
            reachable_nodes: reached.len(),
        });
    }

    let total_nodes = adj.len();
    let unreachable_node_count = adj
        .keys()
        .filter(|id| !global_reachable.contains(id))
        .count();

    EntrypointsReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes,
        unreachable_node_count,
        entrypoints,
    }
}

fn reachable_from(adj: &BTreeMap<u32, Vec<u32>>, start: u32) -> BTreeSet<u32> {
    let mut visited = BTreeSet::new();
    if !adj.contains_key(&start) {
        return visited;
    }
    let mut queue = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);
    while let Some(curr) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&curr) {
            for &next in neighbors {
                if adj.contains_key(&next) && visited.insert(next) {
                    queue.push_back(next);
                }
            }
        }
    }
    visited
}

fn render_text(r: &EntrypointsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut entrypoints: {} v{} | entrypoints={} | total_nodes={} | unreachable={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.entrypoints.len(),
        r.total_nodes,
        r.unreachable_node_count,
        IDLE_CONTEXT_TOKENS
    );
    for ep in &r.entrypoints {
        let _ = writeln!(
            out,
            "  - node={} | vectors={} | out_degree={} | reachable={}",
            ep.node_id, ep.vector_count, ep.outgoing_degree, ep.reachable_nodes
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &EntrypointsReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"entrypoint_count\":{},\"total_nodes\":{},\"unreachable_node_count\":{},\"idle_context_tokens\":{},\"entrypoints\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.entrypoints.len(),
        r.total_nodes,
        r.unreachable_node_count,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, ep) in r.entrypoints.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"vector_count\":{},\"outgoing_degree\":{},\"reachable_nodes\":{}}}",
            ep.node_id, ep.vector_count, ep.outgoing_degree, ep.reachable_nodes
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
    fn reachable_from_counts_connected_subgraph() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![3]);
        adj.insert(3, vec![]);
        adj.insert(4, vec![]);
        assert_eq!(reachable_from(&adj, 1).len(), 3);
        assert_eq!(reachable_from(&adj, 4).len(), 1);
    }
}
