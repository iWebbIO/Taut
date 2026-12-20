use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{
    EscapeAction, SideEffectClass, TautBundle, TransitionCondition, TransitionTarget,
    IDLE_CONTEXT_TOKENS, MAX_TOOLS_PER_NODE,
};

const DUMP_USAGE: &str = "\
USAGE:
    taut dump <BUNDLE> [--format <markdown|mermaid|dot|json>] [--out <FILE>]

OPTIONS:
    --format <FMT>   Output format: markdown (default), mermaid, dot, or json
    -o, --out <FILE> Write disassembled output to FILE instead of stdout
    -h, --help       Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpFormat {
    Markdown,
    Mermaid,
    Dot,
    Json,
}

impl DumpFormat {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.to_ascii_lowercase().as_str() {
            "markdown" | "md" => Ok(Self::Markdown),
            "mermaid" | "mmd" => Ok(Self::Mermaid),
            "dot" | "graphviz" => Ok(Self::Dot),
            "json" => Ok(Self::Json),
            other => Err(format!(
                "unsupported dump format '{other}'. Expected one of: markdown, mermaid, dot, json"
            )),
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Mermaid => "mermaid",
            Self::Dot => "dot",
            Self::Json => "json",
        }
    }
}

pub fn cmd_dump(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(DUMP_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut format = DumpFormat::Markdown;
    let mut out_path: Option<PathBuf> = None;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--format" | "-f" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --format".to_string())?;
                format = DumpFormat::parse(value)?;
            }
            "--out" | "-o" => {
                idx += 1;
                let value = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = Some(PathBuf::from(value));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut dump'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra positional argument '{positional}' for 'taut dump'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let path = bundle_path
        .ok_or_else(|| "missing required <BUNDLE> path. Run 'taut dump --help'.".to_string())?;
    let bytes = fs::read(&path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&bytes)
        .map_err(|err| format!("failed to decode bundle '{}': {err}", path.display()))?;

    let rendered = render_dump(&bundle, format);

    if let Some(dest) = out_path {
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create parent directory '{}': {err}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&dest, rendered.as_bytes())
            .map_err(|err| format!("failed to write dump to '{}': {err}", dest.display()))?;
        Ok(format!(
            "wrote {} dump ({} bytes) to {}",
            format.as_str(),
            rendered.len(),
            dest.display()
        ))
    } else {
        Ok(rendered)
    }
}

pub fn render_dump(bundle: &TautBundle, format: DumpFormat) -> String {
    match format {
        DumpFormat::Markdown => render_markdown(bundle),
        DumpFormat::Mermaid => render_mermaid(bundle),
        DumpFormat::Dot => render_dot(bundle),
        DumpFormat::Json => render_json(bundle),
    }
}

