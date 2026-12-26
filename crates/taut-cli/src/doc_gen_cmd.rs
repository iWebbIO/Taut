use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{
    EscapeAction, SideEffectClass, TautBundle, TransitionTarget, IDLE_CONTEXT_TOKENS,
};

const DOC_GEN_USAGE: &str = "\
USAGE:
    taut doc-gen <BUNDLE.taut> [OPTIONS]

OPTIONS:
    -o, --output <FILE>        Write generated Markdown spec card to FILE instead of stdout
    -h, --help                 Print help information";

/// Executes `taut doc-gen <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_doc_gen(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DOC_GEN_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut output_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--output".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut doc-gen'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut doc-gen'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut doc-gen requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let markdown = render_spec_card(&bundle, raw.len());

    if let Some(out_path) = output_path {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!("failed to create directory '{}': {err}", parent.display())
                })?;
            }
        }
        fs::write(&out_path, &markdown)
            .map_err(|err| format!("failed to write '{}': {err}", out_path.display()))?;
        Ok(format!(
            "wrote Taut spec card ({} bytes) to {}",
            markdown.len(),
            out_path.display()
        ))
    } else {
        Ok(markdown)
    }
}

fn side_effect_label(c: SideEffectClass) -> &'static str {
    match c {
        SideEffectClass::ReadOnly => "ReadOnly",
        SideEffectClass::IdempotentWrite => "IdempotentWrite",
        SideEffectClass::StateMutating => "StateMutating",
        SideEffectClass::ExternalIrreversible => "ExternalIrreversible",
    }
}

fn escape_label(action: EscapeAction) -> String {
    match action {
        EscapeAction::EscalateToLlm => "EscalateToLlm".to_string(),
        EscapeAction::Abort => "Abort".to_string(),
        EscapeAction::FallbackNode(id) => format!("FallbackNode(node_{id})"),
    }
}

fn render_spec_card(bundle: &TautBundle, raw_bytes: usize) -> String {
    let sum = bundle.summary();
    let mut out = String::new();

    let _ = writeln!(out, "# {} v{}\n", sum.bundle_name, sum.bundle_version);
    let _ = writeln!(out, "## Bundle Overview\n");
    let _ = writeln!(out, "| Property | Value |");
    let _ = writeln!(out, "| --- | --- |");
    let _ = writeln!(out, "| Bundle Size | {} bytes |", raw_bytes);
    let _ = writeln!(
        out,
        "| Idle Context Overhead | {} tokens (invariant: {}) |",
        sum.idle_context_tokens, IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(out, "| Entry Node | `node_{}` |", sum.entry_node_id);
    let _ = writeln!(out, "| Graph Nodes | {} |", sum.node_count);
    let _ = writeln!(
        out,
        "| Prompt Shards | {} (max {} tokens) |",
        sum.shard_count, sum.max_shard_tokens
    );
    let _ = writeln!(
        out,
        "| Tools | {} (max {} per node) |",
        sum.tool_count, sum.max_tools_per_node
    );
    let _ = writeln!(
        out,
        "| Quantized Vectors | {} (dim={}) |\n",
        bundle.vectors().entries().len(),
        sum.vector_dim
    );

    let _ = writeln!(out, "## Prompt Shards\n");
    let _ = writeln!(out, "| Shard ID | Token Budget | Payload Bytes |");
    let _ = writeln!(out, "| --- | --- | --- |");
    for s in bundle.shards().shards() {
        let _ = writeln!(
            out,
            "| `shard_{}` | {} | {} |",
            s.shard_id,
            s.token_count,
            s.prompt.len()
        );
    }
    out.push('\n');

    let _ = writeln!(out, "## Tool Contracts\n");
    let _ = writeln!(out, "| Tool ID | Name | Side-Effect Class | Schema Bytes |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    for t in bundle.tools().tools() {
        let _ = writeln!(
            out,
            "| `tool_{}` | `{}` | {} | {} |",
            t.tool_id,
            t.name,
            side_effect_label(t.side_effect_class),
            t.compact_schema.len()
        );
    }
    out.push('\n');

    let _ = writeln!(out, "## State-Machine Nodes\n");
    let _ = writeln!(
        out,
        "| Node | Shard | Tools | Escape Policy | Transitions |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for n in bundle.graph().nodes() {
        let tools = if n.tool_ids.is_empty() {
            "none".to_string()
        } else {
            n.tool_ids
                .iter()
                .map(|id| format!("`tool_{id}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let transitions = if n.transitions.is_empty() {
            "terminal".to_string()
        } else {
            n.transitions
                .iter()
                .map(|tr| match tr.target {
                    TransitionTarget::Node(id) => format!("`node_{id}`"),
                    TransitionTarget::Terminal => "Terminal".to_string(),
                    TransitionTarget::EscapeHatch => "EscapeHatch".to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let ep = n.escape_policy;
        let _ = writeln!(
            out,
            "| `node_{}` | `shard_{}` | {} | retries={}, conf>={:.2}, {} | {} |",
            n.node_id,
            n.shard_id,
            tools,
            ep.max_retries,
            ep.min_confidence,
            escape_label(ep.action),
            transitions
        );
    }

    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_escape_action_labels() {
        assert_eq!(escape_label(EscapeAction::Abort), "Abort");
        assert_eq!(
            escape_label(EscapeAction::FallbackNode(7)),
            "FallbackNode(node_7)"
        );
    }
}
