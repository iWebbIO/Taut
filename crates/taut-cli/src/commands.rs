use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_compiler::{compile_sources, CompileOptions};
use taut_format::{
    BundleMetadata, EscapeAction, GraphNode, ShardRecord, ShardTable, SideEffectClass, StateGraph,
    TautBundle, ToolRecord, ToolRegistry, Transition, TransitionTarget, VectorEntry, VectorIndex,
    DEFAULT_COLLISION_THRESHOLD, FORMAT_VERSION_MAJOR, FORMAT_VERSION_MINOR, MAX_SHARD_TOKENS,
    MAX_TOOLS_PER_NODE,
};
use taut_router::{cosine_similarity_f32, local_routing_llm_tokens};
use taut_runtime::idle_context_overhead;

/// Trigger collision finding detected across two quantized routing vectors in the same scope.
#[derive(Debug, Clone, PartialEq)]
pub struct BundleVectorCollision {
    pub scope_node_id: Option<u32>,
    pub target_a: u32,
    pub target_b: u32,
    pub priority: u16,
    pub cosine_similarity: f32,
}

/// Summary of pairwise trigger-vector collision auditing on a decoded [`TautBundle`].
#[derive(Debug, Clone, PartialEq)]
pub struct CollisionAudit {
    pub threshold: f32,
    pub pairs_checked: usize,
    pub max_similarity: f32,
    pub collisions: Vec<BundleVectorCollision>,
}

/// Executes `taut compile <MANIFEST>... -o <OUTPUT.taut> [OPTIONS]`.
pub fn cmd_compile(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(compile_usage().to_string());
    }

    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut output_path: Option<PathBuf> = None;
    let mut bundle_name: Option<String> = None;
    let mut bundle_version = "0.1.0".to_string();
    let mut vector_dim: Option<u16> = None;
    let mut collision_threshold: Option<f32> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --output".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            "--name" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --name".to_string())?;
                bundle_name = Some(val.clone());
            }
            "--version" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --version".to_string())?;
                bundle_version = val.clone();
            }
            "--vector-dim" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --vector-dim".to_string())?;
                let parsed: u16 = val
                    .parse()
                    .map_err(|_| format!("invalid --vector-dim '{val}': expected u16"))?;
                vector_dim = Some(parsed);
            }
            "--collision-threshold" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --collision-threshold".to_string())?;
                let parsed = parse_threshold(val)?;
                collision_threshold = Some(parsed);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut compile'"));
            }
            path => inputs.push(PathBuf::from(path)),
        }
        i += 1;
    }

    if inputs.is_empty() {
        return Err("taut compile requires at least one .taut.toml manifest path".to_string());
    }
    let out_path =
        output_path.ok_or_else(|| "taut compile requires -o/--output <OUTPUT.taut>".to_string())?;

    let mut owned_sources = Vec::with_capacity(inputs.len());
    for path in &inputs {
        let content = fs::read_to_string(path)
            .map_err(|err| format!("failed to read manifest '{}': {err}", path.display()))?;
        owned_sources.push(content);
    }
    let source_refs: Vec<&str> = owned_sources.iter().map(String::as_str).collect();

    let resolved_name = bundle_name.unwrap_or_else(|| default_bundle_name(&out_path));
    let mut options = CompileOptions::new(resolved_name, bundle_version);
    if let Some(dim) = vector_dim {
        options.config.vector_dim = dim;
    }
    if let Some(thresh) = collision_threshold {
        options.config.collision_threshold = thresh;
    }

    let artifact = compile_sources(&source_refs, &options).map_err(|err| err.to_string())?;
    write_bundle_file(&out_path, &artifact.bytes)?;

    let summary = artifact.bundle.summary();
    Ok(format!(
        "Compiled {} manifest(s) -> {}\n  bundle: {} v{}\n  skills: {}\n  size: {} bytes\n  sections: {} shards (max {} tokens), {} tools (max {}/node), {} vectors (dim {}), {} nodes\n  overhead: {} idle tokens, {} routing tokens\n  collisions: 0 (threshold {:.2})",
        inputs.len(),
        out_path.display(),
        summary.bundle_name,
        summary.bundle_version,
        artifact.bundle.metadata().skill_names.join(", "),
        artifact.bytes.len(),
        summary.shard_count,
        summary.max_shard_tokens,
        summary.tool_count,
        summary.max_tools_per_node,
        summary.vector_count,
        summary.vector_dim,
        summary.node_count,
        idle_context_overhead(),
        local_routing_llm_tokens(),
        options.config.collision_threshold
    ))
}

