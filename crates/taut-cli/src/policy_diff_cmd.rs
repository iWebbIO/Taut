use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{EscapeAction, SideEffectClass, TautBundle, TransitionTarget};

const POLICY_DIFF_USAGE: &str = "\
USAGE:
    taut policy-diff <OLD.taut> <NEW.taut> [OPTIONS]

OPTIONS:
    --fail-on-escalation   Exit non-zero if any policy or capability escalation is detected
    --json                 Emit deterministic JSON diff report
    -h, --help             Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolSummary {
    name: String,
    side_effect_rank: u8,
    side_effect: String,
}

#[derive(Debug, Clone)]
struct NodeSnapshot {
    skill: String,
    node_id: u32,
    max_side_effect_rank: u8,
    max_side_effect: String,
    max_retries: u8,
    min_confidence: f32,
    escape_action: String,
    register_reads: BTreeSet<String>,
    register_writes: BTreeSet<String>,
    tools: BTreeMap<String, u8>,
}

#[derive(Debug, Clone)]
struct ToolDrift {
    name: String,
    old_side_effect: String,
    new_side_effect: String,
    high_risk: bool,
}

#[derive(Debug, Clone)]
struct NodeDrift {
    skill: String,
    node_id: u32,
    kind: &'static str, // "added" | "removed" | "changed"
    escalations: Vec<String>,
    changes: Vec<String>,
}

#[derive(Debug, Clone)]
struct PolicyDiffReport {
    old_name: String,
    old_version: String,
    new_name: String,
    new_version: String,
    added_tools: Vec<ToolDrift>,
    removed_tools: Vec<ToolSummary>,
    escalated_tools: Vec<ToolDrift>,
    node_drifts: Vec<NodeDrift>,
    escalation_count: usize,
}

/// Executes `taut policy-diff <OLD.taut> <NEW.taut> [OPTIONS]`.
pub fn cmd_policy_diff(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(POLICY_DIFF_USAGE.to_string());
    }

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut fail_on_escalation = false;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--fail-on-escalation" => fail_on_escalation = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut policy-diff'"));
            }
            path => paths.push(PathBuf::from(path)),
        }
    }

    if paths.len() != 2 {
        return Err(format!(
            "taut policy-diff requires exactly 2 bundle paths (<OLD.taut> <NEW.taut>), got {}",
            paths.len()
        ));
    }

    let old_raw = fs::read(&paths[0])
        .map_err(|err| format!("failed to read old bundle '{}': {err}", paths[0].display()))?;
    let new_raw = fs::read(&paths[1])
        .map_err(|err| format!("failed to read new bundle '{}': {err}", paths[1].display()))?;

    let old_bundle = TautBundle::decode(&old_raw)
        .map_err(|err| format!("invalid old bundle '{}': {err}", paths[0].display()))?;
    let new_bundle = TautBundle::decode(&new_raw)
        .map_err(|err| format!("invalid new bundle '{}': {err}", paths[1].display()))?;

    let report = diff_policies(&old_bundle, &new_bundle);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if fail_on_escalation && report.escalation_count > 0 {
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

fn rank_to_label(rank: u8) -> &'static str {
    match rank {
        0 => "none",
        1 => "read_only",
        2 => "idempotent_write",
        3 => "state_mutating",
        _ => "external_irreversible",
    }
}

fn infer_node_skills(
    bundle: &TautBundle,
    tools_by_id: &BTreeMap<u32, &taut_format::ToolRecord>,
) -> BTreeMap<u32, String> {
    let mut node_skill: BTreeMap<u32, String> = BTreeMap::new();
    let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

    for node in bundle.graph().nodes() {
        for &tid in &node.tool_ids {
            if let Some(tool) = tools_by_id.get(&tid) {
                if let Some((prefix, _)) = tool.name.split_once("::") {
                    node_skill
                        .entry(node.node_id)
                        .or_insert_with(|| prefix.to_string());
                }
            }
        }
        let targets: Vec<u32> = node
            .transitions
            .iter()
            .filter_map(|tr| match tr.target {
                TransitionTarget::Node(id) => Some(id),
                _ => None,
            })
            .collect();
        adj.insert(node.node_id, targets);
    }

    // Propagate skill labels along forward edges for tool-less nodes.
    let mut queue: VecDeque<u32> = node_skill.keys().copied().collect();
    while let Some(nid) = queue.pop_front() {
        let skill = match node_skill.get(&nid) {
            Some(s) => s.clone(),
            None => continue,
        };
        if let Some(next_ids) = adj.get(&nid) {
            for &next in next_ids {
                if let std::collections::btree_map::Entry::Vacant(e) = node_skill.entry(next) {
                    e.insert(skill.clone());
                    queue.push_back(next);
                }
            }
        }
    }

    node_skill
}