fn side_effect_label(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn condition_label(cond: &TransitionCondition) -> String {
    match cond {
        TransitionCondition::ToolSuccess => "tool_success".to_string(),
        TransitionCondition::ToolFailure => "tool_failure".to_string(),
        TransitionCondition::MatchOutput(pattern) => format!("match:{pattern}"),
        TransitionCondition::ConfidenceBelow(thresh) => format!("conf<{thresh:.2}"),
        TransitionCondition::Always => "always".to_string(),
    }
}

fn escape_action_label(action: EscapeAction) -> String {
    match action {
        EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
        EscapeAction::Abort => "abort".to_string(),
        EscapeAction::FallbackNode(id) => format!("fallback_node:{id}"),
    }
}

fn tool_node_bindings(bundle: &TautBundle) -> BTreeMap<u32, Vec<u32>> {
    let mut bindings: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for tool in bundle.tools().tools() {
        bindings.entry(tool.tool_id).or_default();
    }
    for node in bundle.graph().nodes() {
        for &tool_id in &node.tool_ids {
            bindings.entry(tool_id).or_default().push(node.node_id);
        }
    }
    bindings
}

fn render_mermaid(bundle: &TautBundle) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "flowchart TD");
    let _ = writeln!(out, "    START((Start)) --> N{}", bundle.entry_node_id());

    let mut has_terminal = false;
    let mut has_escape = false;
    let mut has_abort = false;

    for node in bundle.graph().nodes() {
        let shard_tokens = bundle
            .shards()
            .get(node.shard_id)
            .map_or(0, |s| s.token_count);
        let label = format!(
            "Node {} | shard {} ({} tok) | tools {}/{}",
            node.node_id,
            node.shard_id,
            shard_tokens,
            node.tool_ids.len(),
            MAX_TOOLS_PER_NODE
        );
        let _ = writeln!(out, "    N{}[\"{}\"]", node.node_id, escape_mermaid(&label));
    }

    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            let edge_label = format!("p{}: {}", tr.priority, condition_label(&tr.condition));
            let target_id = match tr.target {
                TransitionTarget::Node(id) => format!("N{id}"),
                TransitionTarget::Terminal => {
                    has_terminal = true;
                    "TERMINAL".to_string()
                }
                TransitionTarget::EscapeHatch => {
                    has_escape = true;
                    "ESCAPE".to_string()
                }
            };
            let _ = writeln!(
                out,
                "    N{} -->|\"{}\"| {}",
                node.node_id,
                escape_mermaid(&edge_label),
                target_id
            );
        }

        let esc_label = format!(
            "escape (retries={}, min_conf={:.2})",
            node.escape_policy.max_retries, node.escape_policy.min_confidence
        );
        let esc_target = match node.escape_policy.action {
            EscapeAction::EscalateToLlm => {
                has_escape = true;
                "ESCAPE".to_string()
            }
            EscapeAction::Abort => {
                has_abort = true;
                "ABORT".to_string()
            }
            EscapeAction::FallbackNode(id) => format!("N{id}"),
        };
        let _ = writeln!(
            out,
            "    N{} -.->|\"{}\"| {}",
            node.node_id,
            escape_mermaid(&esc_label),
            esc_target
        );
    }

    if has_terminal {
        let _ = writeln!(out, "    TERMINAL((Terminal))");
    }
    if has_escape {
        let _ = writeln!(out, "    ESCAPE{{\"Escape Hatch (LLM)\"}}");
    }
    if has_abort {
        let _ = writeln!(out, "    ABORT([\"Abort\"])");
    }

    out.trim_end().to_string()
}

fn render_dot(bundle: &TautBundle) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "digraph taut_bundle {{");
    let _ = writeln!(out, "  rankdir=TB;");
    let _ = writeln!(out, "  node [shape=box, fontname=\"monospace\"];");
    let _ = writeln!(out, "  START [shape=circle, label=\"Start\"];");
    let _ = writeln!(out, "  START -> N{};", bundle.entry_node_id());

    let mut has_terminal = false;
    let mut has_escape = false;
    let mut has_abort = false;

    for node in bundle.graph().nodes() {
        let shard_tokens = bundle
            .shards()
            .get(node.shard_id)
            .map_or(0, |s| s.token_count);
        let label = format!(
            "Node {}\\nshard {} ({} tok)\\ntools {}/{}",
            node.node_id,
            node.shard_id,
            shard_tokens,
            node.tool_ids.len(),
            MAX_TOOLS_PER_NODE
        );
        let style = if node.node_id == bundle.entry_node_id() {
            ", peripheries=2"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "  N{} [label=\"{}\"{}];",
            node.node_id,
            escape_dot(&label),
            style
        );
    }

    for node in bundle.graph().nodes() {
        for tr in &node.transitions {
            let edge_label = format!("p{}: {}", tr.priority, condition_label(&tr.condition));
            let target_id = match tr.target {
                TransitionTarget::Node(id) => format!("N{id}"),
                TransitionTarget::Terminal => {
                    has_terminal = true;
                    "TERMINAL".to_string()
                }
                TransitionTarget::EscapeHatch => {
                    has_escape = true;
                    "ESCAPE".to_string()
                }
            };
            let _ = writeln!(
                out,
                "  N{} -> {} [label=\"{}\"];",
                node.node_id,
                target_id,
                escape_dot(&edge_label)
            );
        }

        let esc_label = format!(
            "escape r={} c={:.2}",
            node.escape_policy.max_retries, node.escape_policy.min_confidence
        );
        let esc_target = match node.escape_policy.action {
            EscapeAction::EscalateToLlm => {
                has_escape = true;
                "ESCAPE".to_string()
            }
            EscapeAction::Abort => {
                has_abort = true;
                "ABORT".to_string()
            }
            EscapeAction::FallbackNode(id) => format!("N{id}"),
        };
        let _ = writeln!(
            out,
            "  N{} -> {} [style=dashed, label=\"{}\"];",
            node.node_id,
            esc_target,
            escape_dot(&esc_label)
        );
    }

    if has_terminal {
        let _ = writeln!(out, "  TERMINAL [shape=doublecircle, label=\"Terminal\"];");
    }
    if has_escape {
        let _ = writeln!(
            out,
            "  ESCAPE [shape=diamond, label=\"Escape Hatch (LLM)\"];"
        );
    }
    if has_abort {
        let _ = writeln!(out, "  ABORT [shape=octagon, label=\"Abort\"];");
    }

    let _ = writeln!(out, "}}");
    out.trim_end().to_string()
}