/// Executes `taut merge <BUNDLE>... -o <OUTPUT.taut> [OPTIONS]`.
pub fn cmd_merge(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(merge_usage().to_string());
    }

    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut output_path: Option<PathBuf> = None;
    let mut bundle_name: Option<String> = None;
    let mut bundle_version = "0.1.0".to_string();
    let mut collision_threshold = DEFAULT_COLLISION_THRESHOLD;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --output".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            "--name" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --name".to_string())?;
                bundle_name = Some(val.clone());
            }
            "--version" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --version".to_string())?;
                bundle_version = val.clone();
            }
            "--collision-threshold" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --collision-threshold".to_string())?;
                collision_threshold = parse_threshold(val)?;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut merge'"));
            }
            path => inputs.push(PathBuf::from(path)),
        }
        i += 1;
    }

    if inputs.len() < 2 {
        return Err("taut merge requires at least two .taut bundle paths".to_string());
    }
    let out_path =
        output_path.ok_or_else(|| "taut merge requires -o/--output <OUTPUT.taut>".to_string())?;

    let mut bundles = Vec::with_capacity(inputs.len());
    for path in &inputs {
        let raw = fs::read(path)
            .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
        let bundle = TautBundle::decode(&raw)
            .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;
        bundles.push(bundle);
    }

    let resolved_name = bundle_name.unwrap_or_else(|| default_bundle_name(&out_path));
    let merged = merge_bundles(
        &bundles,
        &resolved_name,
        &bundle_version,
        collision_threshold,
    )?;
    let encoded = merged
        .encode()
        .map_err(|err| format!("failed to encode merged bundle: {err}"))?;
    write_bundle_file(&out_path, &encoded)?;

    let summary = merged.summary();
    Ok(format!(
        "Merged {} bundles -> {}\n  bundle: {} v{}\n  skills: {}\n  size: {} bytes\n  sections: {} shards (max {} tokens), {} tools (max {}/node), {} vectors (dim {}), {} nodes\n  collisions: 0 (threshold {:.2})",
        inputs.len(),
        out_path.display(),
        summary.bundle_name,
        summary.bundle_version,
        merged.metadata().skill_names.join(", "),
        encoded.len(),
        summary.shard_count,
        summary.max_shard_tokens,
        summary.tool_count,
        summary.max_tools_per_node,
        summary.vector_count,
        summary.vector_dim,
        summary.node_count,
        collision_threshold
    ))
}

/// Executes `taut inspect <BUNDLE.taut> [--collision-threshold <0..1>]`.
pub fn cmd_inspect(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(inspect_usage().to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut collision_threshold = DEFAULT_COLLISION_THRESHOLD;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--collision-threshold" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --collision-threshold".to_string())?;
                collision_threshold = parse_threshold(val)?;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut inspect'"));
            }
            path => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{path}' for 'taut inspect'"
                    ));
                }
                bundle_path = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut inspect requires a <BUNDLE.taut> file path".to_string())?;
    let raw = fs::read(&path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let audit = audit_vector_collisions(&bundle, collision_threshold)?;
    Ok(format_inspect_report(&path, raw.len(), &bundle, &audit))
}

