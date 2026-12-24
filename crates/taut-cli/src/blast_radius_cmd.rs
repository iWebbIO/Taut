use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};

const BLAST_RADIUS_USAGE: &str = "\
USAGE:
    taut blast-radius <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-irreversible <N>     Maximum allowed ExternalIrreversible tools reachable from any node
    --json                     Emit deterministic JSON blast-radius matrix
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct NodeBlastRadius {
    node_id: u32,
    reachable_nodes: usize,
    read_only: usize,
    idempotent_write: usize,
    state_mutating: usize,
    external_irreversible: usize,
    max_class: &'static str,
}

#[derive(Debug, Clone)]
struct BlastRadiusReport {
    bundle_name: String,
    bundle_version: String,
    node_count: usize,
    total_irreversible_tools: usize,
    max_reachable_irreversible: usize,
    max_irreversible_cap: Option<usize>,
    passed: bool,
    nodes: Vec<NodeBlastRadius>,
}

/// Executes `taut blast-radius <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_blast_radius(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(BLAST_RADIUS_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_irreversible_cap: Option<usize> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--max-irreversible" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --max-irreversible".to_string())?;
                max_irreversible_cap = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --max-irreversible '{val}'"))?,
                );
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut blast-radius'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut blast-radius'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut blast-radius requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = compute_blast_radius(&bundle, max_irreversible_cap);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn class_name(c: SideEffectClass) -> &'static str {
    match c {
        SideEffectClass::ReadOnly => "ReadOnly",
        SideEffectClass::IdempotentWrite => "IdempotentWrite",
        SideEffectClass::StateMutating => "StateMutating",
        SideEffectClass::ExternalIrreversible => "ExternalIrreversible",
    }
}

fn class_rank(c: SideEffectClass) -> u8 {
    match c {
        SideEffectClass::ReadOnly => 0,
        SideEffectClass::IdempotentWrite => 1,
        SideEffectClass::StateMutating => 2,
        SideEffectClass::ExternalIrreversible => 3,
    }
}

fn compute_blast_radius(
    bundle: &TautBundle,
    max_irreversible_cap: Option<usize>,
) -> BlastRadiusReport {
    let tool_classes: BTreeMap<u32, SideEffectClass> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t.side_effect_class))
        .collect();

    let total_irreversible_tools = bundle
        .tools()
        .tools()
        .iter()
        .filter(|t| t.side_effect_class == SideEffectClass::ExternalIrreversible)
        .count();

    let node_map: BTreeMap<u32, &taut_format::GraphNode> = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| (n.node_id, n))
        .collect();

    let mut nodes_out = Vec::with_capacity(node_map.len());
    let mut max_reachable_irreversible = 0usize;

    for &start_id in node_map.keys() {
        let mut visited: BTreeSet<u32> = BTreeSet::new();
        let mut queue: VecDeque<u32> = VecDeque::new();
        visited.insert(start_id);
        queue.push_back(start_id);

        let mut reachable_tools: BTreeSet<u32> = BTreeSet::new();

        while let Some(curr) = queue.pop_front() {
            if let Some(node) = node_map.get(&curr) {
                for &tid in &node.tool_ids {
                    reachable_tools.insert(tid);
                }
                for tr in &node.transitions {
                    if let TransitionTarget::Node(next_id) = tr.target {
                        if visited.insert(next_id) {
                            queue.push_back(next_id);
                        }
                    }
                }
            }
        }

        let mut read_only = 0usize;
        let mut idempotent_write = 0usize;
        let mut state_mutating = 0usize;
        let mut external_irreversible = 0usize;
        let mut max_c = SideEffectClass::ReadOnly;

        for tid in reachable_tools {
            if let Some(&cls) = tool_classes.get(&tid) {
                if class_rank(cls) > class_rank(max_c) {
                    max_c = cls;
                }
                match cls {
                    SideEffectClass::ReadOnly => read_only += 1,
                    SideEffectClass::IdempotentWrite => idempotent_write += 1,
                    SideEffectClass::StateMutating => state_mutating += 1,
                    SideEffectClass::ExternalIrreversible => external_irreversible += 1,
                }
            }
        }

        if external_irreversible > max_reachable_irreversible {
            max_reachable_irreversible = external_irreversible;
        }

        nodes_out.push(NodeBlastRadius {
            node_id: start_id,
            reachable_nodes: visited.len(),
            read_only,
            idempotent_write,
            state_mutating,
            external_irreversible,
            max_class: class_name(max_c),
        });
    }

    let passed = match max_irreversible_cap {
        Some(cap) => max_reachable_irreversible <= cap,
        None => true,
    };

    BlastRadiusReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_count: nodes_out.len(),
        total_irreversible_tools,
        max_reachable_irreversible,
        max_irreversible_cap,
        passed,
        nodes: nodes_out,
    }
}

fn render_text(r: &BlastRadiusReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut blast-radius: {} v{} | nodes={} | irreversible_tools={} | max_reachable_irreversible={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.node_count,
        r.total_irreversible_tools,
        r.max_reachable_irreversible,
        verdict
    );
    for n in &r.nodes {
        let _ = writeln!(
            out,
            "  node_{:<3} reachable={} max_class={:<20} (ro={}, idem={}, mut={}, irrev={})",
            n.node_id,
            n.reachable_nodes,
            n.max_class,
            n.read_only,
            n.idempotent_write,
            n.state_mutating,
            n.external_irreversible
        );
    }
    if let Some(cap) = r.max_irreversible_cap {
        if !r.passed {
            let _ = writeln!(
                out,
                "  FAIL: max reachable irreversible tools {} exceeds --max-irreversible {cap}",
                r.max_reachable_irreversible
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &BlastRadiusReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_count\":{},\"total_irreversible_tools\":{},\"max_reachable_irreversible\":{},\"idle_context_tokens\":{},\"passed\":{},\"nodes\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_count,
        r.total_irreversible_tools,
        r.max_reachable_irreversible,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, n) in r.nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"reachable_nodes\":{},\"max_class\":{},\"read_only\":{},\"idempotent_write\":{},\"state_mutating\":{},\"external_irreversible\":{}}}",
            n.node_id,
            n.reachable_nodes,
            json_str(n.max_class),
            n.read_only,
            n.idempotent_write,
            n.state_mutating,
            n.external_irreversible,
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
    fn side_effect_ranks_are_monotonic() {
        assert!(
            class_rank(SideEffectClass::ReadOnly) < class_rank(SideEffectClass::IdempotentWrite)
        );
        assert!(
            class_rank(SideEffectClass::IdempotentWrite)
                < class_rank(SideEffectClass::StateMutating)
        );
        assert!(
            class_rank(SideEffectClass::StateMutating)
                < class_rank(SideEffectClass::ExternalIrreversible)
        );
    }
}
