use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const CHANGELOG_USAGE: &str = "\
USAGE:
    taut changelog <OLD.taut> <NEW.taut> [OPTIONS]

OPTIONS:
    --format <markdown|json>   Output format (default: markdown)
    --json                     Shorthand for --format json
    --fail-on-breaking         Exit non-zero if breaking changes are detected
    -o, --out <FILE>           Write changelog to FILE instead of stdout
    -h, --help                 Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangelogFormat {
    Markdown,
    Json,
}

#[derive(Debug, Clone)]
struct ToolChange {
    name: String,
    kind: String,
    detail: String,
}

#[derive(Debug, Clone)]
struct NodeChange {
    node_id: u32,
    kind: String,
    detail: String,
}

#[derive(Debug, Clone)]
struct BundleChangelog {
    old_name: String,
    old_version: String,
    new_name: String,
    new_version: String,
    old_bytes: usize,
    new_bytes: usize,
    delta_bytes: isize,
    old_shard_tokens: usize,
    new_shard_tokens: usize,
    delta_shard_tokens: isize,
    breaking_changes: Vec<String>,
    tool_changes: Vec<ToolChange>,
    node_changes: Vec<NodeChange>,
}

/// Executes `taut changelog <OLD.taut> <NEW.taut> [OPTIONS]`.
pub fn cmd_changelog(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CHANGELOG_USAGE.to_string());
    }

    let mut positionals: Vec<PathBuf> = Vec::new();
    let mut format = ChangelogFormat::Markdown;
    let mut fail_on_breaking = false;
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
                    "markdown" | "md" => ChangelogFormat::Markdown,
                    "json" => ChangelogFormat::Json,
                    other => {
                        return Err(format!(
                            "invalid --format '{other}' (expected markdown or json)"
                        ));
                    }
                };
            }
            "--json" => format = ChangelogFormat::Json,
            "--fail-on-breaking" => fail_on_breaking = true,
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut changelog'"));
            }
            pos => positionals.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if positionals.len() != 2 {
        return Err(
            "taut changelog requires <OLD.taut> and <NEW.taut> positional arguments".to_string(),
        );
    }

    let old_raw = fs::read(&positionals[0])
        .map_err(|err| format!("failed to read '{}': {err}", positionals[0].display()))?;
    let new_raw = fs::read(&positionals[1])
        .map_err(|err| format!("failed to read '{}': {err}", positionals[1].display()))?;

    let old_bundle = TautBundle::decode(&old_raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", positionals[0].display()))?;
    let new_bundle = TautBundle::decode(&new_raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", positionals[1].display()))?;

    let log = build_changelog(&old_bundle, old_raw.len(), &new_bundle, new_raw.len());
    let rendered = match format {
        ChangelogFormat::Markdown => render_markdown(&log),
        ChangelogFormat::Json => render_json(&log),
    };

    if let Some(out) = out_path {
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create parent directory '{}': {err}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&out, format!("{rendered}\n"))
            .map_err(|err| format!("failed to write '{}': {err}", out.display()))?;
        let summary = format!(
            "taut changelog: wrote {} ({} breaking, {} tool change(s), {} node change(s))",
            out.display(),
            log.breaking_changes.len(),
            log.tool_changes.len(),
            log.node_changes.len()
        );
        if fail_on_breaking && !log.breaking_changes.is_empty() {
            return Err(summary);
        }
        return Ok(summary);
    }

    if fail_on_breaking && !log.breaking_changes.is_empty() {
        Err(rendered)
    } else {
        Ok(rendered)
    }
}

