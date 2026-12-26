use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const GIRTH_USAGE: &str = "\
USAGE:
    taut girth <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON directed girth report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct GirthReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    girth: Option<usize>,
    witness_cycle: Vec<u32>,
}

/// Executes `taut girth <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_girth(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(GIRTH_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut girth'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut girth'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut girth requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_girth_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_girth_report(bundle: &TautBundle) -> GirthReport {
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        adj.entry(node.node_id).or_default();
    }
    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            if let TransitionTarget::Node(next_id) = tr.target {
                if adj.contains_key(&next_id) {
                    adj.entry(node.node_id).or_default().push(next_id);
                }
            }
        }
    }
    for neighbors in adj.values_mut() {
        neighbors.sort_unstable();
        neighbors.dedup();
    }

    let best_cycle = compute_shortest_cycle(&adj);
    let girth = best_cycle.as_ref().map(|c| c.len() - 1);

    GirthReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        girth,
        witness_cycle: best_cycle.unwrap_or_default(),
    }
}

fn compute_shortest_cycle(adj: &BTreeMap<u32, Vec<u32>>) -> Option<Vec<u32>> {
    let mut best: Option<Vec<u32>> = None;

    for &start in adj.keys() {
        if let Some(cycle) = shortest_cycle_from(adj, start) {
            let replace = match &best {
                None => true,
                Some(cur) => cycle.len() < cur.len(),
            };
            if replace {
                best = Some(cycle);
                if best.as_ref().is_some_and(|c| c.len() == 2) {
                    break;
                }
            }
        }
    }
    best
}

fn shortest_cycle_from(adj: &BTreeMap<u32, Vec<u32>>, start: u32) -> Option<Vec<u32>> {
    let mut dist: BTreeMap<u32, usize> = BTreeMap::new();
    let mut parent: BTreeMap<u32, u32> = BTreeMap::new();
    let mut queue: VecDeque<u32> = VecDeque::new();

    if let Some(neighbors) = adj.get(&start) {
        for &v in neighbors {
            if v == start {
                return Some(vec![start, start]);
            }
            if let Entry::Vacant(e) = dist.entry(v) {
                e.insert(1);
                parent.insert(v, start);
                queue.push_back(v);
            }
        }
    }

    while let Some(u) = queue.pop_front() {
        let d = dist[&u];
        if let Some(neighbors) = adj.get(&u) {
            for &v in neighbors {
                if v == start {
                    let mut path = vec![start];
                    let mut cur = u;
                    let mut rev = Vec::new();
                    while cur != start {
                        rev.push(cur);
                        cur = parent[&cur];
                    }
                    rev.reverse();
                    path.extend(rev);
                    path.push(start);
                    return Some(path);
                }
                if let Entry::Vacant(e) = dist.entry(v) {
                    e.insert(d + 1);
                    parent.insert(v, u);
                    queue.push_back(v);
                }
            }
        }
    }

    None
}

fn render_text(r: &GirthReport) -> String {
    let girth_str = match r.girth {
        Some(g) => g.to_string(),
        None => "acyclic".to_string(),
    };
    let witness: Vec<String> = r.witness_cycle.iter().map(ToString::to_string).collect();
    format!(
        "taut girth: {} v{} | nodes={} | girth={} | witness=[{}] | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        girth_str,
        witness.join(" -> "),
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &GirthReport) -> String {
    let girth_json = match r.girth {
        Some(g) => g.to_string(),
        None => "null".to_string(),
    };
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"is_acyclic\":{},\"girth\":{},\"idle_context_tokens\":{},\"witness_cycle\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.girth.is_none(),
        girth_json,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, id) in r.witness_cycle.iter().enumerate() {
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
    fn compute_shortest_cycle_finds_triangle() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![3]);
        adj.insert(3, vec![1]);
        let cyc = compute_shortest_cycle(&adj).expect("triangle cycle");
        assert_eq!(cyc, vec![1, 2, 3, 1]);
    }
}
