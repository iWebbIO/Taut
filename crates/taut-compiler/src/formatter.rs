use std::cmp::Reverse;
use std::fmt::Write as _;

use taut_format::SideEffectClass;

use crate::manifest::{
    parse_manifest, ConditionSpec, EscapeActionSpec, NodeSpec, ParseError, ShardSpec,
    SkillManifest, TargetSpec, ToolSpec, TransitionSpec, TriggerSpec,
};

/// Options controlling canonical `.taut.toml` manifest formatting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatOptions {
    /// When `true`, deterministically sorts sections (`triggers`, `shards`,
    /// `tools`, `nodes` with `entry_node` first, and node `transitions` /
    /// array fields) in addition to normalizing section/key order and spacing.
    pub sort_sections: bool,
}

/// Parses and formats a raw `.taut.toml` manifest source into canonical form.
pub fn format_manifest_source(source: &str, options: FormatOptions) -> Result<String, ParseError> {
    let manifest = parse_manifest(source)?;
    Ok(format_manifest(&manifest, options))
}

/// Formats a parsed [`SkillManifest`] into canonical, deterministic `.taut.toml` text.
pub fn format_manifest(manifest: &SkillManifest, options: FormatOptions) -> String {
    let mut triggers: Vec<TriggerSpec> = manifest.triggers.clone();
    let mut shards: Vec<ShardSpec> = manifest.shards.clone();
    let mut tools: Vec<ToolSpec> = manifest.tools.clone();
    let mut nodes: Vec<NodeSpec> = manifest.nodes.clone();

    if options.sort_sections {
        triggers.sort_by(|a, b| {
            a.scope_node
                .as_deref()
                .unwrap_or("")
                .cmp(b.scope_node.as_deref().unwrap_or(""))
                .then_with(|| Reverse(a.priority).cmp(&Reverse(b.priority)))
                .then_with(|| a.target_node.cmp(&b.target_node))
                .then_with(|| a.phrase.cmp(&b.phrase))
        });
        shards.sort_by(|a, b| a.id.cmp(&b.id));
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        let entry_node = manifest.skill.entry_node.as_str();
        nodes.sort_by(|a, b| {
            let a_is_entry = a.id == entry_node;
            let b_is_entry = b.id == entry_node;
            b_is_entry.cmp(&a_is_entry).then_with(|| a.id.cmp(&b.id))
        });
        for node in &mut nodes {
            node.tools.sort();
            node.register_reads.sort();
            node.register_writes.sort();
            node.transitions.sort_by(|a, b| {
                a.priority
                    .cmp(&b.priority)
                    .then_with(|| {
                        format_condition(&a.condition).cmp(&format_condition(&b.condition))
                    })
                    .then_with(|| format_target(&a.target).cmp(&format_target(&b.target)))
            });
        }
    }

    let mut out = String::new();

    // [skill]
    writeln!(out, "[skill]").expect("writing to String cannot fail");
    writeln!(out, "name = {}", format_toml_string(&manifest.skill.name))
        .expect("writing to String cannot fail");
    writeln!(
        out,
        "version = {}",
        format_toml_string(&manifest.skill.version)
    )
    .expect("writing to String cannot fail");
    writeln!(
        out,
        "entry_node = {}",
        format_toml_string(&manifest.skill.entry_node)
    )
    .expect("writing to String cannot fail");
    if let Some(desc) = &manifest.skill.description {
        writeln!(out, "description = {}", format_toml_string(desc))
            .expect("writing to String cannot fail");
    }

    // [[triggers]]
    for trigger in &triggers {
        out.push('\n');
        writeln!(out, "[[triggers]]").expect("writing to String cannot fail");
        writeln!(out, "phrase = {}", format_toml_string(&trigger.phrase))
            .expect("writing to String cannot fail");
        writeln!(
            out,
            "target_node = {}",
            format_toml_string(&trigger.target_node)
        )
        .expect("writing to String cannot fail");
        if let Some(scope) = &trigger.scope_node {
            writeln!(out, "scope_node = {}", format_toml_string(scope))
                .expect("writing to String cannot fail");
        }
        writeln!(
            out,
            "min_confidence = {}",
            format_f32(trigger.min_confidence)
        )
        .expect("writing to String cannot fail");
        writeln!(out, "priority = {}", trigger.priority).expect("writing to String cannot fail");
    }

    // [[shards]]
    for shard in &shards {
        out.push('\n');
        writeln!(out, "[[shards]]").expect("writing to String cannot fail");
        writeln!(out, "id = {}", format_toml_string(&shard.id))
            .expect("writing to String cannot fail");
        writeln!(out, "tokens = {}", shard.token_count).expect("writing to String cannot fail");
        if shard.minimal_guard {
            writeln!(out, "minimal_guard = true").expect("writing to String cannot fail");
        }
        writeln!(out, "prompt = {}", format_toml_string(&shard.prompt))
            .expect("writing to String cannot fail");
    }

    // [[tools]]
    for tool in &tools {
        out.push('\n');
        writeln!(out, "[[tools]]").expect("writing to String cannot fail");
        writeln!(out, "name = {}", format_toml_string(&tool.name))
            .expect("writing to String cannot fail");
        writeln!(
            out,
            "side_effect = {}",
            format_toml_string(format_side_effect(tool.side_effect))
        )
        .expect("writing to String cannot fail");
        writeln!(out, "schema = {}", format_schema_string(&tool.schema))
            .expect("writing to String cannot fail");
    }

    // [[nodes]] and nested [[nodes.transitions]]
    for node in &nodes {
        out.push('\n');
        writeln!(out, "[[nodes]]").expect("writing to String cannot fail");
        writeln!(out, "id = {}", format_toml_string(&node.id))
            .expect("writing to String cannot fail");
        writeln!(out, "shard = {}", format_toml_string(&node.shard))
            .expect("writing to String cannot fail");
        if !node.tools.is_empty() {
            writeln!(out, "tools = {}", format_string_array(&node.tools))
                .expect("writing to String cannot fail");
        }
        if !node.register_reads.is_empty() {
            writeln!(
                out,
                "register_reads = {}",
                format_string_array(&node.register_reads)
            )
            .expect("writing to String cannot fail");
        }
        if !node.register_writes.is_empty() {
            writeln!(
                out,
                "register_writes = {}",
                format_string_array(&node.register_writes)
            )
            .expect("writing to String cannot fail");
        }
        if let Some(merge_into) = &node.merge_into {
            writeln!(out, "merge_into = {}", format_toml_string(merge_into))
                .expect("writing to String cannot fail");
        }
        writeln!(out, "max_retries = {}", node.escape_policy.max_retries)
            .expect("writing to String cannot fail");
        writeln!(
            out,
            "min_confidence = {}",
            format_f32(node.escape_policy.min_confidence)
        )
        .expect("writing to String cannot fail");
        writeln!(
            out,
            "escape_action = {}",
            format_toml_string(&format_escape_action(&node.escape_policy.action))
        )
        .expect("writing to String cannot fail");

        for tr in &node.transitions {
            write_transition(&mut out, tr);
        }
    }

    out
}