/// Merges two or more validated [`TautBundle`] artifacts with deterministic ID remapping and
/// pairwise quantized trigger-vector collision detection.
pub fn merge_bundles(
    bundles: &[TautBundle],
    bundle_name: &str,
    bundle_version: &str,
    collision_threshold: f32,
) -> Result<TautBundle, String> {
    if bundles.len() < 2 {
        return Err("merge_bundles requires at least two input bundles".to_string());
    }

    let expected_dim = bundles[0].vectors().vector_dim();
    let mut skills = Vec::new();
    let mut seen_skills = BTreeSet::new();
    let mut seen_tool_names = BTreeSet::new();

    let mut all_shards = Vec::new();
    let mut all_tools = Vec::new();
    let mut all_vectors = Vec::new();
    let mut all_nodes = Vec::new();

    let mut next_shard_id = 1_u32;
    let mut next_tool_id = 1_u32;
    let mut next_node_id = 1_u32;
    let mut merged_entry_node_id: Option<u32> = None;

    for (bundle_idx, bundle) in bundles.iter().enumerate() {
        if bundle.vectors().vector_dim() != expected_dim {
            return Err(format!(
                "vector dimension mismatch in bundle #{bundle_idx} ('{}'): expected {expected_dim}, found {}",
                bundle.metadata().bundle_name,
                bundle.vectors().vector_dim()
            ));
        }

        for skill in &bundle.metadata().skill_names {
            if !seen_skills.insert(skill.clone()) {
                return Err(format!(
                    "duplicate skill '{skill}' across merged bundles (cannot merge duplicate skill names)"
                ));
            }
            skills.push(skill.clone());
        }

        let mut shard_map = BTreeMap::new();
        for shard in bundle.shards().shards() {
            let new_id = next_shard_id;
            next_shard_id = next_shard_id
                .checked_add(1)
                .ok_or_else(|| "shard_id overflow during bundle merge".to_string())?;
            shard_map.insert(shard.shard_id, new_id);
            all_shards.push(ShardRecord {
                shard_id: new_id,
                token_count: shard.token_count,
                flags: shard.flags,
                prompt: shard.prompt.clone(),
            });
        }

        let mut tool_map = BTreeMap::new();
        for tool in bundle.tools().tools() {
            if !seen_tool_names.insert(tool.name.clone()) {
                return Err(format!(
                    "duplicate tool name '{}' across merged bundles",
                    tool.name
                ));
            }
            let new_id = next_tool_id;
            next_tool_id = next_tool_id
                .checked_add(1)
                .ok_or_else(|| "tool_id overflow during bundle merge".to_string())?;
            tool_map.insert(tool.tool_id, new_id);
            all_tools.push(ToolRecord {
                tool_id: new_id,
                name: tool.name.clone(),
                compact_schema: tool.compact_schema.clone(),
                side_effect_class: tool.side_effect_class,
                flags: tool.flags,
            });
        }

        let mut node_map = BTreeMap::new();
        for node in bundle.graph().nodes() {
            let new_id = next_node_id;
            next_node_id = next_node_id
                .checked_add(1)
                .ok_or_else(|| "node_id overflow during bundle merge".to_string())?;
            node_map.insert(node.node_id, new_id);
        }

        if merged_entry_node_id.is_none() {
            merged_entry_node_id = node_map.get(&bundle.entry_node_id()).copied();
        }

        for node in bundle.graph().nodes() {
            let mapped_node_id = node_map[&node.node_id];
            let mapped_shard_id = shard_map[&node.shard_id];
            let mapped_tools: Vec<u32> = node.tool_ids.iter().map(|id| tool_map[id]).collect();
            let mapped_transitions: Vec<Transition> = node
                .transitions
                .iter()
                .map(|tr| Transition {
                    priority: tr.priority,
                    condition: tr.condition.clone(),
                    target: match tr.target {
                        TransitionTarget::Node(id) => TransitionTarget::Node(node_map[&id]),
                        TransitionTarget::Terminal => TransitionTarget::Terminal,
                        TransitionTarget::EscapeHatch => TransitionTarget::EscapeHatch,
                    },
                })
                .collect();
            let mut escape_policy = node.escape_policy;
            if let EscapeAction::FallbackNode(id) = escape_policy.action {
                escape_policy.action = EscapeAction::FallbackNode(node_map[&id]);
            }

            all_nodes.push(GraphNode {
                node_id: mapped_node_id,
                shard_id: mapped_shard_id,
                tool_ids: mapped_tools,
                register_reads: node.register_reads.clone(),
                register_writes: node.register_writes.clone(),
                transitions: mapped_transitions,
                escape_policy,
            });
        }

        for entry in bundle.vectors().entries() {
            let mapped_target = node_map[&entry.target_node_id];
            let mapped_scope = entry.scope_node_id.map(|id| node_map[&id]);
            let mapped_entry = match mapped_scope {
                Some(scope) => VectorEntry::scoped(
                    scope,
                    mapped_target,
                    entry.scale,
                    entry.min_confidence,
                    entry.priority,
                    entry.values.clone(),
                ),
                None => VectorEntry::new(
                    mapped_target,
                    entry.scale,
                    entry.min_confidence,
                    entry.priority,
                    entry.values.clone(),
                ),
            }
            .map_err(|err| format!("failed to remap routing vector: {err}"))?;
            all_vectors.push(mapped_entry);
        }
    }

    let metadata = BundleMetadata::new(
        bundle_name,
        bundle_version,
        env!("CARGO_PKG_VERSION"),
        0,
        skills,
    )
    .map_err(|err| format!("invalid merged metadata: {err}"))?;
    let shards = ShardTable::new(all_shards).map_err(|err| err.to_string())?;
    let tools = ToolRegistry::new(all_tools).map_err(|err| err.to_string())?;
    let vectors = VectorIndex::new(expected_dim, all_vectors).map_err(|err| err.to_string())?;
    let graph = StateGraph::new(all_nodes).map_err(|err| err.to_string())?;
    let entry_node_id =
        merged_entry_node_id.ok_or_else(|| "merged bundle has no nodes".to_string())?;

    let merged = TautBundle::new(metadata, entry_node_id, shards, tools, vectors, graph)
        .map_err(|err| format!("merged bundle failed validation: {err}"))?;

    let audit = audit_vector_collisions(&merged, collision_threshold)?;
    if !audit.collisions.is_empty() {
        let first = &audit.collisions[0];
        return Err(format!(
            "trigger vector collision detected across merged bundles: scope={:?}, node {} vs node {} (priority {}, cosine_similarity={:.4} > threshold {:.2}; {} collision(s) total)",
            first.scope_node_id,
            first.target_a,
            first.target_b,
            first.priority,
            first.cosine_similarity,
            audit.threshold,
            audit.collisions.len()
        ));
    }

    Ok(merged)
}

