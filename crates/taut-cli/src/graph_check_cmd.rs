use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{EscapeAction, GraphNode, TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS};
use taut_router::local_routing_llm_tokens;

const GRAPH_CHECK_USAGE: &str = "\
USAGE:
    taut graph-check <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --max-depth <UINT>   Fail if longest acyclic execution path exceeds N nodes
    --forbid-cycles      Treat any directed cycle in the state graph as a blocking error
    --strict             Treat warnings (unreachable nodes, cycles) as blocking errors
    --json               Emit deterministic JSON analysis report
    -h, --help           Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterDataflowIssue {
    pub node_id: u32,
    pub register: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCheckReport {
    pub passed: bool,
    pub bundle_name: String,
    pub bundle_version: String,
    pub total_nodes: usize,
    pub entry_nodes: Vec<u32>,
    pub reachable_nodes: usize,
    pub unreachable_nodes: Vec<u32>,
    pub non_terminating_nodes: Vec<u32>,
    pub cycles: Vec<Vec<u32>>,
    pub max_execution_depth: usize,
    pub max_depth_limit: Option<usize>,
    pub uninitialized_register_reads: Vec<RegisterDataflowIssue>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub idle_context_tokens: usize,
    pub local_routing_llm_tokens: usize,
}

/// Executes `taut graph-check <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_graph_check(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(GRAPH_CHECK_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut max_depth: Option<usize> = None;
    let mut forbid_cycles = false;
    let mut strict = false;
    let mut json_output = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--max-depth" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --max-depth".to_string())?;
                let parsed = val.parse::<usize>().map_err(|_| {
                    format!("invalid --max-depth '{val}' (expected positive integer)")
                })?;
                if parsed == 0 {
                    return Err("--max-depth must be >= 1".to_string());
                }
                max_depth = Some(parsed);
            }
            "--forbid-cycles" => forbid_cycles = true,
            "--strict" => strict = true,
            "--json" => json_output = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut graph-check'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected positional argument '{positional}' for 'taut graph-check'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let path = bundle_path.ok_or_else(|| {
        "missing <BUNDLE.taut> argument. Run 'taut graph-check --help'.".to_string()
    })?;
    let bytes =
        fs::read(&path).map_err(|e| format!("failed to read bundle '{}': {e}", path.display()))?;
    let bundle = TautBundle::decode(&bytes)
        .map_err(|e| format!("failed to decode bundle '{}': {e}", path.display()))?;

    let report = analyze_graph(&bundle, max_depth, forbid_cycles, strict);
    let rendered = if json_output {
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

/// Performs static reachability, termination, cycle, depth, and register dataflow analysis.
pub fn analyze_graph(
    bundle: &TautBundle,
    max_depth_limit: Option<usize>,
    forbid_cycles: bool,
    strict: bool,
) -> GraphCheckReport {
    let nodes_by_id: BTreeMap<u32, &GraphNode> = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| (n.node_id, n))
        .collect();

    // 1. Entry points: bundle entry node + all root routing vector targets
    let mut entry_set: BTreeSet<u32> = BTreeSet::new();
    entry_set.insert(bundle.entry_node_id());
    for vec_entry in bundle.vectors().entries() {
        if vec_entry.scope_node_id.is_none() {
            entry_set.insert(vec_entry.target_node_id);
        }
    }
    let entry_nodes: Vec<u32> = entry_set.iter().copied().collect();

    // Build adjacency lists (normal transitions + fallback escape edges)
    let mut outgoing: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut reverse_edges: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut direct_exit_nodes: BTreeSet<u32> = BTreeSet::new();

    for (&id, node) in &nodes_by_id {
        let mut nexts: BTreeSet<u32> = BTreeSet::new();
        let mut can_exit = false;

        for tr in &node.transitions {
            match tr.target {
                TransitionTarget::Node(target_id) => {
                    nexts.insert(target_id);
                }
                TransitionTarget::Terminal | TransitionTarget::EscapeHatch => {
                    can_exit = true;
                }
            }
        }
        match node.escape_policy.action {
            EscapeAction::EscalateToLlm | EscapeAction::Abort => {
                can_exit = true;
            }
            EscapeAction::FallbackNode(target_id) => {
                nexts.insert(target_id);
            }
        }

        if can_exit {
            direct_exit_nodes.insert(id);
        }

        let sorted_nexts: Vec<u32> = nexts.into_iter().collect();
        for &target in &sorted_nexts {
            reverse_edges.entry(target).or_default().push(id);
        }
        outgoing.insert(id, sorted_nexts);
    }

    // 2. Forward reachability from all entry points
    let mut reachable: BTreeSet<u32> = BTreeSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    for &entry in &entry_nodes {
        if nodes_by_id.contains_key(&entry) && reachable.insert(entry) {
            queue.push_back(entry);
        }
    }
    while let Some(curr) = queue.pop_front() {
        if let Some(nexts) = outgoing.get(&curr) {
            for &next in nexts {
                if nodes_by_id.contains_key(&next) && reachable.insert(next) {
                    queue.push_back(next);
                }
            }
        }
    }

    let unreachable_nodes: Vec<u32> = nodes_by_id
        .keys()
        .copied()
        .filter(|id| !reachable.contains(id))
        .collect();

    // 3. Reverse reachability from direct exit nodes (Terminal / EscapeHatch / EscalateToLlm / Abort)
    let mut can_terminate: BTreeSet<u32> = BTreeSet::new();
    let mut rev_queue: VecDeque<u32> = VecDeque::new();
    for &exit_id in &direct_exit_nodes {
        if can_terminate.insert(exit_id) {
            rev_queue.push_back(exit_id);
        }
    }
    while let Some(curr) = rev_queue.pop_front() {
        if let Some(preds) = reverse_edges.get(&curr) {
            for &pred in preds {
                if can_terminate.insert(pred) {
                    rev_queue.push_back(pred);
                }
            }
        }
    }

    let non_terminating_nodes: Vec<u32> = reachable
        .iter()
        .copied()
        .filter(|id| !can_terminate.contains(id))
        .collect();

    // 4. Directed cycle detection across reachable subgraph
    let cycles = detect_cycles(&entry_nodes, &outgoing);

    // 5. Longest simple (acyclic) execution path depth from any entry node
    let mut max_execution_depth = 0usize;
    for &entry in &entry_nodes {
        if nodes_by_id.contains_key(&entry) {
            let mut visited = BTreeSet::new();
            let depth = longest_simple_path(entry, &outgoing, &mut visited);
            if depth > max_execution_depth {
                max_execution_depth = depth;
            }
        }
    }

    // 6. Register read-before-write dataflow audit
    let uninitialized_register_reads =
        audit_register_dataflow(&entry_nodes, &nodes_by_id, &outgoing);

    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for &node_id in &non_terminating_nodes {
        errors.push(format!(
            "reachable node {node_id} cannot reach any terminal or escape exit"
        ));
    }
    for issue in &uninitialized_register_reads {
        errors.push(format!(
            "node {} reads register '{}' before any predecessor writes it",
            issue.node_id, issue.register
        ));
    }
    if let Some(limit) = max_depth_limit {
        if max_execution_depth > limit {
            errors.push(format!(
                "max execution depth {max_execution_depth} exceeds --max-depth {limit}"
            ));
        }
    }

    for &node_id in &unreachable_nodes {
        let msg = format!("node {node_id} is unreachable from any entry or root routing target");
        if strict {
            errors.push(msg);
        } else {
            warnings.push(msg);
        }
    }

    for cycle in &cycles {
        let path_str: Vec<String> = cycle.iter().map(u32::to_string).collect();
        let msg = format!("directed cycle detected: {}", path_str.join(" -> "));
        if forbid_cycles || strict {
            errors.push(msg);
        } else {
            warnings.push(msg);
        }
    }

    let passed = errors.is_empty();

    GraphCheckReport {
        passed,
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: nodes_by_id.len(),
        entry_nodes,
        reachable_nodes: reachable.len(),
        unreachable_nodes,
        non_terminating_nodes,
        cycles,
        max_execution_depth,
        max_depth_limit,
        uninitialized_register_reads,
        errors,
        warnings,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        local_routing_llm_tokens: local_routing_llm_tokens(),
    }
}

