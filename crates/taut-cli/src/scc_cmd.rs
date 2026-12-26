use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const SCC_USAGE: &str = "\
USAGE:
    taut scc <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON strongly connected components report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct SccComponent {
    nodes: Vec<u32>,
    is_cyclic: bool,
}

#[derive(Debug, Clone)]
struct SccReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    cyclic_scc_count: usize,
    components: Vec<SccComponent>,
}

/// Executes `taut scc <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_scc(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SCC_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut scc'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!("unexpected extra argument '{pos}' for 'taut scc'"));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut scc requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_scc_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_scc_report(bundle: &TautBundle) -> SccReport {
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

    let components = tarjan_scc(&adj);
    let cyclic_scc_count = components.iter().filter(|c| c.is_cyclic).count();
    SccReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        cyclic_scc_count,
        components,
    }
}

struct TarjanState {
    next_index: usize,
    index: BTreeMap<u32, usize>,
    lowlink: BTreeMap<u32, usize>,
    stack: Vec<u32>,
    on_stack: BTreeSet<u32>,
    raw_sccs: Vec<Vec<u32>>,
}

fn tarjan_scc(adj: &BTreeMap<u32, Vec<u32>>) -> Vec<SccComponent> {
    let mut st = TarjanState {
        next_index: 0,
        index: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        raw_sccs: Vec::new(),
    };

    for &v in adj.keys() {
        if !st.index.contains_key(&v) {
            strongconnect(v, adj, &mut st);
        }
    }

    let mut components: Vec<SccComponent> = st
        .raw_sccs
        .into_iter()
        .map(|mut nodes| {
            nodes.sort_unstable();
            let is_cyclic = nodes.len() > 1
                || (nodes.len() == 1
                    && adj
                        .get(&nodes[0])
                        .is_some_and(|nbrs| nbrs.contains(&nodes[0])));
            SccComponent { nodes, is_cyclic }
        })
        .collect();
    components.sort_by_key(|c| c.nodes[0]);
    components
}

fn strongconnect(v: u32, adj: &BTreeMap<u32, Vec<u32>>, st: &mut TarjanState) {
    let idx = st.next_index;
    st.next_index += 1;
    st.index.insert(v, idx);
    st.lowlink.insert(v, idx);
    st.stack.push(v);
    st.on_stack.insert(v);

    if let Some(neighbors) = adj.get(&v) {
        for &w in neighbors {
            if !adj.contains_key(&w) {
                continue;
            }
            if !st.index.contains_key(&w) {
                strongconnect(w, adj, st);
                let low_v = st.lowlink[&v];
                let low_w = st.lowlink[&w];
                if low_w < low_v {
                    st.lowlink.insert(v, low_w);
                }
            } else if st.on_stack.contains(&w) {
                let low_v = st.lowlink[&v];
                let idx_w = st.index[&w];
                if idx_w < low_v {
                    st.lowlink.insert(v, idx_w);
                }
            }
        }
    }

    if st.lowlink[&v] == st.index[&v] {
        let mut comp = Vec::new();
        while let Some(w) = st.stack.pop() {
            st.on_stack.remove(&w);
            comp.push(w);
            if w == v {
                break;
            }
        }
        st.raw_sccs.push(comp);
    }
}

fn render_text(r: &SccReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut scc: {} v{} | nodes={} | sccs={} | cyclic_sccs={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.components.len(),
        r.cyclic_scc_count,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, c) in r.components.iter().enumerate() {
        let ids: Vec<String> = c.nodes.iter().map(ToString::to_string).collect();
        let _ = writeln!(
            out,
            "  - scc#{} | size={} | cyclic={} | nodes=[{}]",
            idx + 1,
            c.nodes.len(),
            c.is_cyclic,
            ids.join(", ")
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &SccReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"scc_count\":{},\"cyclic_scc_count\":{},\"idle_context_tokens\":{},\"components\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.components.len(),
        r.cyclic_scc_count,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, c) in r.components.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"size\":{},\"is_cyclic\":{},\"nodes\":[",
            c.nodes.len(),
            c.is_cyclic
        );
        for (nidx, nid) in c.nodes.iter().enumerate() {
            if nidx > 0 {
                out.push(',');
            }
            let _ = write!(out, "{nid}");
        }
        out.push_str("]}");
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
    fn tarjan_groups_mutual_cycle_into_one_scc() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![1, 3]);
        adj.insert(3, vec![]);
        let sccs = tarjan_scc(&adj);
        assert_eq!(sccs.len(), 2);
        assert_eq!(sccs[0].nodes, vec![1, 2]);
        assert!(sccs[0].is_cyclic);
        assert_eq!(sccs[1].nodes, vec![3]);
        assert!(!sccs[1].is_cyclic);
    }
}
