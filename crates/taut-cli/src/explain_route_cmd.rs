use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, VectorEntry, IDLE_CONTEXT_TOKENS};
use taut_router::{
    local_routing_llm_tokens, EscapeReason, FeatureEncoder, QuantizedRouter, QuantizedVector,
    RouteDecision, RouterConfig, DEFAULT_AMBIGUITY_MARGIN,
};

const EXPLAIN_ROUTE_USAGE: &str = "\
USAGE:
    taut explain-route <BUNDLE.taut> --query <TEXT> [OPTIONS]

OPTIONS:
    -q, --query <TEXT>           User query to explain at 0 LLM tokens (required)
    --top-k <N>                  Number of ranked candidate vectors to explain (default: 5)
    --top-buckets <N>            Top contributing quantized hash buckets per candidate (default: 5)
    --ambiguity-margin <FLOAT>   Override router ambiguity margin in 0.0..=1.0 (default: 0.05)
    --json                       Emit machine-readable JSON explainability report
    -h, --help                   Print help information";

#[derive(Debug, Clone, PartialEq)]
pub struct BucketContribution {
    pub bucket: usize,
    pub query_q: i8,
    pub trigger_q: i8,
    pub contribution: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CandidateExplanation {
    pub rank: usize,
    pub target_node_id: u32,
    pub tools: Vec<String>,
    pub score: f32,
    pub min_confidence: f32,
    pub confidence_delta: f32,
    pub passes_threshold: bool,
    pub priority: u16,
    pub top_buckets: Vec<BucketContribution>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteExplanation {
    pub bundle_name: String,
    pub bundle_version: String,
    pub query: String,
    pub decision: String,
    pub matched_node: Option<u32>,
    pub matched_confidence: Option<f32>,
    pub escape_reason: Option<String>,
    pub vector_dim: u16,
    pub query_scale: f32,
    pub active_query_buckets: usize,
    pub ambiguity_margin: f32,
    pub observed_margin: Option<f32>,
    pub margin_delta: Option<f32>,
    pub routing_llm_tokens: usize,
    pub idle_context_tokens: usize,
    pub tuning_hint: String,
    pub candidates: Vec<CandidateExplanation>,
}

/// Executes `taut explain-route <BUNDLE.taut> --query <TEXT> [OPTIONS]`.
pub fn cmd_explain_route(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(EXPLAIN_ROUTE_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut query: Option<String> = None;
    let mut top_k: usize = 5;
    let mut top_buckets: usize = 5;
    let mut ambiguity_margin: f32 = DEFAULT_AMBIGUITY_MARGIN;
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-q" | "--query" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --query".to_string())?;
                query = Some(val.clone());
            }
            "--top-k" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --top-k".to_string())?;
                top_k = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top-k '{val}'"))?;
                if top_k == 0 {
                    return Err("--top-k must be >= 1".to_string());
                }
            }
            "--top-buckets" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --top-buckets".to_string())?;
                top_buckets = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --top-buckets '{val}'"))?;
            }
            "--ambiguity-margin" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --ambiguity-margin".to_string())?;
                ambiguity_margin = parse_unit_f32("--ambiguity-margin", val)?;
            }
            "--json" => json_mode = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut explain-route'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut explain-route'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let bpath = bundle_path.ok_or_else(|| {
        "taut explain-route requires a <BUNDLE.taut> path. Run 'taut explain-route --help'."
            .to_string()
    })?;
    let q = query.ok_or_else(|| "taut explain-route requires -q/--query <TEXT>".to_string())?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let explanation = explain_route(&bundle, &q, top_k, top_buckets, ambiguity_margin)?;
    if json_mode {
        Ok(render_json(&explanation))
    } else {
        Ok(render_human(&explanation))
    }
}