fn side_effect_rank(class: SideEffectClass) -> u8 {
    match class {
        SideEffectClass::ReadOnly => 1,
        SideEffectClass::IdempotentWrite => 2,
        SideEffectClass::StateMutating => 3,
        SideEffectClass::ExternalIrreversible => 4,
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

fn build_changelog(
    old_bundle: &TautBundle,
    old_bytes: usize,
    new_bundle: &TautBundle,
    new_bytes: usize,
) -> BundleChangelog {
    let old_shard_tokens: usize = old_bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count as usize)
        .sum();
    let new_shard_tokens: usize = new_bundle
        .shards()
        .shards()
        .iter()
        .map(|s| s.token_count as usize)
        .sum();

    let mut breaking_changes: Vec<String> = Vec::new();
    let mut tool_changes: Vec<ToolChange> = Vec::new();
    let mut node_changes: Vec<NodeChange> = Vec::new();

    if old_bundle.vectors().vector_dim() != new_bundle.vectors().vector_dim() {
        breaking_changes.push(format!(
            "vector_dim changed from {} to {}",
            old_bundle.vectors().vector_dim(),
            new_bundle.vectors().vector_dim()
        ));
    }

    // Tool diff by tool name.
    let old_tools: BTreeMap<&str, (SideEffectClass, &[u8])> = old_bundle
        .tools()
        .tools()
        .iter()
        .map(|t| {
            (
                t.name.as_str(),
                (t.side_effect_class, t.compact_schema.as_slice()),
            )
        })
        .collect();
    let new_tools: BTreeMap<&str, (SideEffectClass, &[u8])> = new_bundle
        .tools()
        .tools()
        .iter()
        .map(|t| {
            (
                t.name.as_str(),
                (t.side_effect_class, t.compact_schema.as_slice()),
            )
        })
        .collect();

    let all_tool_names: BTreeSet<&str> =
        old_tools.keys().chain(new_tools.keys()).copied().collect();

    for name in all_tool_names {
        match (old_tools.get(name), new_tools.get(name)) {
            (None, Some((new_se, _))) => {
                tool_changes.push(ToolChange {
                    name: name.to_string(),
                    kind: "added".to_string(),
                    detail: format!("side_effect={}", side_effect_label(*new_se)),
                });
            }
            (Some((old_se, _)), None) => {
                breaking_changes.push(format!("removed tool '{name}'"));
                tool_changes.push(ToolChange {
                    name: name.to_string(),
                    kind: "removed".to_string(),
                    detail: format!("was side_effect={}", side_effect_label(*old_se)),
                });
            }
            (Some((old_se, old_schema)), Some((new_se, new_schema))) => {
                if old_se != new_se {
                    let escalated = side_effect_rank(*new_se) > side_effect_rank(*old_se);
                    if escalated {
                        breaking_changes.push(format!(
                            "tool '{name}' side_effect escalated {} -> {}",
                            side_effect_label(*old_se),
                            side_effect_label(*new_se)
                        ));
                    }
                    tool_changes.push(ToolChange {
                        name: name.to_string(),
                        kind: if escalated {
                            "escalated".to_string()
                        } else {
                            "modified".to_string()
                        },
                        detail: format!(
                            "side_effect {} -> {}",
                            side_effect_label(*old_se),
                            side_effect_label(*new_se)
                        ),
                    });
                } else if old_schema != new_schema {
                    tool_changes.push(ToolChange {
                        name: name.to_string(),
                        kind: "modified".to_string(),
                        detail: "json_schema updated".to_string(),
                    });
                }
            }
            (None, None) => {}
        }
    }

    // Node diff by node_id.
    let old_nodes: BTreeMap<u32, (u32, usize, usize)> = old_bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| {
            (
                n.node_id,
                (n.shard_id, n.tool_ids.len(), n.register_writes.len()),
            )
        })
        .collect();
    let new_nodes: BTreeMap<u32, (u32, usize, usize)> = new_bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| {
            (
                n.node_id,
                (n.shard_id, n.tool_ids.len(), n.register_writes.len()),
            )
        })
        .collect();

    let all_node_ids: BTreeSet<u32> = old_nodes.keys().chain(new_nodes.keys()).copied().collect();
    for nid in all_node_ids {
        match (old_nodes.get(&nid), new_nodes.get(&nid)) {
            (None, Some((shard_id, tools, _))) => {
                node_changes.push(NodeChange {
                    node_id: nid,
                    kind: "added".to_string(),
                    detail: format!("shard#{shard_id}, {tools} tool(s)"),
                });
            }
            (Some(_), None) => {
                breaking_changes.push(format!("removed graph node#{nid}"));
                node_changes.push(NodeChange {
                    node_id: nid,
                    kind: "removed".to_string(),
                    detail: "node removed from state graph".to_string(),
                });
            }
            (Some(old_n), Some(new_n)) if old_n != new_n => {
                node_changes.push(NodeChange {
                    node_id: nid,
                    kind: "modified".to_string(),
                    detail: format!(
                        "shard#{}->#{}, tools {}->{}, reg_writes {}->{}",
                        old_n.0, new_n.0, old_n.1, new_n.1, old_n.2, new_n.2
                    ),
                });
            }
            _ => {}
        }
    }

    BundleChangelog {
        old_name: old_bundle.metadata().bundle_name.clone(),
        old_version: old_bundle.metadata().bundle_version.clone(),
        new_name: new_bundle.metadata().bundle_name.clone(),
        new_version: new_bundle.metadata().bundle_version.clone(),
        old_bytes,
        new_bytes,
        delta_bytes: new_bytes as isize - old_bytes as isize,
        old_shard_tokens,
        new_shard_tokens,
        delta_shard_tokens: new_shard_tokens as isize - old_shard_tokens as isize,
        breaking_changes,
        tool_changes,
        node_changes,
    }
}

