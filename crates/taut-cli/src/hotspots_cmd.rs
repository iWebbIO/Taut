use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const HOTSPOTS_USAGE: &str = "\
USAGE:
    taut hotspots <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --top <N>                  Maximum number of hotspot nodes to display (default: 10)
    --json                     Emit deterministic JSON fan-in/fan-out hotspot report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct HotspotNode {
    node_id: u32,
    in_degree: usize,
    out_degree: usize,
    total_degree: usize,
}

#[derive(Debug, Clone)]
struct HotspotsReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    top_limit: usize,
    hotspots: Vec<HotspotNode>,
}

/// Executes `taut hotspots <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_hotspots(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(HOTSPOTS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut top_limit: usize = 10;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--top" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --top".to_string())?;
                top_limit = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top value '{val}'"))?;
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut hotspots'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut hotspots'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut hotspots requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_hotspots_report(&bundle, top_limit);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_hotspots_report(bundle: &TautBundle, top_limit: usize) -> HotspotsReport {
    let nodes = bundle.graph().nodes();
    let mut in_deg: BTreeMap<u32, usize> = nodes.iter().map(|n| (n.node_id, 0usize)).collect();
    let mut out_deg: BTreeMap<u32, usize> = BTreeMap::new();

    for node in nodes {
        out_deg.insert(node.node_id, node.transitions.len());
        for tr in &node.transitions {
            if let TransitionTarget::Node(target_id) = tr.target {
                if let Some(cnt) = in_deg.get_mut(&target_id) {
                    *cnt += 1;
                }
            }
        }
    }

    let mut ranked: Vec<HotspotNode> = nodes
        .iter()
        .map(|n| {
            let ind = in_deg.get(&n.node_id).copied().unwrap_or(0);
            let outd = out_deg.get(&n.node_id).copied().unwrap_or(0);
            HotspotNode {
                node_id: n.node_id,
                in_degree: ind,
                out_degree: outd,
                total_degree: ind + outd,
            }
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.total_degree
            .cmp(&a.total_degree)
            .then_with(|| b.out_degree.cmp(&a.out_degree))
            .then_with(|| a.node_id.cmp(&b.node_id))
    });
    ranked.truncate(top_limit);

    HotspotsReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: nodes.len(),
        top_limit,
        hotspots: ranked,
    }
}

fn render_text(r: &HotspotsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut hotspots: {} v{} | total_nodes={} | showing={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.hotspots.len(),
        IDLE_CONTEXT_TOKENS
    );
    for (rank, h) in r.hotspots.iter().enumerate() {
        let _ = writeln!(
            out,
            "  #{}: node={} | total={} (in={}, out={})",
            rank + 1,
            h.node_id,
            h.total_degree,
            h.in_degree,
            h.out_degree
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &HotspotsReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"top_limit\":{},\"idle_context_tokens\":{},\"hotspots\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.top_limit,
        IDLE_CONTEXT_TOKENS
    );
    for (idx, h) in r.hotspots.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"in_degree\":{},\"out_degree\":{},\"total_degree\":{}}}",
            h.node_id, h.in_degree, h.out_degree, h.total_degree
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
    fn hotspots_usage_mentions_top() {
        let out = cmd_hotspots(&["--help".to_string()]).expect("help");
        assert!(out.contains("--top"));
    }
}
