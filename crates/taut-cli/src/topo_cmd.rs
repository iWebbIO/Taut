use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const TOPO_USAGE: &str = "\
USAGE:
    taut topo <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON topological order & layer depth report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct TopoEntry {
    node_id: u32,
    layer: usize,
}

#[derive(Debug, Clone)]
struct TopoReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    is_dag: bool,
    max_layer: usize,
    order: Vec<TopoEntry>,
    remaining_cyclic_nodes: Vec<u32>,
}

/// Executes `taut topo <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_topo(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(TOPO_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut topo'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!("unexpected extra argument '{pos}' for 'taut topo'"));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut topo requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_topo_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_topo_report(bundle: &TautBundle) -> TopoReport {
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

    let (order, remaining_cyclic_nodes) = kahn_topo(&adj);
    let max_layer = order.iter().map(|e| e.layer).max().unwrap_or(0);
    TopoReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        is_dag: remaining_cyclic_nodes.is_empty(),
        max_layer,
        order,
        remaining_cyclic_nodes,
    }
}

fn kahn_topo(adj: &BTreeMap<u32, Vec<u32>>) -> (Vec<TopoEntry>, Vec<u32>) {
    let mut in_deg: BTreeMap<u32, usize> = adj.keys().map(|&k| (k, 0usize)).collect();
    for neighbors in adj.values() {
        for &v in neighbors {
            if let Some(cnt) = in_deg.get_mut(&v) {
                *cnt += 1;
            }
        }
    }

    let mut ready: BTreeSet<u32> = in_deg
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(&id, _)| id)
        .collect();
    let mut layer: BTreeMap<u32, usize> = adj.keys().map(|&k| (k, 0usize)).collect();
    let mut order = Vec::with_capacity(adj.len());

    while let Some(u) = ready.pop_first() {
        let u_layer = layer[&u];
        order.push(TopoEntry {
            node_id: u,
            layer: u_layer,
        });
        if let Some(neighbors) = adj.get(&u) {
            for &v in neighbors {
                if let Some(deg) = in_deg.get_mut(&v) {
                    let next_layer = u_layer + 1;
                    if next_layer > layer[&v] {
                        layer.insert(v, next_layer);
                    }
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(v);
                    }
                }
            }
        }
    }

    let placed: BTreeSet<u32> = order.iter().map(|e| e.node_id).collect();
    let remaining: Vec<u32> = adj
        .keys()
        .copied()
        .filter(|id| !placed.contains(id))
        .collect();
    (order, remaining)
}

fn render_text(r: &TopoReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut topo: {} v{} | nodes={} | is_dag={} | max_layer={} | cyclic_remaining={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.is_dag,
        r.max_layer,
        r.remaining_cyclic_nodes.len(),
        IDLE_CONTEXT_TOKENS
    );
    for e in &r.order {
        let _ = writeln!(out, "  - node={} | layer={}", e.node_id, e.layer);
    }
    if !r.remaining_cyclic_nodes.is_empty() {
        let ids: Vec<String> = r
            .remaining_cyclic_nodes
            .iter()
            .map(ToString::to_string)
            .collect();
        let _ = writeln!(out, "  remaining_cyclic=[{}]", ids.join(", "));
    }
    out.trim_end().to_string()
}

fn render_json(r: &TopoReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"is_dag\":{},\"max_layer\":{},\"idle_context_tokens\":{},\"order\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.is_dag,
        r.max_layer,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, e) in r.order.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"node_id\":{},\"layer\":{}}}", e.node_id, e.layer);
    }
    out.push_str("],\"remaining_cyclic_nodes\":[");
    for (idx, nid) in r.remaining_cyclic_nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{nid}");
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
    fn kahn_topo_orders_dag_and_computes_layers() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2, 3]);
        adj.insert(2, vec![4]);
        adj.insert(3, vec![4]);
        adj.insert(4, vec![]);
        let (order, rem) = kahn_topo(&adj);
        assert!(rem.is_empty());
        assert_eq!(order.len(), 4);
        assert_eq!(
            order[0],
            TopoEntry {
                node_id: 1,
                layer: 0
            }
        );
        assert_eq!(
            order[3],
            TopoEntry {
                node_id: 4,
                layer: 2
            }
        );
    }
}
