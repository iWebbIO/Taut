use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const DIFF_USAGE: &str = "\
USAGE:
    taut diff <OLD_BUNDLE> <NEW_BUNDLE> [--json]

OPTIONS:
    --json        Emit machine-readable JSON semantic diff
    -h, --help    Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardChange {
    pub shard_id: u32,
    pub old_tokens: u16,
    pub new_tokens: u16,
    pub token_delta: i32,
    pub prompt_changed: bool,
    pub kind_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolChange {
    pub name: String,
    pub old_side_effect: &'static str,
    pub new_side_effect: &'static str,
    pub old_schema_bytes: usize,
    pub new_schema_bytes: usize,
    pub schema_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeChange {
    pub node_id: u32,
    pub shard_changed: bool,
    pub tools_changed: bool,
    pub registers_changed: bool,
    pub transitions_changed: bool,
    pub escape_policy_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleDiff {
    pub old_name: String,
    pub new_name: String,
    pub old_version: String,
    pub new_version: String,
    pub old_compiler_version: String,
    pub new_compiler_version: String,
    pub old_entry_node_id: u32,
    pub new_entry_node_id: u32,
    pub old_vector_dim: u16,
    pub new_vector_dim: u16,
    pub skills_added: Vec<String>,
    pub skills_removed: Vec<String>,
    pub old_shard_count: usize,
    pub new_shard_count: usize,
    pub old_total_shard_tokens: usize,
    pub new_total_shard_tokens: usize,
    pub old_max_shard_tokens: u16,
    pub new_max_shard_tokens: u16,
    pub shards_added: Vec<u32>,
    pub shards_removed: Vec<u32>,
    pub shards_changed: Vec<ShardChange>,
    pub tools_added: Vec<String>,
    pub tools_removed: Vec<String>,
    pub tools_changed: Vec<ToolChange>,
    pub old_node_count: usize,
    pub new_node_count: usize,
    pub old_transition_count: usize,
    pub new_transition_count: usize,
    pub nodes_added: Vec<u32>,
    pub nodes_removed: Vec<u32>,
    pub nodes_changed: Vec<NodeChange>,
    pub old_vector_count: usize,
    pub new_vector_count: usize,
    pub old_root_vectors: usize,
    pub new_root_vectors: usize,
    pub old_scoped_vectors: usize,
    pub new_scoped_vectors: usize,
    pub has_changes: bool,
}

pub fn cmd_diff(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DIFF_USAGE.to_string());
    }

    let mut json_mode = false;
    let mut paths: Vec<PathBuf> = Vec::new();

    for arg in args {
        match arg.as_str() {
            "--json" => json_mode = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut diff'"));
            }
            positional => paths.push(PathBuf::from(positional)),
        }
    }

    if paths.len() != 2 {
        return Err(
            "taut diff requires exactly two bundle paths: <OLD_BUNDLE> <NEW_BUNDLE>. Run 'taut diff --help'."
                .to_string(),
        );
    }

    let old_bytes = fs::read(&paths[0])
        .map_err(|err| format!("failed to read old bundle '{}': {err}", paths[0].display()))?;
    let new_bytes = fs::read(&paths[1])
        .map_err(|err| format!("failed to read new bundle '{}': {err}", paths[1].display()))?;

    let old_bundle = TautBundle::decode(&old_bytes).map_err(|err| {
        format!(
            "failed to decode old bundle '{}': {err}",
            paths[0].display()
        )
    })?;
    let new_bundle = TautBundle::decode(&new_bytes).map_err(|err| {
        format!(
            "failed to decode new bundle '{}': {err}",
            paths[1].display()
        )
    })?;

    let diff = compute_diff(&old_bundle, &new_bundle);
    if json_mode {
        Ok(render_json(&diff))
    } else {
        Ok(render_human(&diff))
    }
}