/// Computes a deterministic zero-token routing explanation for `query` against `bundle`.
pub fn explain_route(
    bundle: &TautBundle,
    query: &str,
    top_k: usize,
    top_buckets: usize,
    ambiguity_margin: f32,
) -> Result<RouteExplanation, String> {
    let vector_dim = bundle.vectors().vector_dim();
    let encoder = FeatureEncoder::new(vector_dim).map_err(|e| e.to_string())?;
    let qvec = encoder.encode_quantized(query);
    let active_query_buckets = qvec.values.iter().filter(|&&v| v != 0).count();

    let cfg = RouterConfig::new(ambiguity_margin).map_err(|e| e.to_string())?;
    let router =
        QuantizedRouter::from_bundle_with_config(bundle, cfg).map_err(|e| e.to_string())?;
    let trace = router
        .route_hierarchical_with_trace(query, top_k)
        .map_err(|e| e.to_string())?;

    let (decision, matched_node, matched_confidence, escape_reason) = match trace.final_decision {
        RouteDecision::Matched {
            target_node_id,
            confidence,
        } => (
            "matched".to_string(),
            Some(target_node_id),
            Some(confidence),
            None,
        ),
        RouteDecision::EscapeHatch { reason } => (
            "escape_hatch".to_string(),
            None,
            None,
            Some(escape_reason_label(reason).to_string()),
        ),
    };

    let root_candidates = trace
        .hops
        .first()
        .map(|h| h.trace.candidates.as_slice())
        .unwrap_or(&[]);

    let mut candidates = Vec::with_capacity(root_candidates.len());
    for (idx, cand) in root_candidates.iter().enumerate() {
        let tools = node_tool_names(bundle, cand.target_node_id);
        let best_entry = find_best_root_vector(bundle, cand.target_node_id, &qvec);
        let buckets = best_entry
            .map(|entry| top_bucket_contributions(&qvec, entry, top_buckets))
            .unwrap_or_default();

        let confidence_delta = cand.score - cand.min_confidence;
        candidates.push(CandidateExplanation {
            rank: idx + 1,
            target_node_id: cand.target_node_id,
            tools,
            score: cand.score,
            min_confidence: cand.min_confidence,
            confidence_delta,
            passes_threshold: cand.score >= cand.min_confidence,
            priority: cand.priority,
            top_buckets: buckets,
        });
    }

    let (observed_margin, margin_delta) = if candidates.len() >= 2 {
        let obs = candidates[0].score - candidates[1].score;
        (Some(obs), Some(obs - ambiguity_margin))
    } else {
        (None, None)
    };

    let tuning_hint = build_tuning_hint(
        &trace.final_decision,
        &candidates,
        ambiguity_margin,
        observed_margin,
    );

    Ok(RouteExplanation {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        query: query.to_string(),
        decision,
        matched_node,
        matched_confidence,
        escape_reason,
        vector_dim,
        query_scale: qvec.scale,
        active_query_buckets,
        ambiguity_margin,
        observed_margin,
        margin_delta,
        routing_llm_tokens: local_routing_llm_tokens(),
        idle_context_tokens: IDLE_CONTEXT_TOKENS,
        tuning_hint,
        candidates,
    })
}

fn node_tool_names(bundle: &TautBundle, node_id: u32) -> Vec<String> {
    let Some(node) = bundle.graph().get(node_id) else {
        return Vec::new();
    };
    node.tool_ids
        .iter()
        .filter_map(|&tid| bundle.tools().get(tid).map(|t| t.name.clone()))
        .collect()
}

fn find_best_root_vector<'a>(
    bundle: &'a TautBundle,
    target_node_id: u32,
    qvec: &QuantizedVector,
) -> Option<&'a VectorEntry> {
    bundle
        .vectors()
        .entries()
        .iter()
        .filter(|v| v.scope_node_id.is_none() && v.target_node_id == target_node_id)
        .max_by(|a, b| {
            let sa = raw_dot_score(qvec, a);
            let sb = raw_dot_score(qvec, b);
            sa.total_cmp(&sb)
        })
}

fn raw_dot_score(qvec: &QuantizedVector, entry: &VectorEntry) -> f32 {
    let acc: i32 = qvec
        .values
        .iter()
        .zip(entry.values.iter())
        .map(|(&a, &b)| i32::from(a) * i32::from(b))
        .sum();
    acc as f32 * qvec.scale * entry.scale
}

fn top_bucket_contributions(
    qvec: &QuantizedVector,
    entry: &VectorEntry,
    limit: usize,
) -> Vec<BucketContribution> {
    if limit == 0 {
        return Vec::new();
    }
    let scale_prod = qvec.scale * entry.scale;
    let mut contribs: Vec<BucketContribution> = qvec
        .values
        .iter()
        .zip(entry.values.iter())
        .enumerate()
        .filter_map(|(bucket, (&q, &t))| {
            let prod = i32::from(q) * i32::from(t);
            if prod == 0 {
                return None;
            }
            Some(BucketContribution {
                bucket,
                query_q: q,
                trigger_q: t,
                contribution: prod as f32 * scale_prod,
            })
        })
        .collect();

    contribs.sort_by(|a, b| {
        b.contribution
            .abs()
            .total_cmp(&a.contribution.abs())
            .then_with(|| a.bucket.cmp(&b.bucket))
    });
    contribs.truncate(limit);
    contribs
}