fn snapshot_tools(bundle: &TautBundle) -> BTreeMap<String, ToolSummary> {
    let mut out = BTreeMap::new();
    for tool in bundle.tools().tools() {
        out.insert(
            tool.name.clone(),
            ToolSummary {
                name: tool.name.clone(),
                side_effect_rank: side_effect_rank(tool.side_effect_class),
                side_effect: side_effect_label(tool.side_effect_class).to_string(),
            },
        );
    }
    out
}

fn snapshot_nodes(bundle: &TautBundle) -> BTreeMap<(String, u32), NodeSnapshot> {
    let tools_by_id: BTreeMap<u32, &taut_format::ToolRecord> = bundle
        .tools()
        .tools()
        .iter()
        .map(|t| (t.tool_id, t))
        .collect();
    let skill_by_node = infer_node_skills(bundle, &tools_by_id);

    let mut out = BTreeMap::new();
    for node in bundle.graph().nodes() {
        let skill = skill_by_node
            .get(&node.node_id)
            .cloned()
            .unwrap_or_else(|| "default".to_string());
        let mut node_tools = BTreeMap::new();
        let mut max_rank = 0u8;
        for &tid in &node.tool_ids {
            if let Some(tool) = tools_by_id.get(&tid) {
                let rank = side_effect_rank(tool.side_effect_class);
                if rank > max_rank {
                    max_rank = rank;
                }
                node_tools.insert(tool.name.clone(), rank);
            }
        }
        let escape_action = match node.escape_policy.action {
            EscapeAction::EscalateToLlm => "escalate_to_llm".to_string(),
            EscapeAction::Abort => "abort".to_string(),
            EscapeAction::FallbackNode(id) => format!("fallback_node#{id}"),
        };
        let key = (skill.clone(), node.node_id);
        out.insert(
            key,
            NodeSnapshot {
                skill,
                node_id: node.node_id,
                max_side_effect_rank: max_rank,
                max_side_effect: rank_to_label(max_rank).to_string(),
                max_retries: node.escape_policy.max_retries,
                min_confidence: node.escape_policy.min_confidence,
                escape_action,
                register_reads: node.register_reads.iter().cloned().collect(),
                register_writes: node.register_writes.iter().cloned().collect(),
                tools: node_tools,
            },
        );
    }
    out
}

