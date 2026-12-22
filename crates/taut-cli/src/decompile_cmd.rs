use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{
    EscapeAction, SideEffectClass, TautBundle, TransitionCondition, TransitionTarget,
    IDLE_CONTEXT_TOKENS, SHARD_FLAG_MINIMAL_GUARD,
};

const DECOMPILE_USAGE: &str = "\
USAGE:
    taut decompile <BUNDLE.taut> -o <OUT_DIR> [OPTIONS]

OPTIONS:
    -o, --out <DIR>    Output directory for reconstructed .taut.toml skill manifests (required)
    --force            Overwrite existing .taut.toml files in the output directory
    --json             Emit machine-readable JSON decompilation report
    -h, --help         Print help information";

#[derive(Debug, Clone)]
struct DecompiledSkillSummary {
    skill: String,
    file: String,
    entry_node: String,
    node_count: usize,
    shard_count: usize,
    tool_count: usize,
    trigger_count: usize,
    bytes_written: usize,
}

#[derive(Debug, Clone)]
struct DecompileReport {
    bundle_name: String,
    bundle_version: String,
    out_dir: String,
    skills: Vec<DecompiledSkillSummary>,
}

/// Executes `taut decompile <BUNDLE.taut> -o <OUT_DIR> [OPTIONS]`.
pub fn cmd_decompile(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DECOMPILE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut force = false;
    let mut json_mode = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_dir = Some(PathBuf::from(val));
            }
            "--force" => {
                force = true;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut decompile'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{path}' for 'taut decompile'"
                    ));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut decompile requires a <BUNDLE.taut> file path".to_string())?;
    let odir = out_dir.ok_or_else(|| "taut decompile requires -o/--out <OUT_DIR>".to_string())?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let generated = decompile_bundle(&bundle)?;
    fs::create_dir_all(&odir).map_err(|err| {
        format!(
            "failed to create output directory '{}': {err}",
            odir.display()
        )
    })?;

    let mut summaries = Vec::with_capacity(generated.len());
    for (summary_stub, content) in generated {
        let filename = format!("{}.taut.toml", summary_stub.skill);
        let target = odir.join(&filename);
        if target.exists() && !force {
            return Err(format!(
                "refusing to overwrite existing '{}' (pass --force to overwrite)",
                target.display()
            ));
        }
        fs::write(&target, &content)
            .map_err(|err| format!("failed to write '{}': {err}", target.display()))?;
        summaries.push(DecompiledSkillSummary {
            file: target.display().to_string(),
            bytes_written: content.len(),
            ..summary_stub
        });
    }

    let report = DecompileReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        out_dir: odir.display().to_string(),
        skills: summaries,
    };

    if json_mode {
        Ok(render_json(&report))
    } else {
        Ok(render_human(&report))
    }
}

