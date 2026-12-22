use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{
    EscapeAction, SideEffectClass, TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS,
};

const POLICY_MATRIX_USAGE: &str = "\
USAGE:
    taut policy-matrix <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --format <markdown|csv|json>   Output format (default: markdown)
    --json                         Shorthand for --format json
    -o, --out <FILE>               Write matrix output to FILE (default: stdout)
    -h, --help                     Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Markdown,
    Csv,
    Json,
}

#[derive(Debug, Clone)]
struct NodePolicyRow {
    skill: String,
    node_id: u32,
    is_entry: bool,
    shard_id: u32,
    shard_tokens: u16,
    tools: Vec<(String, String)>,
    max_side_effect_rank: u8,
    max_side_effect: String,
    register_reads: Vec<String>,
    register_writes: Vec<String>,
    escape_action: String,
    max_retries: u8,
    min_confidence: f32,
    targets: Vec<String>,
}

#[derive(Debug, Clone)]
struct PolicyMatrixReport {
    bundle_name: String,
    bundle_version: String,
    total_nodes: usize,
    total_tools: usize,
    max_shard_tokens: u16,
    max_tools_per_node: usize,
    highest_side_effect: String,
    side_effect_counts: BTreeMap<String, usize>,
    rows: Vec<NodePolicyRow>,
}

/// Executes `taut policy-matrix <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_policy_matrix(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(POLICY_MATRIX_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = OutputFormat::Markdown;
    let mut out_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = match val.to_ascii_lowercase().as_str() {
                    "markdown" | "md" => OutputFormat::Markdown,
                    "csv" => OutputFormat::Csv,
                    "json" => OutputFormat::Json,
                    _ => {
                        return Err(format!(
                            "invalid --format '{val}' (expected markdown, csv, or json)"
                        ));
                    }
                };
            }
            "--json" => {
                format = OutputFormat::Json;
            }
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut policy-matrix'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{path}' for 'taut policy-matrix'"
                    ));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut policy-matrix requires a <BUNDLE.taut> file path".to_string())?;
    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let report = build_policy_matrix(&bundle);
    let rendered = match format {
        OutputFormat::Markdown => render_markdown(&report),
        OutputFormat::Csv => render_csv(&report),
        OutputFormat::Json => render_json(&report),
    };

    if let Some(out) = out_path {
        fs::write(&out, format!("{rendered}\n"))
            .map_err(|err| format!("failed to write '{}': {err}", out.display()))?;
        Ok(format!(
            "taut policy-matrix: wrote {} ({} node row(s), {} tool(s), highest_side_effect={})",
            out.display(),
            report.rows.len(),
            report.total_tools,
            report.highest_side_effect
        ))
    } else {
        Ok(rendered)
    }
}

fn build_policy_matrix(bundle: &TautBundle) -> PolicyMatrixReport {
    let tools_by_id: BTreeMap<u32, &taut_format::ToolRecord> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t))
        .collect();

    let mut entry_nodes: BTreeSet<u32> = BTreeSet::new();
    entry_nodes.insert(bundle.entry_node_id());
    for vec_entry in bundle.vectors().entries() {
        entry_nodes.insert(vec_entry.target_node_id);
    }

    let skill_by_node = infer_node_skills(bundle, &tools_by_id);

    let mut side_effect_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut overall_max_rank = 0u8;
    for tool in bundle.tools().tools() {
        let label = side_effect_label(tool.side_effect_class);
        *side_effect_counts.entry(label.to_string()).or_insert(0) += 1;
        let rank = side_effect_rank(tool.side_effect_class);
        if rank > overall_max_rank {
            overall_max_rank = rank;
        }
    }

    let mut max_shard_tokens = 0u16;
    let mut max_tools_per_node = 0usize;
    let mut rows = Vec::with_capacity(bundle.graph().nodes().len());

    for node in bundle.graph().nodes() {
        let shard_tokens = bundle
            .shards()
            .get(node.shard_id)
            .map(|s| s.token_count)
            .unwrap_or(0);
        if shard_tokens > max_shard_tokens {
            max_shard_tokens = shard_tokens;
        }
        if node.tool_ids.len() > max_tools_per_node {
            max_tools_per_node = node.tool_ids.len();
        }

        let mut node_tools: Vec<(String, String)> = Vec::new();
        let mut node_max_rank = 0u8;
        for &tid in &node.tool_ids {
            if let Some(tool) = tools_by_id.get(&tid) {
                let se_label = side_effect_label(tool.side_effect_class);
                let rank = side_effect_rank(tool.side_effect_class);
                if rank > node_max_rank {
                    node_max_rank = rank;
                }
                node_tools.push((tool.name.clone(), se_label.to_string()));
            }
        }
        node_tools.sort();

        let mut reads = node.register_reads.clone();
        reads.sort();
        let mut writes = node.register_writes.clone();
        writes.sort();

        let mut targets: Vec<String> = node
            .transitions
            .iter()
            .map(|tr| match tr.target {
                TransitionTarget::Node(id) => format!("node#{id}"),
                TransitionTarget::Terminal => "terminal".to_string(),
                TransitionTarget::EscapeHatch => "escape_hatch".to_string(),
            })
            .collect();
        targets.sort();
        targets.dedup();

        let escape_action = match node.escape_policy.action {
            EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
            EscapeAction::Abort => "abort".to_string(),
            EscapeAction::FallbackNode(id) => format!("fallback_node#{id}"),
        };

        rows.push(NodePolicyRow {
            skill: skill_by_node
                .get(&node.node_id)
                .cloned()
                .unwrap_or_else(|| "default".to_string()),
            node_id: node.node_id,
            is_entry: entry_nodes.contains(&node.node_id),
            shard_id: node.shard_id,
            shard_tokens,
            tools: node_tools,
            max_side_effect_rank: node_max_rank,
            max_side_effect: rank_to_label(node_max_rank).to_string(),
            register_reads: reads,
            register_writes: writes,
            escape_action,
            max_retries: node.escape_policy.max_retries,
            min_confidence: node.escape_policy.min_confidence,
            targets,
        });
    }

    rows.sort_by(|a, b| {
        a.skill
            .cmp(&b.skill)
            .then_with(|| a.node_id.cmp(&b.node_id))
    });

    PolicyMatrixReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        total_nodes: rows.len(),
        total_tools: bundle.tools().tools().len(),
        max_shard_tokens,
        max_tools_per_node,
        highest_side_effect: rank_to_label(overall_max_rank).to_string(),
        side_effect_counts,
        rows,
    }
}