fn write_transition(out: &mut String, tr: &TransitionSpec) {
    out.push('\n');
    writeln!(out, "[[nodes.transitions]]").expect("writing to String cannot fail");
    writeln!(out, "priority = {}", tr.priority).expect("writing to String cannot fail");
    writeln!(
        out,
        "condition = {}",
        format_toml_string(&format_condition(&tr.condition))
    )
    .expect("writing to String cannot fail");
    writeln!(
        out,
        "target = {}",
        format_toml_string(&format_target(&tr.target))
    )
    .expect("writing to String cannot fail");
}

fn format_toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn format_schema_string(s: &str) -> String {
    if s.contains('"') && !s.contains('\'') && !s.chars().any(|c| matches!(c, '\n' | '\r' | '\t')) {
        format!("'{s}'")
    } else {
        format_toml_string(s)
    }
}

fn format_string_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push_str(&format_toml_string(item));
    }
    out.push(']');
    out
}

fn format_f32(v: f32) -> String {
    let two_dp = format!("{v:.2}");
    if two_dp.parse::<f32>().ok() == Some(v) {
        return two_dp;
    }
    let full = format!("{v}");
    if full.contains('.') || full.contains('e') || full.contains('E') {
        full
    } else {
        format!("{full}.0")
    }
}

fn format_side_effect(se: SideEffectClass) -> &'static str {
    match se {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

fn format_escape_action(action: &EscapeActionSpec) -> String {
    match action {
        EscapeActionSpec::EscalateToLlm => "escalate_to_llm".to_owned(),
        EscapeActionSpec::ReturnError => "return_error".to_owned(),
        EscapeActionSpec::FallbackNode(id) => format!("fallback_node:{id}"),
    }
}

fn format_condition(cond: &ConditionSpec) -> String {
    match cond {
        ConditionSpec::ToolSuccess => "tool_success".to_owned(),
        ConditionSpec::ToolFailure => "tool_failure".to_owned(),
        ConditionSpec::Always => "always".to_owned(),
        ConditionSpec::MatchOutput(pattern) => format!("match_output:{pattern}"),
        ConditionSpec::ConfidenceBelow(threshold) => {
            format!("confidence_below:{}", format_f32(*threshold))
        }
    }
}

fn format_target(target: &TargetSpec) -> String {
    match target {
        TargetSpec::Node(id) => format!("node:{id}"),
        TargetSpec::Terminal => "terminal".to_owned(),
        TargetSpec::EscapeHatch => "escape_hatch".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_lines(mut m: SkillManifest) -> SkillManifest {
        m.skill.line = 0;
        for t in &mut m.triggers {
            t.line = 0;
        }
        for s in &mut m.shards {
            s.line = 0;
        }
        for t in &mut m.tools {
            t.line = 0;
        }
        for n in &mut m.nodes {
            n.line = 0;
            for tr in &mut n.transitions {
                tr.line = 0;
            }
        }
        m
    }

    #[test]
    fn formatter_normalizes_sections_keys_and_is_idempotent() {
        let messy = r#"
[[nodes]]
escape_action = "fallback_node:recover"
min_confidence = 0.625
max_retries = 2
shard = "main_shard"
id = "start"
tools = [
  "beta_tool",
  "alpha_tool",
]
register_writes = ["z_reg", "a_reg"]

[[nodes.transitions]]
target = "escape_hatch"
condition = "confidence_below:0.55"
priority = 2

[[nodes.transitions]]
target = "node:recover"
condition = "match_output:TIMEOUT"
priority = 1

[[nodes]]
id = "recover"
shard = "guard_shard"
register_reads = ["z_reg", "a_reg"]
escape_action = "return_error"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"

[[tools]]
schema = "{\"type\":\"object\"}"
side_effect = "state_mutating"
name = "beta_tool"

[[tools]]
name = "alpha_tool"
schema = '{"type":"object","properties":{"id":{"type":"string"}}}'
side_effect = "read_only"

[[shards]]
prompt = "Handle recovery gracefully."
minimal_guard = true
tokens = 10
id = "guard_shard"

[[shards]]
id = "main_shard"
tokens = 34
prompt = "Inspect incoming alert payload, call alpha_tool and beta_tool, and persist structured output fields concisely."

[[triggers]]
priority = 5
min_confidence = 0.5
target_node = "start"
phrase = "handle service timeout"

[skill]
description = "Demo skill with \"quotes\" and\nnewlines"
entry_node = "start"
version = "0.2.0"
name = "demo_skill"
"#;

        let formatted = format_manifest_source(messy, FormatOptions::default())
            .expect("formatting messy manifest should succeed");
        let reparsed_messy = strip_lines(parse_manifest(messy).expect("parse messy"));
        let reparsed_fmt = strip_lines(parse_manifest(&formatted).expect("parse formatted"));
        assert_eq!(reparsed_messy, reparsed_fmt);

        // Idempotency check
        let formatted_again = format_manifest_source(&formatted, FormatOptions::default())
            .expect("second pass should succeed");
        assert_eq!(formatted, formatted_again);

        // Section ordering: [skill] comes first
        assert!(formatted.starts_with("[skill]\nname = \"demo_skill\"\n"));
        // JSON schema uses single quotes when safe
        assert!(formatted.contains("schema = '{\"type\":\"object\"}'"));
        // Exact non-2dp float preserved
        assert!(formatted.contains("min_confidence = 0.625"));
    }

    #[test]
    fn formatter_sort_sections_orders_entities_and_keeps_entry_node_first() {
        let src = r#"
[skill]
name = "sorted_demo"
version = "0.1.0"
entry_node = "z_entry"

[[triggers]]
phrase = "second trigger"
target_node = "z_entry"
priority = 1

[[triggers]]
phrase = "first trigger"
target_node = "z_entry"
priority = 10

[[shards]]
id = "b_shard"
tokens = 32
prompt = "Execute step B with deterministic state transitions and record final output register cleanly."

[[shards]]
id = "a_shard"
tokens = 32
prompt = "Execute step A with deterministic state transitions and record initial output register cleanly."

[[tools]]
name = "z_tool"
side_effect = "read_only"
schema = '{"type":"object"}'

[[tools]]
name = "a_tool"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "a_follow"
shard = "a_shard"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"

[[nodes]]
id = "z_entry"
shard = "b_shard"
tools = ["z_tool", "a_tool"]
register_writes = ["b_reg", "a_reg"]

[[nodes.transitions]]
priority = 2
condition = "tool_failure"
target = "escape_hatch"

[[nodes.transitions]]
priority = 1
condition = "tool_success"
target = "node:a_follow"
"#;

        let formatted = format_manifest_source(
            src,
            FormatOptions {
                sort_sections: true,
            },
        )
        .expect("sort format should succeed");

        let pos_first_trig = formatted.find("first trigger").expect("first trigger");
        let pos_second_trig = formatted.find("second trigger").expect("second trigger");
        assert!(pos_first_trig < pos_second_trig);

        let pos_a_shard = formatted.find("id = \"a_shard\"").expect("a_shard");
        let pos_b_shard = formatted.find("id = \"b_shard\"").expect("b_shard");
        assert!(pos_a_shard < pos_b_shard);

        let pos_a_tool = formatted.find("name = \"a_tool\"").expect("a_tool");
        let pos_z_tool = formatted.find("name = \"z_tool\"").expect("z_tool");
        assert!(pos_a_tool < pos_z_tool);

        let pos_entry = formatted.find("id = \"z_entry\"").expect("z_entry");
        let pos_follow = formatted.find("id = \"a_follow\"").expect("a_follow");
        assert!(pos_entry < pos_follow);

        assert!(formatted.contains("tools = [\"a_tool\", \"z_tool\"]"));
        assert!(formatted.contains("register_writes = [\"a_reg\", \"b_reg\"]"));

        // Second pass must be byte-identical
        let again = format_manifest_source(
            &formatted,
            FormatOptions {
                sort_sections: true,
            },
        )
        .expect("idempotent sort pass");
        assert_eq!(formatted, again);
    }

    #[test]
    fn reference_multi_skill_manifests_round_trip_cleanly() {
        for path in [
            "../../examples/multi-skill/billing_refund.taut.toml",
            "../../examples/multi-skill/git_release.taut.toml",
            "../../examples/multi-skill/incident_triage.taut.toml",
        ] {
            let raw = std::fs::read_to_string(path).expect("read reference manifest");
            let formatted = format_manifest_source(&raw, FormatOptions::default())
                .expect("format reference manifest");
            let a = strip_lines(parse_manifest(&raw).expect("parse original"));
            let b = strip_lines(parse_manifest(&formatted).expect("parse formatted"));
            assert_eq!(a, b, "semantic mismatch on {path}");
            let again = format_manifest_source(&formatted, FormatOptions::default())
                .expect("second format pass");
            assert_eq!(formatted, again, "non-idempotent on {path}");
        }
    }
}