fn diff_policies(old_bundle: &TautBundle, new_bundle: &TautBundle) -> PolicyDiffReport {
    let old_tools = snapshot_tools(old_bundle);
    let new_tools = snapshot_tools(new_bundle);

    let mut added_tools = Vec::new();
    let mut removed_tools = Vec::new();
    let mut escalated_tools = Vec::new();
    let mut escalation_count = 0usize;

    for (name, new_t) in &new_tools {
        match old_tools.get(name) {
            None => {
                let high_risk = new_t.side_effect_rank >= 3;
                if high_risk {
                    escalation_count += 1;
                }
                added_tools.push(ToolDrift {
                    name: name.clone(),
                    old_side_effect: "none".to_string(),
                    new_side_effect: new_t.side_effect.clone(),
                    high_risk,
                });
            }
            Some(old_t) if new_t.side_effect_rank > old_t.side_effect_rank => {
                escalation_count += 1;
                escalated_tools.push(ToolDrift {
                    name: name.clone(),
                    old_side_effect: old_t.side_effect.clone(),
                    new_side_effect: new_t.side_effect.clone(),
                    high_risk: new_t.side_effect_rank >= 3,
                });
            }
            _ => {}
        }
    }

    for (name, old_t) in &old_tools {
        if !new_tools.contains_key(name) {
            removed_tools.push(old_t.clone());
        }
    }

    let old_nodes = snapshot_nodes(old_bundle);
    let new_nodes = snapshot_nodes(new_bundle);
    let mut node_drifts = Vec::new();

    for (key, new_n) in &new_nodes {
        match old_nodes.get(key) {
            None => {
                let mut escalations = Vec::new();
                let mut changes = vec![format!(
                    "added node (max_side_effect={}, max_retries={}, min_confidence={:.4})",
                    new_n.max_side_effect, new_n.max_retries, new_n.min_confidence
                )];
                if new_n.max_side_effect_rank >= 3 {
                    escalations.push(format!(
                        "new node introduces {} side effect",
                        new_n.max_side_effect
                    ));
                }
                if !new_n.register_reads.is_empty() || !new_n.register_writes.is_empty() {
                    changes.push(format!(
                        "registers reads=[{}] writes=[{}]",
                        join_set(&new_n.register_reads),
                        join_set(&new_n.register_writes)
                    ));
                }
                escalation_count += escalations.len();
                node_drifts.push(NodeDrift {
                    skill: new_n.skill.clone(),
                    node_id: new_n.node_id,
                    kind: "added",
                    escalations,
                    changes,
                });
            }
            Some(old_n) => {
                let mut escalations = Vec::new();
                let mut changes = Vec::new();

                if new_n.max_side_effect_rank > old_n.max_side_effect_rank {
                    let msg = format!(
                        "side_effect_ceiling {} -> {}",
                        old_n.max_side_effect, new_n.max_side_effect
                    );
                    escalations.push(msg.clone());
                    changes.push(msg);
                } else if new_n.max_side_effect_rank < old_n.max_side_effect_rank {
                    changes.push(format!(
                        "side_effect_ceiling {} -> {} (tightened)",
                        old_n.max_side_effect, new_n.max_side_effect
                    ));
                }

                if new_n.max_retries > old_n.max_retries {
                    let msg = format!("max_retries {} -> {}", old_n.max_retries, new_n.max_retries);
                    escalations.push(msg.clone());
                    changes.push(msg);
                } else if new_n.max_retries < old_n.max_retries {
                    changes.push(format!(
                        "max_retries {} -> {} (tightened)",
                        old_n.max_retries, new_n.max_retries
                    ));
                }

                if new_n.min_confidence + 1e-4 < old_n.min_confidence {
                    let msg = format!(
                        "min_confidence {:.4} -> {:.4} (loosened)",
                        old_n.min_confidence, new_n.min_confidence
                    );
                    escalations.push(msg.clone());
                    changes.push(msg);
                } else if new_n.min_confidence > old_n.min_confidence + 1e-4 {
                    changes.push(format!(
                        "min_confidence {:.4} -> {:.4} (tightened)",
                        old_n.min_confidence, new_n.min_confidence
                    ));
                }

                if new_n.escape_action != old_n.escape_action {
                    changes.push(format!(
                        "escape_action {} -> {}",
                        old_n.escape_action, new_n.escape_action
                    ));
                }

                let added_reads: BTreeSet<String> = new_n
                    .register_reads
                    .difference(&old_n.register_reads)
                    .cloned()
                    .collect();
                if !added_reads.is_empty() {
                    let msg = format!("register_reads widened +[{}]", join_set(&added_reads));
                    escalations.push(msg.clone());
                    changes.push(msg);
                }

                let added_writes: BTreeSet<String> = new_n
                    .register_writes
                    .difference(&old_n.register_writes)
                    .cloned()
                    .collect();
                if !added_writes.is_empty() {
                    let msg = format!("register_writes widened +[{}]", join_set(&added_writes));
                    escalations.push(msg.clone());
                    changes.push(msg);
                }

                let removed_reads: BTreeSet<String> = old_n
                    .register_reads
                    .difference(&new_n.register_reads)
                    .cloned()
                    .collect();
                if !removed_reads.is_empty() {
                    changes.push(format!("register_reads -[{}]", join_set(&removed_reads)));
                }

                let removed_writes: BTreeSet<String> = old_n
                    .register_writes
                    .difference(&new_n.register_writes)
                    .cloned()
                    .collect();
                if !removed_writes.is_empty() {
                    changes.push(format!("register_writes -[{}]", join_set(&removed_writes)));
                }

                let added_node_tools: Vec<String> = new_n
                    .tools
                    .keys()
                    .filter(|t| !old_n.tools.contains_key(*t))
                    .cloned()
                    .collect();
                if !added_node_tools.is_empty() {
                    changes.push(format!("tools +[{}]", added_node_tools.join(",")));
                }

                let removed_node_tools: Vec<String> = old_n
                    .tools
                    .keys()
                    .filter(|t| !new_n.tools.contains_key(*t))
                    .cloned()
                    .collect();
                if !removed_node_tools.is_empty() {
                    changes.push(format!("tools -[{}]", removed_node_tools.join(",")));
                }

                if !changes.is_empty() {
                    escalation_count += escalations.len();
                    node_drifts.push(NodeDrift {
                        skill: new_n.skill.clone(),
                        node_id: new_n.node_id,
                        kind: "changed",
                        escalations,
                        changes,
                    });
                }
            }
        }
    }

    for (key, old_n) in &old_nodes {
        if !new_nodes.contains_key(key) {
            node_drifts.push(NodeDrift {
                skill: old_n.skill.clone(),
                node_id: old_n.node_id,
                kind: "removed",
                escalations: Vec::new(),
                changes: vec!["removed node".to_string()],
            });
        }
    }

    PolicyDiffReport {
        old_name: old_bundle.metadata().bundle_name.clone(),
        old_version: old_bundle.metadata().bundle_version.clone(),
        new_name: new_bundle.metadata().bundle_name.clone(),
        new_version: new_bundle.metadata().bundle_version.clone(),
        added_tools,
        removed_tools,
        escalated_tools,
        node_drifts,
        escalation_count,
    }
}