fn infer_node_skills(
    bundle: &TautBundle,
    tools_by_id: &BTreeMap<u32, &taut_format::ToolRecord>,
) -> BTreeMap<u32, String> {
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut direct_skill: BTreeMap<u32, String> = BTreeMap::new();

    for node in bundle.graph().nodes() {
        adj.entry(node.node_id).or_default();
        for &tid in &node.tool_ids {
            if let Some(tool) = tools_by_id.get(&tid) {
                if let Some((prefix, _)) = tool.name.split_once("::") {
                    direct_skill
                        .entry(node.node_id)
                        .or_insert_with(|| prefix.to_string());
                }
            }
        }
        for tr in &node.transitions {
            if let TransitionTarget::Node(dst) = tr.target {
                adj.entry(node.node_id).or_default().push(dst);
                adj.entry(dst).or_default().push(node.node_id);
            }
        }
        if let EscapeAction::FallbackNode(dst) = node.escape_policy.action {
            adj.entry(node.node_id).or_default().push(dst);
            adj.entry(dst).or_default().push(node.node_id);
        }
    }

    // Propagate skill namespaces across connected graph components
    let mut resolved = direct_skill.clone();
    let mut queue: VecDeque<u32> = direct_skill.keys().copied().collect();
    while let Some(curr) = queue.pop_front() {
        let Some(skill) = resolved.get(&curr).cloned() else {
            continue;
        };
        if let Some(neighbors) = adj.get(&curr) {
            for &next in neighbors {
                if let std::collections::btree_map::Entry::Vacant(e) = resolved.entry(next) {
                    e.insert(skill.clone());
                    queue.push_back(next);
                }
            }
        }
    }

    resolved
}

const fn side_effect_label(cls: SideEffectClass) -> &'static str {
    match cls {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

const fn side_effect_rank(cls: SideEffectClass) -> u8 {
    match cls {
        SideEffectClass::ReadOnly => 1,
        SideEffectClass::IdempotentWrite => 2,
        SideEffectClass::StateMutating => 3,
        SideEffectClass::ExternalIrreversible => 4,
    }
}

const fn rank_to_label(rank: u8) -> &'static str {
    match rank {
        1 => "read_only",
        2 => "idempotent_write",
        3 => "state_mutating",
        4 => "external_irreversible",
        _ => "none",
    }
}

