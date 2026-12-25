use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{
    EscapeAction, SideEffectClass, TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS,
};

const NODE_INFO_USAGE: &str = "\
USAGE:
    taut node-info <BUNDLE.taut> --node <ID> [OPTIONS]

OPTIONS:
    --node <ID>                Graph node ID to inspect
    --json                     Emit deterministic JSON single-node report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct AttachedTool {
    tool_id: u32,
    name: String,
    side_effect: &'static str,
}

#[derive(Debug, Clone)]
struct NodeInfoReport {
    bundle_name: String,
    bundle_version: String,
    node_id: u32,
    shard_id: u32,
    shard_token_count: u16,
    shard_prompt: String,
    tools: Vec<AttachedTool>,
    register_reads: Vec<String>,
    register_writes: Vec<String>,
    incoming_nodes: Vec<u32>,
    outgoing_targets: Vec<String>,
    escape_max_retries: u8,
    escape_min_confidence: f32,
    escape_action: String,
    routing_vector_count: usize,
}

/// Executes `taut node-info <BUNDLE.taut> --node <ID> [OPTIONS]`.
pub fn cmd_node_info(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(NODE_INFO_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut node_id: Option<u32> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--node" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --node".to_string())?;
                let parsed = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --node '{val}'"))?;
                node_id = Some(parsed);
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut node-info'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut node-info'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut node-info requires a <BUNDLE.taut> path".to_string())?;
    let target_id = node_id.ok_or_else(|| "taut node-info requires --node <ID>".to_string())?;

    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = build_node_info(&bundle, target_id)?;
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn class_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn escape_label(action: EscapeAction) -> String {
    match action {
        EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
        EscapeAction::Abort => "abort".to_string(),
        EscapeAction::FallbackNode(id) => format!("fallback_node:{id}"),
    }
}

fn target_label(target: TransitionTarget) -> String {
    match target {
        TransitionTarget::Node(id) => format!("node:{id}"),
        TransitionTarget::Terminal => "terminal".to_string(),
        TransitionTarget::EscapeHatch => "escape_hatch".to_string(),
    }
}

fn build_node_info(bundle: &TautBundle, target_id: u32) -> Result<NodeInfoReport, String> {
    let node = bundle
        .graph()
        .nodes()
        .iter()
        .find(|n| n.node_id == target_id)
        .ok_or_else(|| format!("node {target_id} not found in bundle"))?;

    let shard = bundle
        .shards()
        .shards()
        .iter()
        .find(|s| s.shard_id == node.shard_id)
        .ok_or_else(|| format!("shard {} not found for node {target_id}", node.shard_id))?;

    let tool_map: BTreeMap<u32, (&str, SideEffectClass)> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, (t.name.as_str(), t.side_effect_class)))
        .collect();

    let tools = node
        .tool_ids
        .iter()
        .filter_map(|tid| {
            tool_map.get(tid).map(|&(name, cls)| AttachedTool {
                tool_id: *tid,
                name: name.to_string(),
                side_effect: class_label(cls),
            })
        })
        .collect();

    let mut incoming_nodes = Vec::new();
    for other in bundle.graph().nodes() {
        if other
            .transitions
            .iter()
            .any(|tr| tr.target == TransitionTarget::Node(target_id))
        {
            incoming_nodes.push(other.node_id);
        }
    }
    incoming_nodes.sort_unstable();
    incoming_nodes.dedup();

    let outgoing_targets = node
        .transitions
        .iter()
        .map(|tr| target_label(tr.target))
        .collect();

    let routing_vector_count = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|v| v.target_node_id == target_id)
        .count();

    Ok(NodeInfoReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        node_id: node.node_id,
        shard_id: shard.shard_id,
        shard_token_count: shard.token_count,
        shard_prompt: shard.prompt.clone(),
        tools,
        register_reads: node.register_reads.clone(),
        register_writes: node.register_writes.clone(),
        incoming_nodes,
        outgoing_targets,
        escape_max_retries: node.escape_policy.max_retries,
        escape_min_confidence: node.escape_policy.min_confidence,
        escape_action: escape_label(node.escape_policy.action),
        routing_vector_count,
    })
}

fn render_text(r: &NodeInfoReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut node-info: {} v{} | node={} | shard={} ({} tokens) | vectors={} | escape={} (retries={}, min_conf={:.2}) | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.node_id,
        r.shard_id,
        r.shard_token_count,
        r.routing_vector_count,
        r.escape_action,
        r.escape_max_retries,
        r.escape_min_confidence,
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(out, "  prompt: {}", r.shard_prompt);
    let _ = writeln!(out, "  tools ({}):", r.tools.len());
    for t in &r.tools {
        let _ = writeln!(out, "    - [{}] {} ({})", t.tool_id, t.name, t.side_effect);
    }
    let _ = writeln!(out, "  incoming: {:?}", r.incoming_nodes);
    let _ = writeln!(out, "  outgoing: {:?}", r.outgoing_targets);
    out.trim_end().to_string()
}

fn render_json(r: &NodeInfoReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"node_id\":{},\"shard_id\":{},\"shard_token_count\":{},\"shard_prompt\":{},\"routing_vector_count\":{},\"escape_max_retries\":{},\"escape_min_confidence\":{:.4},\"escape_action\":{},\"idle_context_tokens\":{},\"tools\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.node_id,
        r.shard_id,
        r.shard_token_count,
        json_str(&r.shard_prompt),
        r.routing_vector_count,
        r.escape_max_retries,
        r.escape_min_confidence,
        json_str(&r.escape_action),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, t) in r.tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"tool_id\":{},\"name\":{},\"side_effect\":{}}}",
            t.tool_id,
            json_str(&t.name),
            json_str(t.side_effect)
        );
    }
    out.push_str("],\"register_reads\":[");
    for (idx, reg) in r.register_reads.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(reg));
    }
    out.push_str("],\"register_writes\":[");
    for (idx, reg) in r.register_writes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(reg));
    }
    out.push_str("],\"incoming_nodes\":[");
    for (idx, nid) in r.incoming_nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{nid}");
    }
    out.push_str("],\"outgoing_targets\":[");
    for (idx, tgt) in r.outgoing_targets.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(tgt));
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
    fn escape_label_formats_variants() {
        assert_eq!(escape_label(EscapeAction::EscalateToLlm), "escalate_to_llm");
        assert_eq!(
            escape_label(EscapeAction::FallbackNode(7)),
            "fallback_node:7"
        );
    }
}
