use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const CYCLES_USAGE: &str = "\
USAGE:
    taut cycles <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --fail-on-cycle            Exit non-zero if one or more directed cycles are detected
    --json                     Emit deterministic JSON cycle detection report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct CycleWitness {
    from_node: u32,
    to_node: u32,
    path: Vec<u32>,
}

#[derive(Debug, Clone)]
struct CyclesReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    is_dag: bool,
    cycles: Vec<CycleWitness>,
}

/// Executes `taut cycles <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_cycles(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CYCLES_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut fail_on_cycle = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--fail-on-cycle" => fail_on_cycle = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut cycles'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut cycles'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut cycles requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_cycles_report(&bundle);
    if fail_on_cycle && !report.is_dag {
        return Err(format!(
            "cycle gate failed: detected {} directed cycle(s) in '{}'",
            report.cycles.len(),
            report.bundle_name
        ));
    }

    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn build_cycles_report(bundle: &TautBundle) -> CyclesReport {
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

    let cycles = detect_cycles(&adj);
    CyclesReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        is_dag: cycles.is_empty(),
        cycles,
    }
}

fn detect_cycles(adj: &BTreeMap<u32, Vec<u32>>) -> Vec<CycleWitness> {
    let mut color: BTreeMap<u32, u8> = adj.keys().map(|&k| (k, 0u8)).collect();
    let mut stack: Vec<u32> = Vec::new();
    let mut cycles: Vec<CycleWitness> = Vec::new();

    for &start in adj.keys() {
        if color.get(&start).copied().unwrap_or(0) == 0 {
            dfs_visit(start, adj, &mut color, &mut stack, &mut cycles);
        }
    }
    cycles
}

fn dfs_visit(
    u: u32,
    adj: &BTreeMap<u32, Vec<u32>>,
    color: &mut BTreeMap<u32, u8>,
    stack: &mut Vec<u32>,
    cycles: &mut Vec<CycleWitness>,
) {
    color.insert(u, 1);
    stack.push(u);

    if let Some(neighbors) = adj.get(&u) {
        for &v in neighbors {
            match color.get(&v).copied().unwrap_or(2) {
                0 => dfs_visit(v, adj, color, stack, cycles),
                1 => {
                    if let Some(pos) = stack.iter().position(|&n| n == v) {
                        let mut path = stack[pos..].to_vec();
                        path.push(v);
                        cycles.push(CycleWitness {
                            from_node: u,
                            to_node: v,
                            path,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    stack.pop();
    color.insert(u, 2);
}

fn render_text(r: &CyclesReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut cycles: {} v{} | total_nodes={} | is_dag={} | cycles={} | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.is_dag,
        r.cycles.len(),
        IDLE_CONTEXT_TOKENS
    );
    for c in &r.cycles {
        let chain: Vec<String> = c.path.iter().map(ToString::to_string).collect();
        let _ = writeln!(
            out,
            "  - back_edge={}->{} | witness=[{}]",
            c.from_node,
            c.to_node,
            chain.join(" -> ")
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &CyclesReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"is_dag\":{},\"cycle_count\":{},\"idle_context_tokens\":{},\"cycles\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.is_dag,
        r.cycles.len(),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, c) in r.cycles.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"from_node\":{},\"to_node\":{},\"path\":[",
            c.from_node, c.to_node
        );
        for (pidx, nid) in c.path.iter().enumerate() {
            if pidx > 0 {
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
    fn detect_cycles_finds_back_edge_and_witness() {
        let mut dag = BTreeMap::new();
        dag.insert(1, vec![2]);
        dag.insert(2, vec![3]);
        dag.insert(3, vec![]);
        assert!(detect_cycles(&dag).is_empty());

        let mut cyc = BTreeMap::new();
        cyc.insert(1, vec![2]);
        cyc.insert(2, vec![3]);
        cyc.insert(3, vec![1]);
        let found = detect_cycles(&cyc);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, vec![1, 2, 3, 1]);
    }
}
