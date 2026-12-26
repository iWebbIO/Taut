use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const DIAMETER_USAGE: &str = "\
USAGE:
    taut diameter <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON directed diameter report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct DiameterReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    diameter: usize,
    witness_pair: Option<(u32, u32)>,
    reachable_pairs: usize,
    avg_shortest_path: f64,
}

/// Executes `taut diameter <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_diameter(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DIAMETER_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut diameter'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut diameter'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut diameter requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_diameter_report(&bundle);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_diameter_report(bundle: &TautBundle) -> DiameterReport {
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

    let (diameter, witness_pair, reachable_pairs, total_dist) = compute_diameter(&adj);
    let avg_shortest_path = if reachable_pairs > 0 {
        total_dist as f64 / reachable_pairs as f64
    } else {
        0.0
    };

    DiameterReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        diameter,
        witness_pair,
        reachable_pairs,
        avg_shortest_path,
    }
}

fn compute_diameter(adj: &BTreeMap<u32, Vec<u32>>) -> (usize, Option<(u32, u32)>, usize, usize) {
    let mut diameter = 0usize;
    let mut witness: Option<(u32, u32)> = None;
    let mut reachable_pairs = 0usize;
    let mut total_dist = 0usize;

    for &start in adj.keys() {
        let mut dist: BTreeMap<u32, usize> = BTreeMap::new();
        let mut queue: VecDeque<u32> = VecDeque::new();
        dist.insert(start, 0);
        queue.push_back(start);

        while let Some(u) = queue.pop_front() {
            let d = dist[&u];
            if let Some(neighbors) = adj.get(&u) {
                for &v in neighbors {
                    if let Entry::Vacant(e) = dist.entry(v) {
                        e.insert(d + 1);
                        queue.push_back(v);
                    }
                }
            }
        }

        for (target, d) in dist {
            if target == start {
                continue;
            }
            reachable_pairs += 1;
            total_dist += d;
            if d > diameter || (d == diameter && witness.is_none()) {
                diameter = d;
                witness = Some((start, target));
            }
        }
    }

    (diameter, witness, reachable_pairs, total_dist)
}

fn render_text(r: &DiameterReport) -> String {
    let witness_str = match r.witness_pair {
        Some((u, v)) => format!("{u}->{v}"),
        None => "none".to_string(),
    };
    format!(
        "taut diameter: {} v{} | nodes={} | diameter={} | witness={} | reachable_pairs={} | avg_shortest_path={:.4} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.diameter,
        witness_str,
        r.reachable_pairs,
        r.avg_shortest_path,
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &DiameterReport) -> String {
    let witness_json = match r.witness_pair {
        Some((u, v)) => format!("[{u},{v}]"),
        None => "null".to_string(),
    };
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"diameter\":{},\"witness_pair\":{},\"reachable_pairs\":{},\"avg_shortest_path\":{:.4},\"idle_context_tokens\":{}}}",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.diameter,
        witness_json,
        r.reachable_pairs,
        r.avg_shortest_path,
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
    fn compute_diameter_measures_chain() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2]);
        adj.insert(2, vec![3]);
        adj.insert(3, vec![4]);
        adj.insert(4, vec![]);
        let (diam, witness, pairs, _) = compute_diameter(&adj);
        assert_eq!(diam, 3);
        assert_eq!(witness, Some((1, 4)));
        assert_eq!(pairs, 6);
    }
}