fn join_set(items: &BTreeSet<String>) -> String {
    let v: Vec<&str> = items.iter().map(String::as_str).collect();
    v.join(",")
}

fn render_text(report: &PolicyDiffReport) -> String {
    let mut out = String::new();
    let verdict = if report.escalation_count > 0 {
        "ESCALATION"
    } else {
        "CLEAN"
    };
    let _ = writeln!(
        out,
        "taut policy-diff: {} v{} -> {} v{} | verdict={} (escalations={})",
        report.old_name,
        report.old_version,
        report.new_name,
        report.new_version,
        verdict,
        report.escalation_count
    );

    if !report.added_tools.is_empty() {
        out.push_str("\nAdded tools:\n");
        for t in &report.added_tools {
            let tag = if t.high_risk { " [HIGH-RISK]" } else { "" };
            let _ = writeln!(out, "  + {} ({}){}", t.name, t.new_side_effect, tag);
        }
    }
    if !report.removed_tools.is_empty() {
        out.push_str("\nRemoved tools:\n");
        for t in &report.removed_tools {
            let _ = writeln!(out, "  - {} ({})", t.name, t.side_effect);
        }
    }
    if !report.escalated_tools.is_empty() {
        out.push_str("\nEscalated tools:\n");
        for t in &report.escalated_tools {
            let _ = writeln!(
                out,
                "  ! {} ({} -> {})",
                t.name, t.old_side_effect, t.new_side_effect
            );
        }
    }
    if !report.node_drifts.is_empty() {
        out.push_str("\nNode policy drifts:\n");
        for nd in &report.node_drifts {
            let _ = writeln!(
                out,
                "  [{}] {}#node_{}: {}",
                nd.kind,
                nd.skill,
                nd.node_id,
                nd.changes.join("; ")
            );
        }
    } else if report.added_tools.is_empty()
        && report.removed_tools.is_empty()
        && report.escalated_tools.is_empty()
    {
        out.push_str("  no policy or capability drift detected\n");
    }

    out.trim_end().to_string()
}

fn render_json(report: &PolicyDiffReport) -> String {
    let mut out = String::new();
    let verdict = if report.escalation_count > 0 {
        "escalation"
    } else {
        "clean"
    };
    let _ = write!(
        out,
        "{{\"old_bundle\":{{\"name\":{},\"version\":{}}},\"new_bundle\":{{\"name\":{},\"version\":{}}},\"verdict\":{},\"escalation_count\":{},\"added_tools\":[",
        json_str(&report.old_name),
        json_str(&report.old_version),
        json_str(&report.new_name),
        json_str(&report.new_version),
        json_str(verdict),
        report.escalation_count,
    );
    for (idx, t) in report.added_tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"side_effect\":{},\"high_risk\":{}}}",
            json_str(&t.name),
            json_str(&t.new_side_effect),
            t.high_risk
        );
    }
    out.push_str("],\"removed_tools\":[");
    for (idx, t) in report.removed_tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"side_effect\":{}}}",
            json_str(&t.name),
            json_str(&t.side_effect)
        );
    }
    out.push_str("],\"escalated_tools\":[");
    for (idx, t) in report.escalated_tools.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"name\":{},\"old_side_effect\":{},\"new_side_effect\":{},\"high_risk\":{}}}",
            json_str(&t.name),
            json_str(&t.old_side_effect),
            json_str(&t.new_side_effect),
            t.high_risk
        );
    }
    out.push_str("],\"node_drifts\":[");
    for (idx, nd) in report.node_drifts.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"skill\":{},\"node_id\":{},\"kind\":{},\"escalations\":{},\"changes\":{}}}",
            json_str(&nd.skill),
            nd.node_id,
            json_str(nd.kind),
            json_str_array(&nd.escalations),
            json_str_array(&nd.changes),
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
    fn side_effect_ranks_increase_monotonically() {
        assert_eq!(side_effect_rank(SideEffectClass::ReadOnly), 1);
        assert_eq!(side_effect_rank(SideEffectClass::IdempotentWrite), 2);
        assert_eq!(side_effect_rank(SideEffectClass::StateMutating), 3);
        assert_eq!(side_effect_rank(SideEffectClass::ExternalIrreversible), 4);
        assert_eq!(rank_to_label(0), "none");
        assert_eq!(rank_to_label(3), "state_mutating");
    }

    #[test]
    fn json_str_escapes_special_characters() {
        assert_eq!(json_str("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}
