use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const BRIDGES_USAGE: &str = "\
USAGE:
    taut bridges <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON bridge & articulation-point report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct BridgesReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    undirected_edges: usize,
    connected_components: usize,
    bridges: Vec<(u32, u32)>,
    articulation_points: Vec<u32>,
}

struct TarjanState {
    timer: usize,
    disc: BTreeMap<u32, usize>,
    low: BTreeMap<u32, usize>,
    bridges: BTreeSet<(u32, u32)>,
    articulation_points: BTreeSet<u32>,
}

/// Executes `taut bridges <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_bridges(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(BRIDGES_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut bridges'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut bridges'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut bridges requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_bridges_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_bridges_report(bundle: &TautBundle) -> BridgesReport {
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        adj.entry(node.node_id).or_default();
    }

    let mut edge_set: BTreeSet<(u32, u32)> = BTreeSet::new();
    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            if let TransitionTarget::Node(next_id) = tr.target {
                if next_id != node.node_id && adj.contains_key(&next_id) {
                    let edge = (node.node_id.min(next_id), node.node_id.max(next_id));
                    if edge_set.insert(edge) {
                        adj.entry(node.node_id).or_default().push(next_id);
                        adj.entry(next_id).or_default().push(node.node_id);
                    }
                }
            }
        }
    }

    for neighbors in adj.values_mut() {
        neighbors.sort_unstable();
        neighbors.dedup();
    }

    let (connected_components, bridges, articulation_points) = compute_bridges(&adj);

    BridgesReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        undirected_edges: edge_set.len(),
        connected_components,
        bridges,
        articulation_points,
    }
}

fn compute_bridges(adj: &BTreeMap<u32, Vec<u32>>) -> (usize, Vec<(u32, u32)>, Vec<u32>) {
    let mut state = TarjanState {
        timer: 0,
        disc: BTreeMap::new(),
        low: BTreeMap::new(),
        bridges: BTreeSet::new(),
        articulation_points: BTreeSet::new(),
    };
    let mut components = 0usize;

    for &node in adj.keys() {
        if !state.disc.contains_key(&node) {
            components += 1;
            dfs_tarjan(node, None, adj, &mut state);
        }
    }

    (
        components,
        state.bridges.into_iter().collect(),
        state.articulation_points.into_iter().collect(),
    )
}

fn dfs_tarjan(u: u32, parent: Option<u32>, adj: &BTreeMap<u32, Vec<u32>>, state: &mut TarjanState) {
    let cur_disc = state.timer;
    state.timer += 1;
    state.disc.insert(u, cur_disc);
    state.low.insert(u, cur_disc);

    let mut children = 0usize;
    if let Some(neighbors) = adj.get(&u) {
        for &v in neighbors {
            if !state.disc.contains_key(&v) {
                children += 1;
                dfs_tarjan(v, Some(u), adj, state);

                let low_v = state.low[&v];
                let low_u = state.low[&u].min(low_v);
                state.low.insert(u, low_u);

                if low_v > cur_disc {
                    state.bridges.insert((u.min(v), u.max(v)));
                }
                if parent.is_some() && low_v >= cur_disc {
                    state.articulation_points.insert(u);
                }
            } else if Some(v) != parent {
                let disc_v = state.disc[&v];
                let low_u = state.low[&u].min(disc_v);
                state.low.insert(u, low_u);
            }
        }
    }

    if parent.is_none() && children > 1 {
        state.articulation_points.insert(u);
    }
}

fn render_text(r: &BridgesReport) -> String {
    let bridges_list = if r.bridges.is_empty() {
        "none".to_string()
    } else {
        r.bridges
            .iter()
            .map(|(u, v)| format!("{u}-{v}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let ap_list = if r.articulation_points.is_empty() {
        "none".to_string()
    } else {
        r.articulation_points
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    format!(
        "taut bridges: {} v{} | nodes={} | undirected_edges={} | components={} | bridges={} [{}] | articulation_points={} [{}] | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.undirected_edges,
        r.connected_components,
        r.bridges.len(),
        bridges_list,
        r.articulation_points.len(),
        ap_list,
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &BridgesReport) -> String {
    let bridges_json = r
        .bridges
        .iter()
        .map(|(u, v)| format!("[{u},{v}]"))
        .collect::<Vec<_>>()
        .join(",");
    let ap_json = r
        .articulation_points
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"undirected_edges\":{},\"connected_components\":{},\"bridge_count\":{},\"bridges\":[{}],\"articulation_point_count\":{},\"articulation_points\":[{}],\"idle_context_tokens\":{}}}",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.undirected_edges,
        r.connected_components,
        r.bridges.len(),
        bridges_json,
        r.articulation_points.len(),
        ap_json,
        IDLE_CONTEXT_TOKENS
    )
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
    fn compute_bridges_identifies_chain_bridges_and_cut_vertices() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![1, 3]);
        adj.insert(3, vec![2, 4]);
        adj.insert(4, vec![3]);
        let (components, bridges, aps) = compute_bridges(&adj);
        assert_eq!(components, 1);
        assert_eq!(bridges, vec![(1, 2), (2, 3), (3, 4)]);
        assert_eq!(aps, vec![2, 3]);
    }

    #[test]
    fn compute_bridges_returns_empty_for_cycle() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2, 4]);
        adj.insert(2, vec![1, 3]);
        adj.insert(3, vec![2, 4]);
        adj.insert(4, vec![1, 3]);
        let (components, bridges, aps) = compute_bridges(&adj);
        assert_eq!(components, 1);
        assert!(bridges.is_empty());
        assert!(aps.is_empty());
    }

    #[test]
    fn compute_bridges_handles_barbell_and_disconnected_component() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2, 3]);
        adj.insert(2, vec![1, 3]);
        adj.insert(3, vec![1, 2, 4]);
        adj.insert(4, vec![3, 5, 6]);
        adj.insert(5, vec![4, 6]);
        adj.insert(6, vec![4, 5]);
        adj.insert(7, vec![]);
        let (components, bridges, aps) = compute_bridges(&adj);
        assert_eq!(components, 2);
        assert_eq!(bridges, vec![(3, 4)]);
        assert_eq!(aps, vec![3, 4]);
    }
}
