use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const LOOPS_USAGE: &str = "\
USAGE:
    taut loops <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --fail-on-loop             Exit non-zero if any self-loop or mutual 2-cycle is detected
    --json                     Emit deterministic JSON self-loop & 2-cycle report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct LoopsReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    self_loops: Vec<u32>,
    two_cycles: Vec<(u32, u32)>,
}

/// Executes `taut loops <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_loops(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(LOOPS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut fail_on_loop = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--fail-on-loop" => fail_on_loop = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut loops'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut loops'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path = bundle_path.ok_or_else(|| "taut loops requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_loops_report(&bundle);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    let total_loops = report.self_loops.len() + report.two_cycles.len();
    if fail_on_loop && total_loops > 0 {
        return Err(format!(
            "{rendered}\nloop gate failed: {} self-loop(s) and {} mutual 2-cycle(s) detected",
            report.self_loops.len(),
            report.two_cycles.len()
        ));
    }

    Ok(rendered)
}

fn build_loops_report(bundle: &TautBundle) -> LoopsReport {
    let mut adj: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        let entry = adj.entry(node.node_id).or_default();
        for tr in &node.transitions {
            if let TransitionTarget::Node(target) = tr.target {
                entry.insert(target);
            }
        }
    }

    let (self_loops, two_cycles) = find_loops(&adj);
    LoopsReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: adj.len(),
        self_loops,
        two_cycles,
    }
}

fn find_loops(adj: &BTreeMap<u32, BTreeSet<u32>>) -> (Vec<u32>, Vec<(u32, u32)>) {
    let mut self_loops = Vec::new();
    let mut two_cycles = Vec::new();

    for (&u, targets) in adj {
        if targets.contains(&u) {
            self_loops.push(u);
        }
        for &v in targets {
            if u < v && adj.get(&v).is_some_and(|back| back.contains(&u)) {
                two_cycles.push((u, v));
            }
        }
    }

    (self_loops, two_cycles)
}

fn render_text(r: &LoopsReport) -> String {
    let sl: Vec<String> = r.self_loops.iter().map(ToString::to_string).collect();
    let tc: Vec<String> = r
        .two_cycles
        .iter()
        .map(|(u, v)| format!("{u}<->{v}"))
        .collect();
    format!(
        "taut loops: {} v{} | nodes={} | self_loops({})=[{}] | two_cycles({})=[{}] | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.total_nodes,
        r.self_loops.len(),
        sl.join(", "),
        r.two_cycles.len(),
        tc.join(", "),
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &LoopsReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"total_nodes\":{},\"self_loop_count\":{},\"two_cycle_count\":{},\"idle_context_tokens\":{},\"self_loops\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.total_nodes,
        r.self_loops.len(),
        r.two_cycles.len(),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, u) in r.self_loops.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{u}");
    }
    out.push_str("],\"two_cycles\":[");
    for (idx, (u, v)) in r.two_cycles.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "[{u},{v}]");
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
    fn find_loops_detects_self_loop_and_mutual_two_cycle() {
        let mut adj: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        adj.insert(1, [1, 2].into_iter().collect());
        adj.insert(2, [1, 3].into_iter().collect());
        adj.insert(3, BTreeSet::new());
        let (sl, tc) = find_loops(&adj);
        assert_eq!(sl, vec![1]);
        assert_eq!(tc, vec![(1, 2)]);
    }
}