fn render_markdown(bundle: &TautBundle) -> String {
    let meta = bundle.metadata();
    let root_vectors = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|e| e.scope_node_id.is_none())
        .count();
    let scoped_vectors = bundle.vectors().entries().len() - root_vectors;
    let bindings = tool_node_bindings(bundle);

    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Taut Bundle Audit: {} (v{})",
        meta.bundle_name, meta.bundle_version
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "- **Compiler Version**: `{}`", meta.compiler_version);
    let _ = writeln!(
        out,
        "- **Skills ({})**: {}",
        meta.skill_names.len(),
        if meta.skill_names.is_empty() {
            "(none)".to_string()
        } else {
            meta.skill_names
                .iter()
                .map(|s| format!("`{s}`"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    let _ = writeln!(out, "- **Entry Node**: `N{}`", bundle.entry_node_id());
    let _ = writeln!(
        out,
        "- **Routing Vectors**: {} total ({} root, {} scoped) @ {}d int8",
        bundle.vectors().entries().len(),
        root_vectors,
        scoped_vectors,
        bundle.vectors().vector_dim()
    );
    let _ = writeln!(
        out,
        "- **Idle LLM Context Overhead**: `{IDLE_CONTEXT_TOKENS}` tokens"
    );
    let _ = writeln!(out);

    let _ = writeln!(out, "## State Graph (Mermaid)");
    let _ = writeln!(out);
    let _ = writeln!(out, "```mermaid");
    let _ = writeln!(out, "{}", render_mermaid(bundle));
    let _ = writeln!(out, "```");
    let _ = writeln!(out);

    let _ = writeln!(out, "## Shard Inventory");
    let _ = writeln!(out);
    let _ = writeln!(out, "| Shard ID | Kind | Tokens | Prompt |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    for shard in bundle.shards().shards() {
        let kind = if shard.is_minimal_guard() {
            "minimal_guard"
        } else {
            "standard"
        };
        let _ = writeln!(
            out,
            "| {} | `{}` | {} | {} |",
            shard.shard_id,
            kind,
            shard.token_count,
            escape_markdown_cell(&shard.prompt)
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## Tool Matrix");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| Tool ID | Name | Side Effect | Schema Bytes | Bound Nodes |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for tool in bundle.tools().tools() {
        let bound = bindings
            .get(&tool.tool_id)
            .map(|nodes| {
                if nodes.is_empty() {
                    "(unused)".to_string()
                } else {
                    nodes
                        .iter()
                        .map(|n| format!("N{n}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            })
            .unwrap_or_else(|| "(unused)".to_string());
        let _ = writeln!(
            out,
            "| {} | `{}` | `{}` | {} | {} |",
            tool.tool_id,
            escape_markdown_cell(&tool.name),
            side_effect_label(tool.side_effect_class),
            tool.compact_schema.len(),
            bound
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## Node Binding Summary");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| Node ID | Shard ID | Tools (max {MAX_TOOLS_PER_NODE}) | Register Reads | Register Writes | Escape Policy |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- |");
    for node in bundle.graph().nodes() {
        let tools_str = if node.tool_ids.is_empty() {
            "(none)".to_string()
        } else {
            node.tool_ids
                .iter()
                .map(|id| {
                    bundle
                        .tools()
                        .get(*id)
                        .map_or_else(|| format!("#{id}"), |t| format!("`{}`", t.name))
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let reads = if node.register_reads.is_empty() {
            "(none)".to_string()
        } else {
            node.register_reads
                .iter()
                .map(|r| format!("`{r}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let writes = if node.register_writes.is_empty() {
            "(none)".to_string()
        } else {
            node.register_writes
                .iter()
                .map(|w| format!("`{w}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let escape = format!(
            "retries={}, min_conf={:.2}, action=`{}`",
            node.escape_policy.max_retries,
            node.escape_policy.min_confidence,
            escape_action_label(node.escape_policy.action)
        );
        let _ = writeln!(
            out,
            "| N{} | {} | {} ({}/{}) | {} | {} | {} |",
            node.node_id,
            node.shard_id,
            tools_str,
            node.tool_ids.len(),
            MAX_TOOLS_PER_NODE,
            reads,
            writes,
            escape
        );
    }

    out.trim_end().to_string()
}

fn render_json(bundle: &TautBundle) -> String {
    let meta = bundle.metadata();
    let bindings = tool_node_bindings(bundle);
    let root_vectors = bundle
        .vectors()
        .entries()
        .iter()
        .filter(|e| e.scope_node_id.is_none())
        .count();
    let scoped_vectors = bundle.vectors().entries().len() - root_vectors;

    let skills_json = meta
        .skill_names
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect::<Vec<_>>()
        .join(",");

    let shards_json = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| {
            format!(
                r#"{{"shard_id":{},"kind":"{}","token_count":{},"prompt":"{}"}}"#,
                s.shard_id,
                if s.is_minimal_guard() {
                    "minimal_guard"
                } else {
                    "standard"
                },
                s.token_count,
                escape_json(&s.prompt)
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    let tools_json = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| {
            let bound = bindings
                .get(&t.tool_id)
                .map(|ids| {
                    ids.iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            format!(
                r#"{{"tool_id":{},"name":"{}","side_effect_class":"{}","schema_bytes":{},"bound_nodes":[{}]}}"#,
                t.tool_id,
                escape_json(&t.name),
                side_effect_label(t.side_effect_class),
                t.compact_schema.len(),
                bound
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    let nodes_json = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| {
            let tool_ids = n
                .tool_ids
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let reads = n
                .register_reads
                .iter()
                .map(|r| format!("\"{}\"", escape_json(r)))
                .collect::<Vec<_>>()
                .join(",");
            let writes = n
                .register_writes
                .iter()
                .map(|w| format!("\"{}\"", escape_json(w)))
                .collect::<Vec<_>>()
                .join(",");
            let transitions = n
                .transitions
                .iter()
                .map(|tr| {
                    let target = match tr.target {
                        TransitionTarget::Node(id) => format!("node:{id}"),
                        TransitionTarget::Terminal => "terminal".to_string(),
                        TransitionTarget::EscapeHatch => "escape_hatch".to_string(),
                    };
                    format!(
                        r#"{{"priority":{},"condition":"{}","target":"{}"}}"#,
                        tr.priority,
                        escape_json(&condition_label(&tr.condition)),
                        target
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!(
                r#"{{"node_id":{},"shard_id":{},"tool_ids":[{}],"register_reads":[{}],"register_writes":[{}],"transitions":[{}],"escape_policy":{{"max_retries":{},"min_confidence":{:.2},"action":"{}"}}}}"#,
                n.node_id,
                n.shard_id,
                tool_ids,
                reads,
                writes,
                transitions,
                n.escape_policy.max_retries,
                n.escape_policy.min_confidence,
                escape_action_label(n.escape_policy.action)
            )
        })
        .collect::<Vec<_>>()
        .join(",");

    format!(
        r#"{{"metadata":{{"bundle_name":"{}","bundle_version":"{}","compiler_version":"{}","compiled_at_epoch_secs":{},"skill_names":[{}]}},"entry_node_id":{},"vector_dim":{},"idle_context_tokens":{},"vector_routing":{{"total":{},"root":{},"scoped":{}}},"shards":[{}],"tools":[{}],"nodes":[{}]}}"#,
        escape_json(&meta.bundle_name),
        escape_json(&meta.bundle_version),
        escape_json(&meta.compiler_version),
        meta.compiled_at_epoch_secs,
        skills_json,
        bundle.entry_node_id(),
        bundle.vectors().vector_dim(),
        IDLE_CONTEXT_TOKENS,
        bundle.vectors().entries().len(),
        root_vectors,
        scoped_vectors,
        shards_json,
        tools_json,
        nodes_json
    )
}

fn escape_mermaid(input: &str) -> String {
    input.replace('"', "'").replace(['\n', '\r'], " ")
}

fn escape_dot(input: &str) -> String {
    input.replace('"', "\\\"")
}

fn escape_markdown_cell(input: &str) -> String {
    input.replace('|', "\\|").replace(['\n', '\r'], " ")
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
        BundleMetadata, EscapePolicy, GraphNode, ShardRecord, ShardTable, StateGraph, ToolRecord,
        ToolRegistry, Transition, VectorEntry, VectorIndex,
    };

    fn sample_bundle() -> TautBundle {
        let metadata = BundleMetadata::new(
            "audit-sample",
            "0.2.0",
            "0.1.0",
            0,
            vec!["deploy_guard".to_string()],
        )
        .expect("metadata");
        let shards = ShardTable::new(vec![
            ShardRecord::standard(
                1,
                35,
                "Check cluster health using the scoped status tool and extract the active status register cleanly.",
            )
            .expect("shard 1"),
            ShardRecord::minimal_guard(2, 6, "Minimal guard completion.").expect("shard 2"),
        ])
        .expect("shards");
        let tools = ToolRegistry::new(vec![ToolRecord::new(
            1,
            "deploy::check_health",
            br#"{"type":"object"}"#.to_vec(),
            SideEffectClass::ReadOnly,
        )
        .expect("tool 1")])
        .expect("tools");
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
                tool_ids: vec![1],
                register_reads: vec![],
                register_writes: vec!["health".to_string()],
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
                register_reads: vec!["health".to_string()],
                register_writes: vec![],
                transitions: vec![Transition {
                    priority: 1,
                    condition: TransitionCondition::Always,
                    target: TransitionTarget::Terminal,
                }],
                escape_policy: EscapePolicy::new(0, 0.50, EscapeAction::EscalateToLlm)
                    .expect("policy 2"),
            },
        ])
        .expect("graph");

        TautBundle::new(metadata, 1, shards, tools, vectors, graph).expect("bundle")
    }

    #[test]
    fn renders_all_four_formats_deterministically() {
        let bundle = sample_bundle();

        let md = render_dump(&bundle, DumpFormat::Markdown);
        assert!(md.contains("# Taut Bundle Audit: audit-sample (v0.2.0)"));
        assert!(md.contains("```mermaid"));
        assert!(md.contains("## Shard Inventory"));
        assert!(md.contains("## Tool Matrix"));
        assert!(md.contains("`deploy::check_health`"));
        assert!(md.contains("Idle LLM Context Overhead"));

        let mmd = render_dump(&bundle, DumpFormat::Mermaid);
        assert!(mmd.starts_with("flowchart TD"));
        assert!(mmd.contains("START((Start)) --> N1"));
        assert!(mmd.contains("N1 -->|\"p1: tool_success\"| N2"));
        assert!(mmd.contains("N2 -->|\"p1: always\"| TERMINAL"));
        assert!(mmd.contains("TERMINAL((Terminal))"));
        assert!(mmd.contains("ESCAPE{\"Escape Hatch (LLM)\"}"));

        let dot = render_dump(&bundle, DumpFormat::Dot);
        assert!(dot.starts_with("digraph taut_bundle {"));
        assert!(dot.contains("START -> N1;"));
        assert!(dot.contains("N1 -> N2 [label=\"p1: tool_success\"];"));
        assert!(dot.contains("style=dashed"));

        let json = render_dump(&bundle, DumpFormat::Json);
        assert!(json.contains(r#""bundle_name":"audit-sample""#));
        assert!(json.contains(r#""idle_context_tokens":0"#));
        assert!(json.contains(r#""name":"deploy::check_health""#));
        assert!(json.contains(r#""bound_nodes":[1]"#));
    }

    #[test]
    fn rejects_unknown_format() {
        let err = DumpFormat::parse("xml").expect_err("unknown format must fail");
        assert!(err.contains("unsupported dump format 'xml'"));
    }
}