fn decompile_bundle(bundle: &TautBundle) -> Result<Vec<(DecompiledSkillSummary, String)>, String> {
    let tools_by_id: BTreeMap<u32, &taut_format::ToolRecord> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t))
        .collect();
    let shards_by_id: BTreeMap<u32, &taut_format::ShardRecord> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s))
        .collect();

    let node_skills = partition_nodes_by_skill(bundle, &tools_by_id);
    let mut nodes_by_skill: BTreeMap<String, Vec<&taut_format::GraphNode>> = BTreeMap::new();
    for node in bundle.graph().nodes() {
        let skill = node_skills
            .get(&node.node_id)
            .cloned()
            .unwrap_or_else(|| sanitize_ident(&bundle.metadata().bundle_name));
        nodes_by_skill.entry(skill).or_default().push(node);
    }

    let mut results = Vec::with_capacity(nodes_by_skill.len());
    for (skill_name, mut skill_nodes) in nodes_by_skill {
        skill_nodes.sort_by_key(|n| n.node_id);
        let node_id_set: BTreeSet<u32> = skill_nodes.iter().map(|n| n.node_id).collect();

        // Collect vectors targeting any node in this skill
        let mut skill_vectors: Vec<&taut_format::VectorEntry> = bundle
            .vectors()
            .entries()
            .iter()
            .filter(|v| node_id_set.contains(&v.target_node_id))
            .collect();
        skill_vectors.sort_by_key(|v| (v.target_node_id, v.priority, v.scope_node_id));

        let entry_node_num = skill_vectors
            .first()
            .map(|v| v.target_node_id)
            .or_else(|| {
                if node_id_set.contains(&bundle.entry_node_id()) {
                    Some(bundle.entry_node_id())
                } else {
                    skill_nodes.first().map(|n| n.node_id)
                }
            })
            .ok_or_else(|| format!("skill '{skill_name}' has no nodes"))?;
        let entry_node_str = format!("node_{entry_node_num}");

        let mut shard_ids = BTreeSet::new();
        let mut tool_ids = BTreeSet::new();
        for n in &skill_nodes {
            shard_ids.insert(n.shard_id);
            for &tid in &n.tool_ids {
                tool_ids.insert(tid);
            }
        }

        let mut toml = String::new();
        let _ = writeln!(
            toml,
            "# Reconstructed by `taut decompile` from bundle '{}' v{}",
            bundle.metadata().bundle_name,
            bundle.metadata().bundle_version
        );
        let _ = writeln!(
            toml,
            "# Note: raw trigger phrases are lossy under int8 quantization and were synthesized deterministically."
        );
        let _ = writeln!(toml);
        let _ = writeln!(toml, "[skill]");
        let _ = writeln!(toml, "name = {}", toml_quote(&skill_name));
        let _ = writeln!(
            toml,
            "version = {}",
            toml_quote(&bundle.metadata().bundle_version)
        );
        let _ = writeln!(toml, "entry_node = {}", toml_quote(&entry_node_str));

        let trigger_count = if skill_vectors.is_empty() {
            let prompt_hint = shards_by_id
                .get(&skill_nodes[0].shard_id)
                .map(|s| synthesize_phrase(&skill_name, entry_node_num, 0, &s.prompt))
                .unwrap_or_else(|| format!("run {skill_name} workflow node_{entry_node_num}"));
            let _ = writeln!(toml);
            let _ = writeln!(toml, "[[triggers]]");
            let _ = writeln!(toml, "phrase = {}", toml_quote(&prompt_hint));
            let _ = writeln!(toml, "target_node = {}", toml_quote(&entry_node_str));
            let _ = writeln!(toml, "min_confidence = 0.50");
            let _ = writeln!(toml, "priority = 10");
            1usize
        } else {
            for (v_idx, vec_entry) in skill_vectors.iter().enumerate() {
                let target_shard_prompt = skill_nodes
                    .iter()
                    .find(|n| n.node_id == vec_entry.target_node_id)
                    .and_then(|n| shards_by_id.get(&n.shard_id))
                    .map(|s| s.prompt.as_str())
                    .unwrap_or("");
                let phrase = synthesize_phrase(
                    &skill_name,
                    vec_entry.target_node_id,
                    v_idx,
                    target_shard_prompt,
                );
                let _ = writeln!(toml);
                let _ = writeln!(toml, "[[triggers]]");
                let _ = writeln!(toml, "phrase = {}", toml_quote(&phrase));
                let _ = writeln!(
                    toml,
                    "target_node = {}",
                    toml_quote(&format!("node_{}", vec_entry.target_node_id))
                );
                let _ = writeln!(toml, "min_confidence = {:.2}", vec_entry.min_confidence);
                let _ = writeln!(toml, "priority = {}", vec_entry.priority);
            }
            skill_vectors.len()
        };

        for &sid in &shard_ids {
            let shard = shards_by_id.get(&sid).ok_or_else(|| {
                format!("missing shard #{sid} referenced by skill '{skill_name}'")
            })?;
            let _ = writeln!(toml);
            let _ = writeln!(toml, "[[shards]]");
            let _ = writeln!(toml, "id = {}", toml_quote(&format!("shard_{sid}")));
            let _ = writeln!(toml, "tokens = {}", shard.token_count);
            if (shard.flags & SHARD_FLAG_MINIMAL_GUARD) != 0 {
                let _ = writeln!(toml, "minimal_guard = true");
            }
            let _ = writeln!(toml, "prompt = {}", toml_quote(&shard.prompt));
        }

        let mut bare_tool_names: BTreeMap<u32, String> = BTreeMap::new();
        for &tid in &tool_ids {
            let tool = tools_by_id
                .get(&tid)
                .ok_or_else(|| format!("missing tool #{tid} referenced by skill '{skill_name}'"))?;
            let bare = strip_skill_prefix(&tool.name, &skill_name);
            bare_tool_names.insert(tid, bare.clone());
            let schema_str = std::str::from_utf8(&tool.compact_schema)
                .map_err(|err| format!("tool '{}' schema is not UTF-8: {err}", tool.name))?;
            let _ = writeln!(toml);
            let _ = writeln!(toml, "[[tools]]");
            let _ = writeln!(toml, "name = {}", toml_quote(&bare));
            let _ = writeln!(
                toml,
                "side_effect = {}",
                toml_quote(side_effect_label(tool.side_effect_class))
            );
            let _ = writeln!(toml, "schema = {}", toml_quote(schema_str));
        }

        for node in &skill_nodes {
            let _ = writeln!(toml);
            let _ = writeln!(toml, "[[nodes]]");
            let _ = writeln!(
                toml,
                "id = {}",
                toml_quote(&format!("node_{}", node.node_id))
            );
            let _ = writeln!(
                toml,
                "shard = {}",
                toml_quote(&format!("shard_{}", node.shard_id))
            );
            let node_tool_names: Vec<String> = node
                .tool_ids
                .iter()
                .filter_map(|tid| bare_tool_names.get(tid).cloned())
                .collect();
            let _ = writeln!(toml, "tools = {}", toml_str_array(&node_tool_names));
            if !node.register_reads.is_empty() {
                let _ = writeln!(
                    toml,
                    "register_reads = {}",
                    toml_str_array(&node.register_reads)
                );
            }
            if !node.register_writes.is_empty() {
                let _ = writeln!(
                    toml,
                    "register_writes = {}",
                    toml_str_array(&node.register_writes)
                );
            }
            let _ = writeln!(toml, "max_retries = {}", node.escape_policy.max_retries);
            let _ = writeln!(
                toml,
                "min_confidence = {:.2}",
                node.escape_policy.min_confidence
            );
            let escape_str = match node.escape_policy.action {
                EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
                EscapeAction::Abort => "return_error".to_string(),
                EscapeAction::FallbackNode(id) => format!("fallback_node:node_{id}"),
            };
            let _ = writeln!(toml, "escape_action = {}", toml_quote(&escape_str));

            for tr in &node.transitions {
                let cond = match &tr.condition {
                    TransitionCondition::ToolSuccess => "tool_success".to_string(),
                    TransitionCondition::ToolFailure => "tool_failure".to_string(),
                    TransitionCondition::Always => "always".to_string(),
                    TransitionCondition::MatchOutput(pat) => format!("match_output:{pat}"),
                    TransitionCondition::ConfidenceBelow(t) => format!("confidence_below:{t:.2}"),
                };
                let target = match tr.target {
                    TransitionTarget::Node(id) => format!("node:node_{id}"),
                    TransitionTarget::Terminal => "terminal".to_string(),
                    TransitionTarget::EscapeHatch => "escape_hatch".to_string(),
                };
                let _ = writeln!(toml);
                let _ = writeln!(toml, "[[nodes.transitions]]");
                let _ = writeln!(toml, "priority = {}", tr.priority);
                let _ = writeln!(toml, "condition = {}", toml_quote(&cond));
                let _ = writeln!(toml, "target = {}", toml_quote(&target));
            }
        }

        results.push((
            DecompiledSkillSummary {
                skill: skill_name,
                file: String::new(),
                entry_node: entry_node_str,
                node_count: skill_nodes.len(),
                shard_count: shard_ids.len(),
                tool_count: tool_ids.len(),
                trigger_count,
                bytes_written: 0,
            },
            toml,
        ));
    }

    Ok(results)
}