pub fn compute_diff(old: &TautBundle, new: &TautBundle) -> BundleDiff {
    let old_meta = old.metadata();
    let new_meta = new.metadata();

    let old_skills: BTreeSet<&str> = old_meta.skill_names.iter().map(String::as_str).collect();
    let new_skills: BTreeSet<&str> = new_meta.skill_names.iter().map(String::as_str).collect();
    let skills_added: Vec<String> = new_skills
        .difference(&old_skills)
        .map(|s| (*s).to_string())
        .collect();
    let skills_removed: Vec<String> = old_skills
        .difference(&new_skills)
        .map(|s| (*s).to_string())
        .collect();

    // Shards keyed by shard_id
    let old_shards: BTreeMap<u32, _> = old
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s))
        .collect();
    let new_shards: BTreeMap<u32, _> = new
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s))
        .collect();

    let old_total_shard_tokens: usize = old
        .shards()
        .shards()
        .iter()
        .map(|s| usize::from(s.token_count))
        .sum();
    let new_total_shard_tokens: usize = new
        .shards()
        .shards()
        .iter()
        .map(|s| usize::from(s.token_count))
        .sum();
    let old_max_shard_tokens = old
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);
    let new_max_shard_tokens = new
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count)
        .max()
        .unwrap_or(0);

    let mut shards_added = Vec::new();
    let mut shards_removed = Vec::new();
    let mut shards_changed = Vec::new();

    for (&id, &new_s) in &new_shards {
        match old_shards.get(&id) {
            None => shards_added.push(id),
            Some(&old_s) => {
                let prompt_changed = old_s.prompt != new_s.prompt;
                let kind_changed = old_s.is_minimal_guard() != new_s.is_minimal_guard();
                if old_s.token_count != new_s.token_count || prompt_changed || kind_changed {
                    shards_changed.push(ShardChange {
                        shard_id: id,
                        old_tokens: old_s.token_count,
                        new_tokens: new_s.token_count,
                        token_delta: i32::from(new_s.token_count) - i32::from(old_s.token_count),
                        prompt_changed,
                        kind_changed,
                    });
                }
            }
        }
    }
    for &id in old_shards.keys() {
        if !new_shards.contains_key(&id) {
            shards_removed.push(id);
        }
    }

    // Tools keyed by name for semantic stability across ID remaps
    let old_tools: BTreeMap<&str, _> = old
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t))
        .collect();
    let new_tools: BTreeMap<&str, _> = new
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t))
        .collect();

    let mut tools_added = Vec::new();
    let mut tools_removed = Vec::new();
    let mut tools_changed = Vec::new();

    for (&name, &new_t) in &new_tools {
        match old_tools.get(name) {
            None => tools_added.push(name.to_string()),
            Some(&old_t) => {
                let schema_changed = old_t.compact_schema != new_t.compact_schema;
                if old_t.side_effect_class != new_t.side_effect_class || schema_changed {
                    tools_changed.push(ToolChange {
                        name: name.to_string(),
                        old_side_effect: side_effect_label(old_t.side_effect_class),
                        new_side_effect: side_effect_label(new_t.side_effect_class),
                        old_schema_bytes: old_t.compact_schema.len(),
                        new_schema_bytes: new_t.compact_schema.len(),
                        schema_changed,
                    });
                }
            }
        }
    }
    for &name in old_tools.keys() {
        if !new_tools.contains_key(name) {
            tools_removed.push(name.to_string());
        }
    }

    // State graph nodes keyed by node_id
    let old_nodes: BTreeMap<u32, _> = old.graph().nodes().iter().map(|n| (n.node_id, n)).collect();
    let new_nodes: BTreeMap<u32, _> = new.graph().nodes().iter().map(|n| (n.node_id, n)).collect();

    let old_transition_count: usize = old
        .graph()
        .nodes()
        .iter()
        .map(|n| n.transitions.len())
        .sum();
    let new_transition_count: usize = new
        .graph()
        .nodes()
        .iter()
        .map(|n| n.transitions.len())
        .sum();

    let mut nodes_added = Vec::new();
    let mut nodes_removed = Vec::new();
    let mut nodes_changed = Vec::new();

    for (&id, &new_n) in &new_nodes {
        match old_nodes.get(&id) {
            None => nodes_added.push(id),
            Some(&old_n) => {
                let shard_changed = old_n.shard_id != new_n.shard_id;
                let tools_changed = old_n.tool_ids != new_n.tool_ids;
                let registers_changed = old_n.register_reads != new_n.register_reads
                    || old_n.register_writes != new_n.register_writes;
                let transitions_changed = old_n.transitions != new_n.transitions;
                let escape_policy_changed = old_n.escape_policy != new_n.escape_policy;
                if shard_changed
                    || tools_changed
                    || registers_changed
                    || transitions_changed
                    || escape_policy_changed
                {
                    nodes_changed.push(NodeChange {
                        node_id: id,
                        shard_changed,
                        tools_changed,
                        registers_changed,
                        transitions_changed,
                        escape_policy_changed,
                    });
                }
            }
        }
    }
    for &id in old_nodes.keys() {
        if !new_nodes.contains_key(&id) {
            nodes_removed.push(id);
        }
    }

    // Routing vectors
    let old_vector_count = old.vectors().entries().len();
    let new_vector_count = new.vectors().entries().len();
    let old_root_vectors = old
        .vectors()
        .entries()
        .iter()
        .filter(|e| e.scope_node_id.is_none())
        .count();
    let new_root_vectors = new
        .vectors()
        .entries()
        .iter()
        .filter(|e| e.scope_node_id.is_none())
        .count();
    let old_scoped_vectors = old_vector_count - old_root_vectors;
    let new_scoped_vectors = new_vector_count - new_root_vectors;

    let has_changes = old_meta.bundle_name != new_meta.bundle_name
        || old_meta.bundle_version != new_meta.bundle_version
        || old_meta.compiler_version != new_meta.compiler_version
        || old.entry_node_id() != new.entry_node_id()
        || old.vectors().vector_dim() != new.vectors().vector_dim()
        || !skills_added.is_empty()
        || !skills_removed.is_empty()
        || !shards_added.is_empty()
        || !shards_removed.is_empty()
        || !shards_changed.is_empty()
        || !tools_added.is_empty()
        || !tools_removed.is_empty()
        || !tools_changed.is_empty()
        || !nodes_added.is_empty()
        || !nodes_removed.is_empty()
        || !nodes_changed.is_empty()
        || old.vectors().entries() != new.vectors().entries();

    BundleDiff {
        old_name: old_meta.bundle_name.clone(),
        new_name: new_meta.bundle_name.clone(),
        old_version: old_meta.bundle_version.clone(),
        new_version: new_meta.bundle_version.clone(),
        old_compiler_version: old_meta.compiler_version.clone(),
        new_compiler_version: new_meta.compiler_version.clone(),
        old_entry_node_id: old.entry_node_id(),
        new_entry_node_id: new.entry_node_id(),
        old_vector_dim: old.vectors().vector_dim(),
        new_vector_dim: new.vectors().vector_dim(),
        skills_added,
        skills_removed,
        old_shard_count: old_shards.len(),
        new_shard_count: new_shards.len(),
        old_total_shard_tokens,
        new_total_shard_tokens,
        old_max_shard_tokens,
        new_max_shard_tokens,
        shards_added,
        shards_removed,
        shards_changed,
        tools_added,
        tools_removed,
        tools_changed,
        old_node_count: old_nodes.len(),
        new_node_count: new_nodes.len(),
        old_transition_count,
        new_transition_count,
        nodes_added,
        nodes_removed,
        nodes_changed,
        old_vector_count,
        new_vector_count,
        old_root_vectors,
        new_root_vectors,
        old_scoped_vectors,
        new_scoped_vectors,
        has_changes,
    }
}