/// Audits pairwise cosine similarity across quantized routing vectors in the same scope with equal priority.
pub fn audit_vector_collisions(
    bundle: &TautBundle,
    threshold: f32,
) -> Result<CollisionAudit, String> {
    let entries = bundle.vectors().entries();
    let dequantized: Vec<Vec<f32>> = entries
        .iter()
        .map(|entry| {
            entry
                .values
                .iter()
                .map(|&v| f32::from(v) * entry.scale)
                .collect()
        })
        .collect();

    let mut pairs_checked = 0usize;
    let mut max_similarity = 0.0_f32;
    let mut collisions = Vec::new();

    for i in 0..entries.len() {
        for j in (i + 1)..entries.len() {
            let a = &entries[i];
            let b = &entries[j];
            if a.scope_node_id != b.scope_node_id
                || a.target_node_id == b.target_node_id
                || a.priority != b.priority
            {
                continue;
            }
            pairs_checked += 1;
            let sim = cosine_similarity_f32(&dequantized[i], &dequantized[j])
                .map_err(|err| format!("failed to compute vector similarity: {err}"))?;
            if sim > max_similarity {
                max_similarity = sim;
            }
            if sim > threshold {
                collisions.push(BundleVectorCollision {
                    scope_node_id: a.scope_node_id,
                    target_a: a.target_node_id,
                    target_b: b.target_node_id,
                    priority: a.priority,
                    cosine_similarity: sim,
                });
            }
        }
    }

    Ok(CollisionAudit {
        threshold,
        pairs_checked,
        max_similarity,
        collisions,
    })
}