fn render_markdown(report: &PolicyMatrixReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Taut Security & Policy Matrix: {} v{}",
        report.bundle_name, report.bundle_version
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- **Nodes**: {} | **Tools**: {} | **Max Shard Tokens**: {} | **Max Tools/Node**: {}",
        report.total_nodes, report.total_tools, report.max_shard_tokens, report.max_tools_per_node
    );
    let _ = writeln!(
        out,
        "- **Highest Side-Effect Class**: `{}` | **Idle Context Overhead**: `{} tokens` | **Routing LLM Tokens**: `0`",
        report.highest_side_effect, IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| Skill | Node | Entry | Shard Tokens | Scoped Tools | Max Side Effect | Register Reads | Register Writes | Escape Policy |"
    );
    let _ = writeln!(
        out,
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    );

    for row in &report.rows {
        let entry = if row.is_entry { "yes" } else { "no" };
        let tools_str = if row.tools.is_empty() {
            "—".to_string()
        } else {
            row.tools
                .iter()
                .map(|(n, se)| format!("`{n}` ({se})"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let reads_str = if row.register_reads.is_empty() {
            "—".to_string()
        } else {
            row.register_reads
                .iter()
                .map(|r| format!("`{r}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let writes_str = if row.register_writes.is_empty() {
            "—".to_string()
        } else {
            row.register_writes
                .iter()
                .map(|w| format!("`{w}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let escape_str = format!(
            "`{}` (retries={}, min_conf={:.2})",
            row.escape_action, row.max_retries, row.min_confidence
        );
        let _ = writeln!(
            out,
            "| `{}` | `#{}` | {} | {} | {} | `{}` | {} | {} | {} |",
            row.skill,
            row.node_id,
            entry,
            row.shard_tokens,
            tools_str,
            row.max_side_effect,
            reads_str,
            writes_str,
            escape_str
        );
    }

    out.trim_end_matches('\n').to_string()
}

fn render_csv(report: &PolicyMatrixReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "skill,node_id,is_entry,shard_id,shard_tokens,tools,max_side_effect,register_reads,register_writes,escape_action,max_retries,min_confidence"
    );
    for row in &report.rows {
        let tools_joined = row
            .tools
            .iter()
            .map(|(n, se)| format!("{n}:{se}"))
            .collect::<Vec<_>>()
            .join(";");
        let reads_joined = row.register_reads.join(";");
        let writes_joined = row.register_writes.join(";");
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{},{:.2}",
            csv_cell(&row.skill),
            row.node_id,
            row.is_entry,
            row.shard_id,
            row.shard_tokens,
            csv_cell(&tools_joined),
            csv_cell(&row.max_side_effect),
            csv_cell(&reads_joined),
            csv_cell(&writes_joined),
            csv_cell(&row.escape_action),
            row.max_retries,
            row.min_confidence,
        );
    }
    out.trim_end_matches('\n').to_string()
}

fn csv_cell(val: &str) -> String {
    if val.contains(',') || val.contains('"') || val.contains('\n') || val.contains('\r') {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

fn render_json(report: &PolicyMatrixReport) -> String {
    let mut out = String::new();
    out.push('{');
    let _ = write!(
        out,
        "\"bundle_name\":{},\"bundle_version\":{},\"idle_context_tokens\":{},\"routing_llm_tokens\":0,\"total_nodes\":{},\"total_tools\":{},\"max_shard_tokens\":{},\"max_tools_per_node\":{},\"highest_side_effect\":{},\"side_effect_counts\":{{",
        json_str(&report.bundle_name),
        json_str(&report.bundle_version),
        IDLE_CONTEXT_TOKENS,
        report.total_nodes,
        report.total_tools,
        report.max_shard_tokens,
        report.max_tools_per_node,
        json_str(&report.highest_side_effect),
    );
    for (idx, (k, v)) in report.side_effect_counts.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}:{v}", json_str(k));
    }
    out.push_str("},\"rows\":[");

    for (idx, row) in report.rows.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"skill\":{},\"node_id\":{},\"is_entry\":{},\"shard_id\":{},\"shard_tokens\":{},\"max_side_effect\":{},\"max_side_effect_rank\":{},\"tools\":[",
            json_str(&row.skill),
            row.node_id,
            row.is_entry,
            row.shard_id,
            row.shard_tokens,
            json_str(&row.max_side_effect),
            row.max_side_effect_rank,
        );
        for (tidx, (name, se)) in row.tools.iter().enumerate() {
            if tidx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"name\":{},\"side_effect\":{}}}",
                json_str(name),
                json_str(se)
            );
        }
        let _ = write!(
            out,
            "],\"register_reads\":{},\"register_writes\":{},\"escape_action\":{},\"max_retries\":{},\"min_confidence\":{:.4},\"targets\":{}}}",
            json_str_array(&row.register_reads),
            json_str_array(&row.register_writes),
            json_str(&row.escape_action),
            row.max_retries,
            row.min_confidence,
            json_str_array(&row.targets),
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

fn json_str_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(item));
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cell_escapes_commas_and_quotes() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn side_effect_ranks_are_strictly_ordered() {
        assert!(
            side_effect_rank(SideEffectClass::ReadOnly)
                < side_effect_rank(SideEffectClass::IdempotentWrite)
        );
        assert!(
            side_effect_rank(SideEffectClass::IdempotentWrite)
                < side_effect_rank(SideEffectClass::StateMutating)
        );
        assert!(
            side_effect_rank(SideEffectClass::StateMutating)
                < side_effect_rank(SideEffectClass::ExternalIrreversible)
        );
        assert_eq!(rank_to_label(0), "none");
        assert_eq!(rank_to_label(4), "external_irreversible");
    }
}