fn signed_delta(old: usize, new: usize) -> String {
    let diff = new as isize - old as isize;
    if diff > 0 {
        format!("+{diff}")
    } else {
        format!("{diff}")
    }
}

fn render_human(d: &BundleDiff) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "TAUT BUNDLE DIFF: {} (v{}) -> {} (v{})",
        d.old_name, d.old_version, d.new_name, d.new_version
    );
    let _ = writeln!(
        out,
        "Status: {} | Idle LLM context overhead: {} tokens",
        if d.has_changes {
            "CHANGED"
        } else {
            "IDENTICAL"
        },
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "Metadata & Envelope:");
    let _ = writeln!(
        out,
        "  compiler_version: {} -> {}",
        d.old_compiler_version, d.new_compiler_version
    );
    let _ = writeln!(
        out,
        "  entry_node_id:    N{} -> N{}",
        d.old_entry_node_id, d.new_entry_node_id
    );
    let _ = writeln!(
        out,
        "  vector_dim:       {}d -> {}d",
        d.old_vector_dim, d.new_vector_dim
    );
    if !d.skills_added.is_empty() {
        let _ = writeln!(out, "  + skills: {}", d.skills_added.join(", "));
    }
    if !d.skills_removed.is_empty() {
        let _ = writeln!(out, "  - skills: {}", d.skills_removed.join(", "));
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "Shards:");
    let _ = writeln!(
        out,
        "  count:        {} -> {} ({})",
        d.old_shard_count,
        d.new_shard_count,
        signed_delta(d.old_shard_count, d.new_shard_count)
    );
    let _ = writeln!(
        out,
        "  total_tokens: {} -> {} ({})",
        d.old_total_shard_tokens,
        d.new_total_shard_tokens,
        signed_delta(d.old_total_shard_tokens, d.new_total_shard_tokens)
    );
    let _ = writeln!(
        out,
        "  max_tokens:   {} -> {} ({})",
        d.old_max_shard_tokens,
        d.new_max_shard_tokens,
        signed_delta(
            usize::from(d.old_max_shard_tokens),
            usize::from(d.new_max_shard_tokens)
        )
    );
    for id in &d.shards_added {
        let _ = writeln!(out, "  + shard #{id}");
    }
    for id in &d.shards_removed {
        let _ = writeln!(out, "  - shard #{id}");
    }
    for sc in &d.shards_changed {
        let _ = writeln!(
            out,
            "  ~ shard #{}: {} -> {} tok ({:+}), prompt_changed={}, kind_changed={}",
            sc.shard_id,
            sc.old_tokens,
            sc.new_tokens,
            sc.token_delta,
            sc.prompt_changed,
            sc.kind_changed
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "Tools:");
    if d.tools_added.is_empty() && d.tools_removed.is_empty() && d.tools_changed.is_empty() {
        let _ = writeln!(out, "  (no tool changes)");
    } else {
        for name in &d.tools_added {
            let _ = writeln!(out, "  + tool {name}");
        }
        for name in &d.tools_removed {
            let _ = writeln!(out, "  - tool {name}");
        }
        for tc in &d.tools_changed {
            let _ = writeln!(
                out,
                "  ~ tool {}: side_effect={}->{}, schema_bytes={}->{} (changed={})",
                tc.name,
                tc.old_side_effect,
                tc.new_side_effect,
                tc.old_schema_bytes,
                tc.new_schema_bytes,
                tc.schema_changed
            );
        }
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "State Graph:");
    let _ = writeln!(
        out,
        "  nodes:       {} -> {} ({})",
        d.old_node_count,
        d.new_node_count,
        signed_delta(d.old_node_count, d.new_node_count)
    );
    let _ = writeln!(
        out,
        "  transitions: {} -> {} ({})",
        d.old_transition_count,
        d.new_transition_count,
        signed_delta(d.old_transition_count, d.new_transition_count)
    );
    for id in &d.nodes_added {
        let _ = writeln!(out, "  + node N{id}");
    }
    for id in &d.nodes_removed {
        let _ = writeln!(out, "  - node N{id}");
    }
    for nc in &d.nodes_changed {
        let _ = writeln!(
            out,
            "  ~ node N{}: shard={}, tools={}, registers={}, transitions={}, escape={}",
            nc.node_id,
            nc.shard_changed,
            nc.tools_changed,
            nc.registers_changed,
            nc.transitions_changed,
            nc.escape_policy_changed
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "Routing Vectors:");
    let _ = writeln!(
        out,
        "  total:  {} -> {} ({})",
        d.old_vector_count,
        d.new_vector_count,
        signed_delta(d.old_vector_count, d.new_vector_count)
    );
    let _ = writeln!(
        out,
        "  root:   {} -> {} ({})",
        d.old_root_vectors,
        d.new_root_vectors,
        signed_delta(d.old_root_vectors, d.new_root_vectors)
    );
    let _ = writeln!(
        out,
        "  scoped: {} -> {} ({})",
        d.old_scoped_vectors,
        d.new_scoped_vectors,
        signed_delta(d.old_scoped_vectors, d.new_scoped_vectors)
    );

    out.trim_end().to_string()
}

fn render_json(d: &BundleDiff) -> String {
    let skills_added = json_str_array(&d.skills_added);
    let skills_removed = json_str_array(&d.skills_removed);
    let shards_added = json_u32_array(&d.shards_added);
    let shards_removed = json_u32_array(&d.shards_removed);
    let shards_changed = d
        .shards_changed
        .iter()
        .map(|s| {
            format!(
                r#"{{"shard_id":{},"old_tokens":{},"new_tokens":{},"token_delta":{},"prompt_changed":{},"kind_changed":{}}}"#,
                s.shard_id,
                s.old_tokens,
                s.new_tokens,
                s.token_delta,
                s.prompt_changed,
                s.kind_changed
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let tools_added = json_str_array(&d.tools_added);
    let tools_removed = json_str_array(&d.tools_removed);
    let tools_changed = d
        .tools_changed
        .iter()
        .map(|t| {
            format!(
                r#"{{"name":"{}","old_side_effect":"{}","new_side_effect":"{}","old_schema_bytes":{},"new_schema_bytes":{},"schema_changed":{}}}"#,
                escape_json(&t.name),
                t.old_side_effect,
                t.new_side_effect,
                t.old_schema_bytes,
                t.new_schema_bytes,
                t.schema_changed
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let nodes_added = json_u32_array(&d.nodes_added);
    let nodes_removed = json_u32_array(&d.nodes_removed);
    let nodes_changed = d
        .nodes_changed
        .iter()
        .map(|n| {
            format!(
                r#"{{"node_id":{},"shard_changed":{},"tools_changed":{},"registers_changed":{},"transitions_changed":{},"escape_policy_changed":{}}}"#,
                n.node_id,
                n.shard_changed,
                n.tools_changed,
                n.registers_changed,
                n.transitions_changed,
                n.escape_policy_changed
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"{{"has_changes":{},"idle_context_tokens":{},"metadata":{{"old_name":"{}","new_name":"{}","old_version":"{}","new_version":"{}","old_compiler_version":"{}","new_compiler_version":"{}","old_entry_node_id":{},"new_entry_node_id":{},"old_vector_dim":{},"new_vector_dim":{},"skills_added":[{}],"skills_removed":[{}]}},"shards":{{"old_count":{},"new_count":{},"old_total_tokens":{},"new_total_tokens":{},"old_max_tokens":{},"new_max_tokens":{},"added":[{}],"removed":[{}],"changed":[{}]}},"tools":{{"added":[{}],"removed":[{}],"changed":[{}]}},"graph":{{"old_nodes":{},"new_nodes":{},"old_transitions":{},"new_transitions":{},"added":[{}],"removed":[{}],"changed":[{}]}},"vectors":{{"old_total":{},"new_total":{},"old_root":{},"new_root":{},"old_scoped":{},"new_scoped":{}}}}}"#,
        d.has_changes,
        IDLE_CONTEXT_TOKENS,
        escape_json(&d.old_name),
        escape_json(&d.new_name),
        escape_json(&d.old_version),
        escape_json(&d.new_version),
        escape_json(&d.old_compiler_version),
        escape_json(&d.new_compiler_version),
        d.old_entry_node_id,
        d.new_entry_node_id,
        d.old_vector_dim,
        d.new_vector_dim,
        skills_added,
        skills_removed,
        d.old_shard_count,
        d.new_shard_count,
        d.old_total_shard_tokens,
        d.new_total_shard_tokens,
        d.old_max_shard_tokens,
        d.new_max_shard_tokens,
        shards_added,
        shards_removed,
        shards_changed,
        tools_added,
        tools_removed,
        tools_changed,
        d.old_node_count,
        d.new_node_count,
        d.old_transition_count,
        d.new_transition_count,
        nodes_added,
        nodes_removed,
        nodes_changed,
        d.old_vector_count,
        d.new_vector_count,
        d.old_root_vectors,
        d.new_root_vectors,
        d.old_scoped_vectors,
        d.new_scoped_vectors,
    )
}

fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn json_str_array(items: &[String]) -> String {
    items
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect::<Vec<_>>()
        .join(",")
}

fn json_u32_array(items: &[u32]) -> String {
    items
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn escape_json(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_format::{
        BundleMetadata, EscapeAction, EscapePolicy, GraphNode, ShardRecord, ShardTable, StateGraph,
        ToolRecord, ToolRegistry, Transition, TransitionCondition, TransitionTarget, VectorEntry,
        VectorIndex,
    };

    fn make_bundle(version: &str, shard_tokens: u16, extra_tool: bool) -> TautBundle {
        let mut skills = vec!["ops_a".to_string()];
        if extra_tool {
            skills.push("ops_b".to_string());
        }
        let metadata =
            BundleMetadata::new("diff-test", version, "0.1.0", 0, skills).expect("metadata");
        let shards = ShardTable::new(vec![
            ShardRecord::standard(
                1,
                shard_tokens,
                "Inspect service metrics concisely using the scoped read tool and extract status.",
            )
            .expect("shard 1"),
            ShardRecord::minimal_guard(2, 6, "Minimal guard.").expect("shard 2"),
        ])
        .expect("shards");
        let mut tool_list = vec![ToolRecord::new(
            1,
            "ops::read_metrics",
            br#"{"type":"object"}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .expect("tool 1")];
        if extra_tool {
            tool_list.push(
                ToolRecord::new(
                    2,
                    "ops::restart_pod",
                    br#"{"type":"object","required":["pod"]}"#.to_vec(),
                    SideEffectClass::StateMutating,
                )
                .expect("tool 2"),
            );
        }
        let tools = ToolRegistry::new(tool_list).expect("tools");
        let mut vec_vals = vec![0_i8; 16];
        vec_vals[0] = 127;
        let vectors = VectorIndex::new(
            16,
            vec![VectorEntry::new(1, 1.0 / 127.0, 0.50, 10, vec_vals).expect("vec")],
        )
        .expect("vectors");
        let graph = StateGraph::new(vec![
            GraphNode {
                node_id: 1,
                shard_id: 1,
                tool_ids: if extra_tool { vec![1, 2] } else { vec![1] },
                register_reads: vec![],
                register_writes: vec!["status".to_string()],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::ToolSuccess,
                    target: TransitionTarget::Node(2),
                }],
                escape_policy: EscapePolicy::new(1, 0.60, EscapeAction::FallbackNode(2))
                    .expect("policy 1"),
            },
            GraphNode {
                node_id: 2,
                shard_id: 2,
                tool_ids: vec![],
                register_reads: vec!["status".to_string()],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(0, 0.50, EscapeAction::Abort).expect("policy 2"),
            },
        ])
        .expect("graph");

        TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
    }

    #[test]
    fn identical_bundles_report_no_changes() {
        let b = make_bundle("0.1.0", 36, false);
        let diff = compute_diff(&b, &b);
        assert!(!diff.has_changes);
        let human = render_human(&diff);
        assert!(human.contains("Status: IDENTICAL"));
        let json = render_json(&diff);
        assert!(json.contains(r#""has_changes":false"#));
    }

    #[test]
    fn changed_bundles_report_shard_tool_skill_and_node_deltas() {
        let old = make_bundle("0.1.0", 36, false);
        let new = make_bundle("0.2.0", 44, true);
        let diff = compute_diff(&old, &new);
        assert!(diff.has_changes);
        assert_eq!(diff.skills_added, vec!["ops_b".to_string()]);
        assert_eq!(diff.tools_added, vec!["ops::restart_pod".to_string()]);
        assert_eq!(diff.shards_changed.len(), 1);
        assert_eq!(diff.shards_changed[0].token_delta, 8);
        assert_eq!(diff.nodes_changed.len(), 1);
        assert!(diff.nodes_changed[0].tools_changed);

        let human = render_human(&diff);
        assert!(human.contains("Status: CHANGED"));
        assert!(human.contains("+ skills: ops_b"));
        assert!(human.contains("+ tool ops::restart_pod"));
        assert!(human.contains("~ shard #1: 36 -> 44 tok (+8)"));

        let json = render_json(&diff);
        assert!(json.contains(r#""has_changes":true"#));
        assert!(json.contains(r#""token_delta":8"#));
        assert!(json.contains(r#""ops::restart_pod""#));
    }
}
