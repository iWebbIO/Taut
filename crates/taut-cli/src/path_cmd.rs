use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const PATH_USAGE: &str = "\
USAGE:
    taut path <BUNDLE.taut> --from <NODE_ID> --to <NODE_ID> [OPTIONS]

OPTIONS:
    --from <NODE_ID>           Start graph node ID
    --to <NODE_ID>             Destination graph node ID
    --json                     Emit deterministic JSON shortest-path report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct PathReport {
    bundle_name: String,
    bundle_version: String,
    from_node: u32,
    to_node: u32,
    reachable: bool,
    hops: Option<usize>,
    path: Vec<u32>,
}

/// Executes `taut path <BUNDLE.taut> --from <NODE_ID> --to <NODE_ID> [OPTIONS]`.
pub fn cmd_path(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(PATH_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut from_node: Option<u32> = None;
    let mut to_node: Option<u32> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--from" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --from".to_string())?;
                from_node = Some(
                    val.parse::<u32>()
                        .map_err(|_| format!("invalid --from '{val}'"))?,
                );
            }
            "--to" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --to".to_string())?;
                to_node = Some(
                    val.parse::<u32>()
                        .map_err(|_| format!("invalid --to '{val}'"))?,
                );
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut path'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!("unexpected extra argument '{pos}' for 'taut path'"));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path = bundle_path.ok_or_else(|| "taut path requires a <BUNDLE.taut> path".to_string())?;
    let start = from_node.ok_or_else(|| "taut path requires --from <NODE_ID>".to_string())?;
    let goal = to_node.ok_or_else(|| "taut path requires --to <NODE_ID>".to_string())?;

    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = find_shortest_path(&bundle, start, goal)?;
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn find_shortest_path(
    bundle: &TautBundle,
    from_node: u32,
    to_node: u32,
) -> Result<PathReport, String> {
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

    if !adj.contains_key(&from_node) {
        return Err(format!("start node {from_node} not found in bundle"));
    }
    if !adj.contains_key(&to_node) {
        return Err(format!("target node {to_node} not found in bundle"));
    }

    let path = bfs_path(&adj, from_node, to_node);
    let (reachable, hops, nodes) = match path {
        Some(p) => {
            let h = p.len().saturating_sub(1);
            (true, Some(h), p)
        }
        None => (false, None, Vec::new()),
    };

    Ok(PathReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        from_node,
        to_node,
        reachable,
        hops,
        path: nodes,
    })
}

fn bfs_path(adj: &BTreeMap<u32, Vec<u32>>, start: u32, goal: u32) -> Option<Vec<u32>> {
    if start == goal {
        return Some(vec![start]);
    }
    let mut visited: BTreeSet<u32> = BTreeSet::new();
    let mut parent: BTreeMap<u32, u32> = BTreeMap::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);

    while let Some(curr) = queue.pop_front() {
        if let Some(neighbors) = adj.get(&curr) {
            for &next in neighbors {
                if visited.insert(next) {
                    parent.insert(next, curr);
                    if next == goal {
                        let mut rev = vec![goal];
                        let mut p = curr;
                        while p != start {
                            rev.push(p);
                            p = parent[&p];
                        }
                        rev.push(start);
                        rev.reverse();
                        return Some(rev);
                    }
                    queue.push_back(next);
                }
            }
        }
    }
    None
}

fn render_text(r: &PathReport) -> String {
    if r.reachable {
        let chain: Vec<String> = r.path.iter().map(ToString::to_string).collect();
        format!(
            "taut path: {} v{} | {} -> {} | reachable=true | hops={} | path=[{}] | idle_tokens={}",
            r.bundle_name,
            r.bundle_version,
            r.from_node,
            r.to_node,
            r.hops.unwrap_or(0),
            chain.join(" -> "),
            IDLE_CONTEXT_TOKENS
        )
    } else {
        format!(
            "taut path: {} v{} | {} -> {} | reachable=false | hops=none | idle_tokens={}",
            r.bundle_name, r.bundle_version, r.from_node, r.to_node, IDLE_CONTEXT_TOKENS
        )
    }
}

fn render_json(r: &PathReport) -> String {
    let mut out = String::new();
    let hops_json = match r.hops {
        Some(h) => h.to_string(),
        None => "null".to_string(),
    };
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"from_node\":{},\"to_node\":{},\"reachable\":{},\"hops\":{},\"idle_context_tokens\":{},\"path\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.from_node,
        r.to_node,
        r.reachable,
        hops_json,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, nid) in r.path.iter().enumerate() {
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
    fn bfs_finds_shortest_path_and_handles_unreachable() {
        let mut adj = BTreeMap::new();
        adj.insert(1, vec![2, 3]);
        adj.insert(2, vec![4]);
        adj.insert(3, vec![4]);
        adj.insert(4, vec![]);
        adj.insert(5, vec![]);
        assert_eq!(bfs_path(&adj, 1, 4), Some(vec![1, 2, 4]));
        assert_eq!(bfs_path(&adj, 1, 5), None);
    }
}