fn detect_cycles(entry_nodes: &[u32], outgoing: &BTreeMap<u32, Vec<u32>>) -> Vec<Vec<u32>> {
    let mut found: BTreeSet<Vec<u32>> = BTreeSet::new();
    let mut stack: Vec<u32> = Vec::new();
    let mut on_stack: BTreeSet<u32> = BTreeSet::new();
    let mut fully_explored: BTreeSet<u32> = BTreeSet::new();

    fn dfs(
        node: u32,
        outgoing: &BTreeMap<u32, Vec<u32>>,
        stack: &mut Vec<u32>,
        on_stack: &mut BTreeSet<u32>,
        fully_explored: &mut BTreeSet<u32>,
        found: &mut BTreeSet<Vec<u32>>,
    ) {
        stack.push(node);
        on_stack.insert(node);

        if let Some(nexts) = outgoing.get(&node) {
            for &next in nexts {
                if on_stack.contains(&next) {
                    if let Some(pos) = stack.iter().position(|&n| n == next) {
                        let mut cycle = stack[pos..].to_vec();
                        if let Some((min_idx, _)) =
                            cycle.iter().enumerate().min_by_key(|&(_, &v)| v)
                        {
                            cycle.rotate_left(min_idx);
                        }
                        found.insert(cycle);
                    }
                } else if !fully_explored.contains(&next) {
                    dfs(next, outgoing, stack, on_stack, fully_explored, found);
                }
            }
        }

        stack.pop();
        on_stack.remove(&node);
        fully_explored.insert(node);
    }

    for &entry in entry_nodes {
        if !fully_explored.contains(&entry) {
            dfs(
                entry,
                outgoing,
                &mut stack,
                &mut on_stack,
                &mut fully_explored,
                &mut found,
            );
        }
    }

    found.into_iter().collect()
}