fn render_markdown(c: &BundleChangelog) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "## Release Changelog: `{}@{}` -> `{}@{}`",
        c.old_name, c.old_version, c.new_name, c.new_version
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "### Summary");
    let _ = writeln!(
        out,
        "- Bundle size: {} B -> {} B ({:+} B)",
        c.old_bytes, c.new_bytes, c.delta_bytes
    );
    let _ = writeln!(
        out,
        "- Total shard tokens: {} -> {} ({:+}) | Idle context: {} tokens",
        c.old_shard_tokens, c.new_shard_tokens, c.delta_shard_tokens, IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(
        out,
        "- Changes: {} breaking, {} tool(s), {} graph node(s)",
        c.breaking_changes.len(),
        c.tool_changes.len(),
        c.node_changes.len()
    );

    if !c.breaking_changes.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "### Breaking Changes");
        for b in &c.breaking_changes {
            let _ = writeln!(out, "- {b}");
        }
    }

    if !c.tool_changes.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "### Tools");
        for t in &c.tool_changes {
            let _ = writeln!(out, "- [{}] `{}` ({})", t.kind, t.name, t.detail);
        }
    }

    if !c.node_changes.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "### Graph Nodes");
        for n in &c.node_changes {
            let _ = writeln!(out, "- [{}] `node#{}` ({})", n.kind, n.node_id, n.detail);
        }
    }

    out.trim_end().to_string()
}

fn render_json(c: &BundleChangelog) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"old_name\":{},\"old_version\":{},\"new_name\":{},\"new_version\":{},\"old_bytes\":{},\"new_bytes\":{},\"delta_bytes\":{},\"old_shard_tokens\":{},\"new_shard_tokens\":{},\"delta_shard_tokens\":{},\"idle_context_tokens\":{},\"breaking_changes\":[",
        json_str(&c.old_name),
        json_str(&c.old_version),
        json_str(&c.new_name),
        json_str(&c.new_version),
        c.old_bytes,
        c.new_bytes,
        c.delta_bytes,
        c.old_shard_tokens,
        c.new_shard_tokens,
        c.delta_shard_tokens,
        IDLE_CONTEXT_TOKENS,
    );
    for (idx, b) in c.breaking_changes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_str(b));
    }
    out.push_str("],\"tool_changes\":[");
    for (idx, t) in c.tool_changes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"kind\":{},\"detail\":{}}}",
            json_str(&t.name),
            json_str(&t.kind),
            json_str(&t.detail),
        );
    }
    out.push_str("],\"node_changes\":[");
    for (idx, n) in c.node_changes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"node_id\":{},\"kind\":{},\"detail\":{}}}",
            n.node_id,
            json_str(&n.kind),
            json_str(&n.detail),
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
    }
}
