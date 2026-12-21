use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, DEFAULT_COLLISION_THRESHOLD, IDLE_CONTEXT_TOKENS};
use taut_router::{cosine_similarity_f32, local_routing_llm_tokens};

use crate::lock_cmd::sha256_hex;

const CONFLICT_CHECK_USAGE: &str = "\
USAGE:
    taut conflict-check <BUNDLE_A.taut> <BUNDLE_B.taut>... [OPTIONS]

OPTIONS:
    --threshold <FLOAT>    Cosine similarity threshold for root trigger collisions (default: 0.92)
    --allow-tool-overlap   Allow identical tool names across bundles when side-effect class and schema match
    --json                 Emit deterministic JSON conflict report
    -h, --help             Print help information";

#[derive(Debug, Clone)]
struct LoadedBundle {
    path: String,
    name: String,
    version: String,
    bundle: TautBundle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorDimConflict {
    pub bundle_a: String,
    pub dim_a: u16,
    pub bundle_b: String,
    pub dim_b: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrossBundleRoutingCollision {
    pub bundle_a: String,
    pub target_node_a: u32,
    pub bundle_b: String,
    pub target_node_b: u32,
    pub cosine_similarity: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillOverlapConflict {
    pub skill_name: String,
    pub bundles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOccurrence {
    pub bundle_name: String,
    pub qualified_name: String,
    pub tool_id: u32,
    pub side_effect_class: SideEffectClass,
    pub schema_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOverlapFinding {
    pub tool_name: String,
    pub side_effect_conflict: bool,
    pub schema_conflict: bool,
    pub blocking: bool,
    pub occurrences: Vec<ToolOccurrence>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConflictCheckReport {
    pub passed: bool,
    pub bundle_count: usize,
    pub threshold: f32,
    pub allow_tool_overlap: bool,
    pub idle_context_tokens: usize,
    pub local_routing_llm_tokens: usize,
    pub blocking_conflicts: usize,
    pub vector_dim_conflicts: Vec<VectorDimConflict>,
    pub routing_collisions: Vec<CrossBundleRoutingCollision>,
    pub skill_conflicts: Vec<SkillOverlapConflict>,
    pub tool_conflicts: Vec<ToolOverlapFinding>,
}

/// Executes `taut conflict-check <BUNDLE_A.taut> <BUNDLE_B.taut>... [OPTIONS]`.
pub fn cmd_conflict_check(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CONFLICT_CHECK_USAGE.to_string());
    }

    let mut bundle_paths: Vec<PathBuf> = Vec::new();
    let mut threshold = DEFAULT_COLLISION_THRESHOLD;
    let mut allow_tool_overlap = false;
    let mut json_output = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--threshold" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --threshold".to_string())?;
                threshold = parse_threshold(val)?;
            }
            "--allow-tool-overlap" => allow_tool_overlap = true,
            "--json" => json_output = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut conflict-check'"));
            }
            positional => bundle_paths.push(PathBuf::from(positional)),
        }
        idx += 1;
    }

    if bundle_paths.len() < 2 {
        return Err(
            "taut conflict-check requires at least 2 .taut bundle paths. Run 'taut conflict-check --help'."
                .to_string(),
        );
    }

    let mut loaded: Vec<LoadedBundle> = Vec::with_capacity(bundle_paths.len());
    for path in &bundle_paths {
        let bytes = fs::read(path)
            .map_err(|e| format!("failed to read bundle '{}': {e}", path.display()))?;
        let bundle = TautBundle::decode(&bytes)
            .map_err(|e| format!("failed to decode bundle '{}': {e}", path.display()))?;
        let name = bundle.metadata().bundle_name.clone();
        let version = bundle.metadata().bundle_version.clone();
        loaded.push(LoadedBundle {
            path: path.display().to_string(),
            name,
            version,
            bundle,
        });
    }

    let report = analyze_bundles(&loaded, threshold, allow_tool_overlap);
    let rendered = if json_output {
        render_json(&loaded, &report)
    } else {
        render_text(&loaded, &report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn parse_threshold(raw: &str) -> Result<f32, String> {
    let parsed: f32 = raw
        .parse()
        .map_err(|_| format!("invalid --threshold '{raw}' (expected float in (0.0, 1.0])"))?;
    if !parsed.is_finite() || parsed <= 0.0 || parsed > 1.0 {
        return Err(format!(
            "invalid --threshold '{raw}' (must be in range (0.0, 1.0])"
        ));
    }
    Ok(parsed)
}

fn dequantize(values: &[i8], scale: f32) -> Vec<f32> {
    values.iter().map(|&q| f32::from(q) * scale).collect()
}

fn bundle_label(b: &LoadedBundle, index: usize) -> String {
    format!("{}#{} ({})", b.name, index + 1, b.version)
}

fn analyze_bundles(
    loaded: &[LoadedBundle],
    threshold: f32,
    allow_tool_overlap: bool,
) -> ConflictCheckReport {
    let mut vector_dim_conflicts: Vec<VectorDimConflict> = Vec::new();
    let mut routing_collisions: Vec<CrossBundleRoutingCollision> = Vec::new();

    // Pre-dequantize root vectors per bundle
    let root_vectors: Vec<Vec<(u32, Vec<f32>)>> = loaded
        .iter()
        .map(|lb| {
            lb.bundle
                .vectors()
                .entries()
                .iter()
                .filter(|v| v.scope_node_id.is_none())
                .map(|v| (v.target_node_id, dequantize(&v.values, v.scale)))
                .collect()
        })
        .collect();

    for i in 0..loaded.len() {
        for j in (i + 1)..loaded.len() {
            let label_a = bundle_label(&loaded[i], i);
            let label_b = bundle_label(&loaded[j], j);
            let dim_a = loaded[i].bundle.vectors().vector_dim();
            let dim_b = loaded[j].bundle.vectors().vector_dim();

            if dim_a != dim_b {
                vector_dim_conflicts.push(VectorDimConflict {
                    bundle_a: label_a,
                    dim_a,
                    bundle_b: label_b,
                    dim_b,
                });
                continue;
            }

            for (node_a, vec_a) in &root_vectors[i] {
                for (node_b, vec_b) in &root_vectors[j] {
                    let sim = cosine_similarity_f32(vec_a, vec_b).unwrap_or(0.0);
                    if sim >= threshold {
                        routing_collisions.push(CrossBundleRoutingCollision {
                            bundle_a: label_a.clone(),
                            target_node_a: *node_a,
                            bundle_b: label_b.clone(),
                            target_node_b: *node_b,
                            cosine_similarity: sim,
                        });
                    }
                }
            }
        }
    }

    routing_collisions.sort_by(|a, b| {
        a.bundle_a
            .cmp(&b.bundle_a)
            .then_with(|| a.bundle_b.cmp(&b.bundle_b))
            .then_with(|| a.target_node_a.cmp(&b.target_node_a))
            .then_with(|| a.target_node_b.cmp(&b.target_node_b))
    });

    // Overlapping skill names across bundles
    let mut skill_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (idx, lb) in loaded.iter().enumerate() {
        let label = bundle_label(lb, idx);
        let mut seen_in_bundle = lb.bundle.metadata().skill_names.clone();
        seen_in_bundle.sort();
        seen_in_bundle.dedup();
        for skill in seen_in_bundle {
            skill_map.entry(skill).or_default().push(label.clone());
        }
    }
    let skill_conflicts: Vec<SkillOverlapConflict> = skill_map
        .into_iter()
        .filter(|(_, bundles)| bundles.len() > 1)
        .map(|(skill_name, bundles)| SkillOverlapConflict {
            skill_name,
            bundles,
        })
        .collect();

    // Overlapping tool names (by unqualified base name) & conflicting side-effect/schema declarations
    let mut tool_map: BTreeMap<String, Vec<ToolOccurrence>> = BTreeMap::new();
    for (idx, lb) in loaded.iter().enumerate() {
        let label = bundle_label(lb, idx);
        for tool in lb.bundle.tools().tools() {
            let base_name = tool
                .name
                .rsplit_once("::")
                .map_or(tool.name.as_str(), |(_, tail)| tail)
                .to_string();
            tool_map.entry(base_name).or_default().push(ToolOccurrence {
                bundle_name: label.clone(),
                qualified_name: tool.name.clone(),
                tool_id: tool.tool_id,
                side_effect_class: tool.side_effect_class,
                schema_sha256: sha256_hex(&tool.compact_schema),
            });
        }
    }

    let tool_conflicts: Vec<ToolOverlapFinding> = tool_map
        .into_iter()
        .filter(|(_, occs)| occs.len() > 1)
        .map(|(tool_name, occurrences)| {
            let first_class = occurrences[0].side_effect_class;
            let first_schema = &occurrences[0].schema_sha256;
            let side_effect_conflict = occurrences
                .iter()
                .any(|o| o.side_effect_class != first_class);
            let schema_conflict = occurrences.iter().any(|o| &o.schema_sha256 != first_schema);
            let blocking = if allow_tool_overlap {
                side_effect_conflict || schema_conflict
            } else {
                true
            };
            ToolOverlapFinding {
                tool_name,
                side_effect_conflict,
                schema_conflict,
                blocking,
                occurrences,
            }
        })
        .collect();

    let blocking_tool_conflicts = tool_conflicts.iter().filter(|t| t.blocking).count();
    let blocking_conflicts = vector_dim_conflicts.len()
        + routing_collisions.len()
        + skill_conflicts.len()
        + blocking_tool_conflicts;

    ConflictCheckReport {
        passed: blocking_conflicts == 0,
        bundle_count: loaded.len(),
        threshold,
        allow_tool_overlap,
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        local_routing_llm_tokens: local_routing_llm_tokens(),
        blocking_conflicts,
        vector_dim_conflicts,
        routing_collisions,
        skill_conflicts,
        tool_conflicts,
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

fn render_text(loaded: &[LoadedBundle], report: &ConflictCheckReport) -> String {
    let mut out = String::new();
    let verdict = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "Conflict Check: {verdict} ({} bundles, threshold {:.2}, {} blocking conflict(s))",
        report.bundle_count, report.threshold, report.blocking_conflicts
    );
    let _ = writeln!(
        out,
        "  overhead: {} idle tokens, {} routing tokens",
        report.idle_context_tokens, report.local_routing_llm_tokens
    );
    for (idx, lb) in loaded.iter().enumerate() {
        let _ = writeln!(
            out,
            "  bundle[{}]: {} v{} ({}, {} skills, {} tools, {} root vectors, dim {})",
            idx + 1,
            lb.name,
            lb.version,
            lb.path,
            lb.bundle.metadata().skill_names.len(),
            lb.bundle.tools().tools().len(),
            lb.bundle
                .vectors()
                .entries()
                .iter()
                .filter(|v| v.scope_node_id.is_none())
                .count(),
            lb.bundle.vectors().vector_dim()
        );
    }

    if !report.vector_dim_conflicts.is_empty() {
        let _ = writeln!(
            out,
            "Vector dimension mismatches ({}):",
            report.vector_dim_conflicts.len()
        );
        for c in &report.vector_dim_conflicts {
            let _ = writeln!(
                out,
                "  - {} (dim {}) vs {} (dim {})",
                c.bundle_a, c.dim_a, c.bundle_b, c.dim_b
            );
        }
    }

    if !report.routing_collisions.is_empty() {
        let _ = writeln!(
            out,
            "Cross-bundle routing collisions ({}):",
            report.routing_collisions.len()
        );
        for c in &report.routing_collisions {
            let _ = writeln!(
                out,
                "  - {} node {} <-> {} node {} (cosine {:.4} >= {:.2})",
                c.bundle_a,
                c.target_node_a,
                c.bundle_b,
                c.target_node_b,
                c.cosine_similarity,
                report.threshold
            );
        }
    }

    if !report.skill_conflicts.is_empty() {
        let _ = writeln!(
            out,
            "Overlapping skill names ({}):",
            report.skill_conflicts.len()
        );
        for c in &report.skill_conflicts {
            let _ = writeln!(out, "  - {} in [{}]", c.skill_name, c.bundles.join(", "));
        }
    }

    if !report.tool_conflicts.is_empty() {
        let _ = writeln!(
            out,
            "Overlapping tool names ({}):",
            report.tool_conflicts.len()
        );
        for c in &report.tool_conflicts {
            let status = if c.blocking { "BLOCKING" } else { "ALLOWED" };
            let details = if c.side_effect_conflict {
                "side-effect class conflict"
            } else if c.schema_conflict {
                "schema mismatch"
            } else {
                "identical definition"
            };
            let occs: Vec<String> = c
                .occurrences
                .iter()
                .map(|o| {
                    format!(
                        "{} ({})",
                        o.bundle_name,
                        side_effect_label(o.side_effect_class)
                    )
                })
                .collect();
            let _ = writeln!(
                out,
                "  - [{}] {} ({}): {}",
                status,
                c.tool_name,
                details,
                occs.join(" vs ")
            );
        }
    }

    out.trim_end().to_string()
}

fn render_json(loaded: &[LoadedBundle], report: &ConflictCheckReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"passed\": {},", report.passed);
    let _ = writeln!(out, "  \"bundle_count\": {},", report.bundle_count);
    let _ = writeln!(out, "  \"threshold\": {:.4},", report.threshold);
    let _ = writeln!(
        out,
        "  \"allow_tool_overlap\": {},",
        report.allow_tool_overlap
    );
    let _ = writeln!(
        out,
        "  \"idle_context_tokens\": {},",
        report.idle_context_tokens
    );
    let _ = writeln!(
        out,
        "  \"local_routing_llm_tokens\": {},",
        report.local_routing_llm_tokens
    );
    let _ = writeln!(
        out,
        "  \"blocking_conflicts\": {},",
        report.blocking_conflicts
    );

    let _ = writeln!(out, "  \"bundles\": [");
    for (idx, lb) in loaded.iter().enumerate() {
        let trailing = if idx + 1 < loaded.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"name\": \"{}\", \"version\": \"{}\", \"path\": \"{}\", \"vector_dim\": {}}}{trailing}",
            json_escape(&lb.name),
            json_escape(&lb.version),
            json_escape(&lb.path),
            lb.bundle.vectors().vector_dim()
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"vector_dim_conflicts\": [");
    for (idx, c) in report.vector_dim_conflicts.iter().enumerate() {
        let trailing = if idx + 1 < report.vector_dim_conflicts.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"bundle_a\": \"{}\", \"dim_a\": {}, \"bundle_b\": \"{}\", \"dim_b\": {}}}{trailing}",
            json_escape(&c.bundle_a),
            c.dim_a,
            json_escape(&c.bundle_b),
            c.dim_b
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"routing_collisions\": [");
    for (idx, c) in report.routing_collisions.iter().enumerate() {
        let trailing = if idx + 1 < report.routing_collisions.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"bundle_a\": \"{}\", \"target_node_a\": {}, \"bundle_b\": \"{}\", \"target_node_b\": {}, \"cosine_similarity\": {:.6}}}{trailing}",
            json_escape(&c.bundle_a),
            c.target_node_a,
            json_escape(&c.bundle_b),
            c.target_node_b,
            c.cosine_similarity
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"skill_conflicts\": [");
    for (idx, c) in report.skill_conflicts.iter().enumerate() {
        let trailing = if idx + 1 < report.skill_conflicts.len() {
            ","
        } else {
            ""
        };
        let bundles_json: Vec<String> = c
            .bundles
            .iter()
            .map(|b| format!("\"{}\"", json_escape(b)))
            .collect();
        let _ = writeln!(
            out,
            "    {{\"skill_name\": \"{}\", \"bundles\": [{}]}}{trailing}",
            json_escape(&c.skill_name),
            bundles_json.join(", ")
        );
    }
    let _ = writeln!(out, "  ],");

    let _ = writeln!(out, "  \"tool_conflicts\": [");
    for (idx, c) in report.tool_conflicts.iter().enumerate() {
        let trailing = if idx + 1 < report.tool_conflicts.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(out, "    {{");
        let _ = writeln!(
            out,
            "      \"tool_name\": \"{}\",",
            json_escape(&c.tool_name)
        );
        let _ = writeln!(
            out,
            "      \"side_effect_conflict\": {},",
            c.side_effect_conflict
        );
        let _ = writeln!(out, "      \"schema_conflict\": {},", c.schema_conflict);
        let _ = writeln!(out, "      \"blocking\": {},", c.blocking);
        let _ = writeln!(out, "      \"occurrences\": [");
        for (o_idx, occ) in c.occurrences.iter().enumerate() {
            let o_trail = if o_idx + 1 < c.occurrences.len() {
                ","
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "        {{\"bundle\": \"{}\", \"qualified_name\": \"{}\", \"tool_id\": {}, \"side_effect_class\": \"{}\", \"schema_sha256\": \"{}\"}}{o_trail}",
                json_escape(&occ.bundle_name),
                json_escape(&occ.qualified_name),
                occ.tool_id,
                side_effect_label(occ.side_effect_class),
                json_escape(&occ.schema_sha256)
            );
        }
        let _ = writeln!(out, "      ]");
        let _ = writeln!(out, "    }}{trailing}");
    }
    let _ = writeln!(out, "  ]");
    let _ = write!(out, "}}");
    out
}

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_check_help_prints_usage() {
        let out = cmd_conflict_check(&["--help".to_string()]).expect("help must succeed");
        assert!(out.contains("taut conflict-check"));
        assert!(out.contains("--threshold"));
        assert!(out.contains("--allow-tool-overlap"));
    }

    #[test]
    fn conflict_check_requires_at_least_two_bundles() {
        let err = cmd_conflict_check(&["only_one.taut".to_string()])
            .expect_err("single bundle must fail");
        assert!(err.contains("at least 2"));
    }

    #[test]
    fn conflict_check_rejects_invalid_threshold() {
        let err = cmd_conflict_check(&[
            "a.taut".to_string(),
            "b.taut".to_string(),
            "--threshold".to_string(),
            "1.5".to_string(),
        ])
        .expect_err("out-of-range threshold must fail");
        assert!(err.contains("must be in range"));
    }
}