fn longest_simple_path(
    node: u32,
    outgoing: &BTreeMap<u32, Vec<u32>>,
    visited: &mut BTreeSet<u32>,
) -> usize {
    if !visited.insert(node) {
        return 0;
    }
    let mut best_child = 0usize;
    if let Some(nexts) = outgoing.get(&node) {
        for &next in nexts {
            if !visited.contains(&next) {
                let d = longest_simple_path(next, outgoing, visited);
                if d > best_child {
                    best_child = d;
                }
            }
        }
    }
    visited.remove(&node);
    1 + best_child
}

fn audit_register_dataflow(
    entry_nodes: &[u32],
    nodes_by_id: &BTreeMap<u32, &GraphNode>,
    outgoing: &BTreeMap<u32, Vec<u32>>,
) -> Vec<RegisterDataflowIssue> {
    // Forward may-written dataflow analysis: compute registers that may be written
    // prior to entering each reachable node.
    let mut in_written: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    let mut worklist: VecDeque<u32> = VecDeque::new();

    for &entry in entry_nodes {
        if nodes_by_id.contains_key(&entry) {
            in_written.entry(entry).or_default();
            worklist.push_back(entry);
        }
    }

    while let Some(curr) = worklist.pop_front() {
        let Some(node) = nodes_by_id.get(&curr) else {
            continue;
        };
        let mut out_set = in_written.get(&curr).cloned().unwrap_or_default();
        for reg in &node.register_writes {
            out_set.insert(reg.clone());
        }

        if let Some(nexts) = outgoing.get(&curr) {
            for &next in nexts {
                let entry = in_written.entry(next).or_default();
                let before = entry.len();
                for reg in &out_set {
                    entry.insert(reg.clone());
                }
                if entry.len() > before || !in_written.contains_key(&next) {
                    worklist.push_back(next);
                }
            }
        }
    }

    let mut issues: Vec<RegisterDataflowIssue> = Vec::new();
    for (&node_id, available) in &in_written {
        if let Some(node) = nodes_by_id.get(&node_id) {
            for reg in &node.register_reads {
                if !available.contains(reg) {
                    issues.push(RegisterDataflowIssue {
                        node_id,
                        register: reg.clone(),
                    });
                }
            }
        }
    }
    issues.sort_by(|a, b| {
        a.node_id
            .cmp(&b.node_id)
            .then_with(|| a.register.cmp(&b.register))
    });
    issues
}

fn render_text(report: &GraphCheckReport) -> String {
    let mut out = String::new();
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "Graph Check: {verdict} ({} v{}, {} error(s), {} warning(s))",
        report.bundle_name,
        report.bundle_version,
        report.errors.len(),
        report.warnings.len()
    );
    let _ = writeln!(
        out,
        "  nodes: {}/{} reachable, entries: [{}], max_depth: {}, cycles: {}",
        report.reachable_nodes,
        report.total_nodes,
        format_u32_list(&report.entry_nodes),
        report.max_execution_depth,
        report.cycles.len()
    );
    let _ = writeln!(
        out,
        "  overhead: {} idle tokens, {} routing tokens",
        report.idle_context_tokens, report.local_routing_llm_tokens
    );
    if !report.errors.is_empty() {
        let _ = writeln!(out, "Errors:");
        for err in &report.errors {
            let _ = writeln!(out, "  - {err}");
        }
    }
    if !report.warnings.is_empty() {
        let _ = writeln!(out, "Warnings:");
        for warn in &report.warnings {
            let _ = writeln!(out, "  - {warn}");
        }
    }
    out.trim_end().to_string()
}