fn format_inspect_report(
    path: &Path,
    file_size_bytes: usize,
    bundle: &TautBundle,
    audit: &CollisionAudit,
) -> String {
    let summary = bundle.summary();
    let meta = bundle.metadata();
    let shards = bundle.shards().shards();
    let tools = bundle.tools().tools();
    let vectors = bundle.vectors().entries();
    let nodes = bundle.graph().nodes();

    let min_shard_tokens = shards.iter().map(|s| s.token_count).min().unwrap_or(0);
    let total_shard_tokens: usize = shards.iter().map(|s| usize::from(s.token_count)).sum();
    let avg_shard_tokens = if shards.is_empty() {
        0.0
    } else {
        total_shard_tokens as f64 / shards.len() as f64
    };
    let minimal_guards = shards.iter().filter(|s| s.is_minimal_guard()).count();
    let total_transitions: usize = nodes.iter().map(|n| n.transitions.len()).sum();
    let root_vectors = vectors.iter().filter(|v| v.scope_node_id.is_none()).count();
    let scoped_vectors = vectors.len() - root_vectors;

    let mut out = String::new();
    let _ = writeln!(out, "TAUT BUNDLE INSPECTION: {}", path.display());
    let _ = writeln!(
        out,
        "  Format: v{}.{} | Integrity: VERIFIED (CRC32 + cross-section refs)",
        FORMAT_VERSION_MAJOR, FORMAT_VERSION_MINOR
    );
    let _ = writeln!(
        out,
        "  Bundle: {} v{} (compiler {})",
        meta.bundle_name, meta.bundle_version, meta.compiler_version
    );
    let _ = writeln!(
        out,
        "  Size: {} bytes | Skills ({}): {}",
        file_size_bytes,
        summary.skill_count,
        meta.skill_names.join(", ")
    );
    let _ = writeln!(
        out,
        "  Overhead: {} idle context tokens | {} local routing LLM tokens",
        summary.idle_context_tokens,
        local_routing_llm_tokens()
    );
    let _ = writeln!(
        out,
        "\nSHARDS ({} total, {} minimal guard, tokens min/avg/max = {}/{:.1}/{}, limit <= {})",
        summary.shard_count,
        minimal_guards,
        min_shard_tokens,
        avg_shard_tokens,
        summary.max_shard_tokens,
        MAX_SHARD_TOKENS
    );
    for shard in shards {
        let kind = if shard.is_minimal_guard() {
            "minimal_guard"
        } else {
            "standard"
        };
        let _ = writeln!(
            out,
            "  - shard #{}: {} tokens ({}, {} bytes)",
            shard.shard_id,
            shard.token_count,
            kind,
            shard.prompt.len()
        );
    }

    let _ = writeln!(
        out,
        "\nTOOLS ({} total, max {}/node, limit <= {})",
        summary.tool_count, summary.max_tools_per_node, MAX_TOOLS_PER_NODE
    );
    for tool in tools {
        let _ = writeln!(
            out,
            "  - tool #{}: {} [{}] ({} schema bytes)",
            tool.tool_id,
            tool.name,
            side_effect_label(tool.side_effect_class),
            tool.compact_schema.len()
        );
    }

    let _ = writeln!(
        out,
        "\nGRAPH & VECTORS ({} nodes, {} transitions, entry node #{}, {} vectors: {} root / {} scoped, dim {})",
        summary.node_count,
        total_transitions,
        summary.entry_node_id,
        summary.vector_count,
        root_vectors,
        scoped_vectors,
        summary.vector_dim
    );
    let _ = writeln!(
        out,
        "  Collision Audit (threshold {:.2}): {} ({} same-scope pairs checked, max cosine {:.4})",
        audit.threshold,
        if audit.collisions.is_empty() {
            "PASS (0 collisions)"
        } else {
            "COLLISIONS DETECTED"
        },
        audit.pairs_checked,
        audit.max_similarity
    );
    for c in &audit.collisions {
        let _ = writeln!(
            out,
            "    ! scope={:?} node #{} vs node #{} (priority {}, cosine {:.4})",
            c.scope_node_id, c.target_a, c.target_b, c.priority, c.cosine_similarity
        );
    }

    out.trim_end().to_string()
}

fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn parse_threshold(raw: &str) -> Result<f32, String> {
    let val: f32 = raw.parse().map_err(|_| {
        format!("invalid --collision-threshold '{raw}': expected float in 0.0..=1.0")
    })?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(format!(
            "invalid --collision-threshold '{raw}': must be finite and within 0.0..=1.0"
        ));
    }
    Ok(val)
}

fn default_bundle_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("taut-bundle")
        .to_string()
}

fn write_bundle_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create parent directory '{}': {err}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(path, bytes)
        .map_err(|err| format!("failed to write bundle '{}': {err}", path.display()))
}

fn compile_usage() -> &'static str {
    "\
USAGE:
    taut compile <MANIFEST>... -o <OUTPUT.taut> [OPTIONS]

OPTIONS:
    -o, --output <PATH>              Output .taut bundle file path (required)
    --name <NAME>                    Bundle name (defaults to output file stem)
    --version <VERSION>              Bundle version (default: 0.1.0)
    --vector-dim <DIM>               Quantized routing vector dimension (default: 128)
    --collision-threshold <FLOAT>    Cosine collision threshold in 0.0..=1.0 (default: 0.92)"
}

fn merge_usage() -> &'static str {
    "\
USAGE:
    taut merge <BUNDLE>... -o <OUTPUT.taut> [OPTIONS]

OPTIONS:
    -o, --output <PATH>              Output merged .taut bundle path (required)
    --name <NAME>                    Merged bundle name (defaults to output file stem)
    --version <VERSION>              Merged bundle version (default: 0.1.0)
    --collision-threshold <FLOAT>    Cosine collision threshold in 0.0..=1.0 (default: 0.92)"
}

fn inspect_usage() -> &'static str {
    "\
USAGE:
    taut inspect <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --collision-threshold <FLOAT>    Cosine collision threshold in 0.0..=1.0 (default: 0.92)"
}