fn partition_nodes_by_skill(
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
                        .or_insert_with(|| sanitize_ident(prefix));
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

fn strip_skill_prefix(tool_name: &str, skill_name: &str) -> String {
    if let Some((prefix, bare)) = tool_name.split_once("::") {
        if sanitize_ident(prefix) == skill_name {
            return bare.to_string();
        }
    }
    tool_name.to_string()
}

fn sanitize_ident(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "skill".to_string()
    } else {
        out
    }
}

fn synthesize_phrase(skill_name: &str, node_id: u32, variant: usize, prompt: &str) -> String {
    let words: Vec<&str> = prompt
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 3)
        .take(8)
        .collect();
    if words.is_empty() {
        format!("{skill_name} workflow target node_{node_id} variant_{variant}")
    } else if variant == 0 {
        format!("{skill_name} {}", words.join(" "))
    } else {
        format!("{skill_name} variant_{variant} {}", words.join(" "))
    }
}

const fn side_effect_label(cls: SideEffectClass) -> &'static str {
    match cls {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn toml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_str_array(items: &[String]) -> String {
    let inner = items
        .iter()
        .map(|s| toml_quote(s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

fn render_human(report: &DecompileReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Decompiled bundle '{}' v{} -> {} ({} skill manifest(s), idle_context_tokens={})",
        report.bundle_name,
        report.bundle_version,
        report.out_dir,
        report.skills.len(),
        IDLE_CONTEXT_TOKENS
    );
    for s in &report.skills {
        let _ = writeln!(
            out,
            "  - {} -> {} ({} bytes: {} node(s), {} shard(s), {} tool(s), {} trigger(s), entry={})",
            s.skill,
            s.file,
            s.bytes_written,
            s.node_count,
            s.shard_count,
            s.tool_count,
            s.trigger_count,
            s.entry_node
        );
    }
    out.trim_end_matches('\n').to_string()
}

fn render_json(report: &DecompileReport) -> String {
    let mut out = String::new();
    out.push('{');
    let _ = write!(
        out,
        "\"bundle_name\":{},\"bundle_version\":{},\"out_dir\":{},\"idle_context_tokens\":{},\"skill_count\":{},\"skills\":[",
        toml_quote(&report.bundle_name),
        toml_quote(&report.bundle_version),
        toml_quote(&report.out_dir),
        IDLE_CONTEXT_TOKENS,
        report.skills.len(),
    );
    for (idx, s) in report.skills.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"skill\":{},\"file\":{},\"entry_node\":{},\"node_count\":{},\"shard_count\":{},\"tool_count\":{},\"trigger_count\":{},\"bytes_written\":{}}}",
            toml_quote(&s.skill),
            toml_quote(&s.file),
            toml_quote(&s.entry_node),
            s.node_count,
            s.shard_count,
            s.tool_count,
            s.trigger_count,
            s.bytes_written,
        );
    }
    out.push_str("]}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_matching_skill_prefix_and_synthesizes_distinct_phrases() {
        assert_eq!(
            strip_skill_prefix("billing_refund::submit_refund", "billing_refund"),
            "submit_refund"
        );
        assert_eq!(
            strip_skill_prefix("other::tool", "billing_refund"),
            "other::tool"
        );

        let p0 = synthesize_phrase("incident_triage", 5, 0, "Fetch production cluster logs.");
        let p1 = synthesize_phrase("incident_triage", 5, 1, "Fetch production cluster logs.");
        assert_ne!(p0, p1);
        assert!(p0.contains("incident_triage"));
    }

    #[test]
    fn sanitizes_skill_identifiers_deterministically() {
        assert_eq!(sanitize_ident("Workspace Ops!"), "workspace_ops_");
        assert_eq!(sanitize_ident(""), "skill");
    }
}
