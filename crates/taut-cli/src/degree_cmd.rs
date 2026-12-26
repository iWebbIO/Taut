use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const DEGREE_USAGE: &str = "\
USAGE:
    taut degree <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-out <N>              Exit non-zero if any node exceeds out-degree N
    --json                     Emit deterministic JSON fan-in/fan-out degree report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct NodeDegree {
    node_id: u32,
    in_degree: usize,
    out_degree: usize,
}

#[derive(Debug, Clone)]
struct DegreeReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    max_in_degree: usize,
    max_out_degree: usize,
    hub_node_id: Option<u32>,
    nodes: Vec<NodeDegree>,
}

/// Executes `taut degree <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_degree(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DEGREE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_out_limit: Option<usize> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-out".to_string())?;
                max_out_limit = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-out '{val}'"))?,
                );
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut degree'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut degree'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut degree requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_degree_report(&bundle);
    if let Some(limit) = max_out_limit {
        if report.max_out_degree > limit {
            return Err(format!(
                "degree gate failed: max out-degree {} exceeds --max-out {}",
                report.max_out_degree, limit
            ));
        }
    }

    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_degree_report(bundle: &TautBundle) -> DegreeReport {
    let mut in_deg: BTreeMap<u32, usize> = BTreeMap::new();
    let mut out_deg: BTreeMap<u32, usize> = BTreeMap::new();

    for node in bundle.graph().nodes() {
        in_deg.entry(node.node_id).or_insert(0);
        out_deg.insert(node.node_id, node.transitions.len());
    }

    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            if let TransitionTarget::Node(target_id) = tr.target {
                if let Some(cnt) = in_deg.get_mut(&target_id) {
                    *cnt += 1;
                }
            }
        }
    }

    let mut nodes = Vec::with_capacity(out_deg.len());
    let mut max_in_degree = 0usize;
    let mut max_out_degree = 0usize;
    let mut hub_node_id: Option<u32> = None;
    let mut best_total = 0usize;

    for (&node_id, &out_d) in &out_deg {
        let in_d = in_deg.get(&node_id).copied().unwrap_or(0);
        if in_d > max_in_degree {
            max_in_degree = in_d;
        }
        if out_d > max_out_degree {
            max_out_degree = out_d;
        }
        let total = in_d + out_d;
        if hub_node_id.is_none() || total > best_total {
            best_total = total;
            hub_node_id = Some(node_id);
        }
        nodes.push(NodeDegree {
            node_id,
            in_degree: in_d,
            out_degree: out_d,
        });
    }

    DegreeReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: nodes.len(),
        max_in_degree,
        max_out_degree,
        hub_node_id,
        nodes,
    }
}

fn render_text(r: &DegreeReport) -> String {
    let mut out = String::new();
    let hub = r
        .hub_node_id
        .map_or_else(|| "none".to_string(), |id| id.to_string());
    let _ = writeln!(
        out,
        "taut degree: {} v{} | nodes={} | max_in={} | max_out={} | hub_node={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.max_in_degree,
        r.max_out_degree,
        hub,
        IDLE_CONTEXT_TOKENS
    );
    for n in &r.nodes {
        let _ = writeln!(
            out,
            "  - node={} | in={} | out={}",
            n.node_id, n.in_degree, n.out_degree
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &DegreeReport) -> String {
    let mut out = String::new();
    let hub_json = match r.hub_node_id {
        Some(id) => id.to_string(),
        None => "null".to_string(),
    };
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"max_in_degree\":{},\"max_out_degree\":{},\"hub_node_id\":{},\"idle_context_tokens\":{},\"nodes\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.max_in_degree,
        r.max_out_degree,
        hub_json,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, n) in r.nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"in_degree\":{},\"out_degree\":{}}}",
            n.node_id, n.in_degree, n.out_degree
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
    fn degree_usage_mentions_max_out() {
        let out = cmd_degree(&["--help".to_string()]).expect("help");
        assert!(out.contains("--max-out"));
    }
}