fn build_tuning_hint(
    decision: &RouteDecision,
    candidates: &[CandidateExplanation],
    required_margin: f32,
    observed_margin: Option<f32>,
) -> String {
    match decision {
        RouteDecision::Matched {
            target_node_id,
            confidence,
        } => format!(
            "Routed deterministically to node #{target_node_id} (score {confidence:.4}) at 0 LLM tokens."
        ),
        RouteDecision::EscapeHatch {
            reason: EscapeReason::EmptyIndex,
        } => "Bundle has no root routing vectors; add [[triggers]] to at least one skill.".to_string(),
        RouteDecision::EscapeHatch {
            reason: EscapeReason::BelowConfidenceThreshold,
        } => {
            if let Some(top) = candidates.first() {
                format!(
                    "Top candidate node #{} scored {:.4}, which is {:.4} below its min_confidence ({:.4}); add trigger phrases covering query terms or lower min_confidence.",
                    top.target_node_id,
                    top.score,
                    (top.min_confidence - top.score).max(0.0),
                    top.min_confidence
                )
            } else {
                "No candidates exceeded confidence threshold.".to_string()
            }
        }
        RouteDecision::EscapeHatch {
            reason: EscapeReason::AmbiguousMargin,
        } => {
            if candidates.len() >= 2 {
                format!(
                    "Top candidates node #{} ({:.4}) and node #{} ({:.4}) separated by {:.4} < required margin {:.4}; differentiate trigger phrases or set explicit trigger priority.",
                    candidates[0].target_node_id,
                    candidates[0].score,
                    candidates[1].target_node_id,
                    candidates[1].score,
                    observed_margin.unwrap_or(0.0),
                    required_margin
                )
            } else {
                "Ambiguous routing margin; differentiate trigger phrases.".to_string()
            }
        }
    }
}

const fn escape_reason_label(reason: EscapeReason) -> &'static str {
    match reason {
        EscapeReason::EmptyIndex => "empty_index",
        EscapeReason::BelowConfidenceThreshold => "below_confidence_threshold",
        EscapeReason::AmbiguousMargin => "ambiguous_margin",
    }
}