fn render_json(report: &GraphCheckReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"passed\": {},", report.passed);
    let _ = writeln!(
        out,
        "  \"bundle_name\": \"{}\",",
        json_escape(&report.bundle_name)
    );
    let _ = writeln!(
        out,
        "  \"bundle_version\": \"{}\",",
        json_escape(&report.bundle_version)
    );
    let _ = writeln!(out, "  \"total_nodes\": {},", report.total_nodes);
    let _ = writeln!(out, "  \"reachable_nodes\": {},", report.reachable_nodes);
    let _ = writeln!(
        out,
        "  \"entry_nodes\": [{}],",
        format_u32_list(&report.entry_nodes)
    );
    let _ = writeln!(
        out,
        "  \"unreachable_nodes\": [{}],",
        format_u32_list(&report.unreachable_nodes)
    );
    let _ = writeln!(
        out,
        "  \"non_terminating_nodes\": [{}],",
        format_u32_list(&report.non_terminating_nodes)
    );
    let _ = writeln!(
        out,
        "  \"max_execution_depth\": {},",
        report.max_execution_depth
    );
    match report.max_depth_limit {
        Some(limit) => {
            let _ = writeln!(out, "  \"max_depth_limit\": {limit},");
        }
        None => {
            let _ = writeln!(out, "  \"max_depth_limit\": null,");
        }
    }
    let _ = writeln!(
        out,
        "  \"idle_context_tokens\": {},",
        report.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "  \"local_routing_llm_tokens\": {},",
        report.local_routing_llm_tokens
    );

    let _ = write!(out, "  \"cycles\": [");
    for (idx, cycle) in report.cycles.iter().enumerate() {
        if idx > 0 {
            let _ = write!(out, ", ");
        }
        let _ = write!(out, "[{}]", format_u32_list(cycle));
    }
    let _ = writeln!(out, "],");

    let _ = writeln!(out, "  \"uninitialized_register_reads\": [");
    for (idx, issue) in report.uninitialized_register_reads.iter().enumerate() {
        let trailing = if idx + 1 < report.uninitialized_register_reads.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"node_id\": {}, \"register\": \"{}\"}}{trailing}",
            issue.node_id,
            json_escape(&issue.register)
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"errors\": [");
    for (idx, err) in report.errors.iter().enumerate() {
        let trailing = if idx + 1 < report.errors.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(out, "    \"{}\"{trailing}", json_escape(err));
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"warnings\": [");
    for (idx, warn) in report.warnings.iter().enumerate() {
        let trailing = if idx + 1 < report.warnings.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(out, "    \"{}\"{trailing}", json_escape(warn));
    }
    let _ = writeln!(out, "  ]");
    let _ = write!(out, "}}");
    out
}

fn format_u32_list(values: &[u32]) -> String {
    let mut out = String::new();
    for (idx, v) in values.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{v}");
    }
    out
}

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_check_help_prints_usage() {
        let out = cmd_graph_check(&["--help".to_string()]).expect("help should succeed");
        assert!(out.contains("taut graph-check"));
        assert!(out.contains("--max-depth"));
        assert!(out.contains("--forbid-cycles"));
    }

    #[test]
    fn graph_check_rejects_zero_max_depth() {
        let err = cmd_graph_check(&[
            "bundle.taut".to_string(),
            "--max-depth".to_string(),
            "0".to_string(),
        ])
        .expect_err("zero max-depth must fail");
        assert!(err.contains("--max-depth must be >= 1"));
    }

    #[test]
    fn detect_cycles_finds_canonical_cycle() {
        let mut outgoing = BTreeMap::new();
        outgoing.insert(1, vec![2]);
        outgoing.insert(2, vec![3]);
        outgoing.insert(3, vec![1]);
        let cycles = detect_cycles(&[1], &outgoing);
        assert_eq!(cycles, vec![vec![1, 2, 3]]);
    }
}