fn render_human(r: &RouteExplanation) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "TAUT EXPLAIN-ROUTE: {} ({} v{})",
        r.decision.to_ascii_uppercase(),
        r.bundle_name,
        r.bundle_version
    );
    let _ = writeln!(
        out,
        "Query: \"{}\" | Vector: dim={}, scale={:.6}, active_buckets={}/{} | LLM tokens: {} (idle: {})",
        r.query,
        r.vector_dim,
        r.query_scale,
        r.active_query_buckets,
        r.vector_dim,
        r.routing_llm_tokens,
        r.idle_context_tokens
    );
    if let Some(obs) = r.observed_margin {
        let _ = writeln!(
            out,
            "Margin: observed={:.4} vs required={:.4} (delta={:+.4})",
            obs,
            r.ambiguity_margin,
            r.margin_delta.unwrap_or(0.0)
        );
    }
    let _ = writeln!(out, "Hint: {}", r.tuning_hint);
    let _ = writeln!(out, "Candidates ({}):", r.candidates.len());
    for c in &r.candidates {
        let tools_str = if c.tools.is_empty() {
            "none".to_string()
        } else {
            c.tools.join(", ")
        };
        let _ = writeln!(
            out,
            "  #{}. node#{} [tools: {}] score={:.4} min_conf={:.4} delta={:+.4} pass={} prio={}",
            c.rank,
            c.target_node_id,
            tools_str,
            c.score,
            c.min_confidence,
            c.confidence_delta,
            c.passes_threshold,
            c.priority
        );
        if !c.top_buckets.is_empty() {
            let bucket_parts: Vec<String> = c
                .top_buckets
                .iter()
                .map(|b| {
                    format!(
                        "d{}({:+}*{}={:+.4})",
                        b.bucket, b.query_q, b.trigger_q, b.contribution
                    )
                })
                .collect();
            let _ = writeln!(out, "      buckets: {}", bucket_parts.join(", "));
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &RouteExplanation) -> String {
    let matched_node = r
        .matched_node
        .map(|n| n.to_string())
        .unwrap_or_else(|| "null".to_string());
    let matched_conf = r
        .matched_confidence
        .map(|c| format!("{c:.6}"))
        .unwrap_or_else(|| "null".to_string());
    let escape_reason = match &r.escape_reason {
        Some(s) => format!("\"{}\"", escape_json(s)),
        None => "null".to_string(),
    };
    let obs_margin = r
        .observed_margin
        .map(|m| format!("{m:.6}"))
        .unwrap_or_else(|| "null".to_string());
    let margin_delta = r
        .margin_delta
        .map(|d| format!("{d:.6}"))
        .unwrap_or_else(|| "null".to_string());

    let mut cands_json = String::new();
    for (idx, c) in r.candidates.iter().enumerate() {
        if idx > 0 {
            cands_json.push(',');
        }
        let tools: Vec<String> = c
            .tools
            .iter()
            .map(|t| format!("\"{}\"", escape_json(t)))
            .collect();
        let buckets: Vec<String> = c
            .top_buckets
            .iter()
            .map(|b| {
                format!(
                    "{{\"bucket\":{},\"query_q\":{},\"trigger_q\":{},\"contribution\":{:.6}}}",
                    b.bucket, b.query_q, b.trigger_q, b.contribution
                )
            })
            .collect();
        let _ = write!(
            cands_json,
            "{{\"rank\":{},\"target_node_id\":{},\"tools\":[{}],\"score\":{:.6},\
             \"min_confidence\":{:.6},\"confidence_delta\":{:.6},\"passes_threshold\":{},\
             \"priority\":{},\"top_buckets\":[{}]}}",
            c.rank,
            c.target_node_id,
            tools.join(","),
            c.score,
            c.min_confidence,
            c.confidence_delta,
            c.passes_threshold,
            c.priority,
            buckets.join(",")
        );
    }

    format!(
        "{{\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\"query\":\"{}\",\
         \"decision\":\"{}\",\"matched_node\":{},\"matched_confidence\":{},\
         \"escape_reason\":{},\"vector_dim\":{},\"query_scale\":{:.6},\
         \"active_query_buckets\":{},\"ambiguity_margin\":{:.6},\"observed_margin\":{},\
         \"margin_delta\":{},\"routing_llm_tokens\":{},\"idle_context_tokens\":{},\
         \"tuning_hint\":\"{}\",\"candidates\":[{}]}}",
        escape_json(&r.bundle_name),
        escape_json(&r.bundle_version),
        escape_json(&r.query),
        r.decision,
        matched_node,
        matched_conf,
        escape_reason,
        r.vector_dim,
        r.query_scale,
        r.active_query_buckets,
        r.ambiguity_margin,
        obs_margin,
        margin_delta,
        r.routing_llm_tokens,
        r.idle_context_tokens,
        escape_json(&r.tuning_hint),
        cands_json
    )
}

fn parse_unit_f32(flag: &str, raw: &str) -> Result<f32, String> {
    let val: f32 = raw
        .parse()
        .map_err(|_| format!("invalid {flag} '{raw}': expected float in 0.0..=1.0"))?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(format!(
            "invalid {flag} '{raw}': must be finite and within 0.0..=1.0"
        ));
    }
    Ok(val)
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use taut_compiler::{compile_sources, CompileOptions};

    #[test]
    fn explain_route_attributes_matched_and_escaped_queries_at_zero_tokens() {
        let billing = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let git = include_str!("../../../examples/multi-skill/git_release.taut.toml");
        let incident = include_str!("../../../examples/multi-skill/incident_triage.taut.toml");
        let bundle = compile_sources(
            &[billing, git, incident],
            &CompileOptions::new("ops-suite", "0.8.0"),
        )
        .expect("compile")
        .bundle;

        let matched = explain_route(
            &bundle,
            "refund customer billing invoice and reverse duplicate stripe charge",
            3,
            4,
            DEFAULT_AMBIGUITY_MARGIN,
        )
        .expect("explain matched");
        assert_eq!(matched.decision, "matched");
        assert_eq!(matched.routing_llm_tokens, 0);
        assert_eq!(matched.idle_context_tokens, 0);
        assert!(matched.active_query_buckets > 0);
        assert!(!matched.candidates.is_empty());
        assert!(matched.candidates[0].passes_threshold);
        assert!(!matched.candidates[0].top_buckets.is_empty());
        assert!(matched.observed_margin.expect("margin") > 0.0);

        let escaped = explain_route(
            &bundle,
            "compose a renaissance lute sonata about underwater volcanoes",
            3,
            3,
            DEFAULT_AMBIGUITY_MARGIN,
        )
        .expect("explain escaped");
        assert_eq!(escaped.decision, "escape_hatch");
        assert_eq!(
            escaped.escape_reason.as_deref(),
            Some("below_confidence_threshold")
        );
        assert!(escaped.tuning_hint.contains("min_confidence"));
    }
}
