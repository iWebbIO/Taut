use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const VECTOR_AUDIT_USAGE: &str = "\
USAGE:
    taut vector-audit <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --min-separation <F32>     Minimum cosine distance (1 - cos_sim) between distinct target nodes (default: 0.05)
    --json                     Emit deterministic JSON vector margin audit report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct VectorCollision {
    scope_node_id: Option<u32>,
    node_a: u32,
    node_b: u32,
    cosine_similarity: f64,
    cosine_distance: f64,
}

#[derive(Debug, Clone)]
struct VectorAuditReport {
    bundle_name: String,
    bundle_version: String,
    vector_count: usize,
    pairs_compared: usize,
    min_separation_required: f64,
    min_distance_observed: Option<f64>,
    collision_count: usize,
    passed: bool,
    collisions: Vec<VectorCollision>,
}

/// Executes `taut vector-audit <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_vector_audit(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(VECTOR_AUDIT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut min_separation: f64 = 0.05;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--min-separation" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --min-separation".to_string())?;
                min_separation = val
                    .parse::<f64>()
                    .map_err(|_| format!("invalid --min-separation '{val}'"))?;
                if !(0.0..=2.0).contains(&min_separation) {
                    return Err("--min-separation must be within [0.0, 2.0]".to_string());
                }
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut vector-audit'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut vector-audit'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let path =
        bundle_path.ok_or_else(|| "taut vector-audit requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = audit_vectors(&bundle, min_separation);
    let rendered = if json {
        render_json(&report)
    } else {
        render_text(&report)
    };

    if report.passed {
        Ok(rendered)
    } else {
        Err(rendered)
    }
}

fn cosine_similarity_i8(a: &[i8], b: &[i8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut norm_a = 0.0f64;
    let mut norm_b = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

fn audit_vectors(bundle: &TautBundle, min_separation: f64) -> VectorAuditReport {
    let entries = bundle.vectors().entries();
    let mut pairs_compared = 0usize;
    let mut min_distance_observed: Option<f64> = None;
    let mut collisions = Vec::new();

    for i in 0..entries.len() {
        for j in (i + 1)..entries.len() {
            let a = &entries[i];
            let b = &entries[j];
            if a.scope_node_id != b.scope_node_id || a.target_node_id == b.target_node_id {
                continue;
            }
            pairs_compared += 1;
            let sim = cosine_similarity_i8(&a.values, &b.values);
            let dist = 1.0 - sim;
            min_distance_observed = Some(match min_distance_observed {
                Some(prev) => prev.min(dist),
                None => dist,
            });
            if dist < min_separation {
                collisions.push(VectorCollision {
                    scope_node_id: a.scope_node_id,
                    node_a: a.target_node_id,
                    node_b: b.target_node_id,
                    cosine_similarity: sim,
                    cosine_distance: dist,
                });
            }
        }
    }

    let collision_count = collisions.len();
    VectorAuditReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        vector_count: entries.len(),
        pairs_compared,
        min_separation_required: min_separation,
        min_distance_observed,
        collision_count,
        passed: collision_count == 0,
        collisions,
    }
}

fn render_text(r: &VectorAuditReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let min_str = r
        .min_distance_observed
        .map(|v| format!("{v:.4}"))
        .unwrap_or_else(|| "n/a".to_string());
    let _ = writeln!(
        out,
        "taut vector-audit: {} v{} | vectors={} | inter_node_pairs={} | min_dist={} (req >= {:.4}) | collisions={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.vector_count,
        r.pairs_compared,
        min_str,
        r.min_separation_required,
        r.collision_count,
        verdict
    );
    if r.collisions.is_empty() {
        out.push_str("  all inter-node routing vectors satisfy minimum cosine separation margin");
    } else {
        for c in &r.collisions {
            let scope = c
                .scope_node_id
                .map(|id| format!("node_{id}"))
                .unwrap_or_else(|| "root".to_string());
            let _ = writeln!(
                out,
                "  [FAIL] scope={} node_{} <-> node_{}: cos_sim={:.4} cos_dist={:.4}",
                scope, c.node_a, c.node_b, c.cosine_similarity, c.cosine_distance
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(r: &VectorAuditReport) -> String {
    let mut out = String::new();
    let min_json = r
        .min_distance_observed
        .map(|v| format!("{v:.6}"))
        .unwrap_or_else(|| "null".to_string());
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"vector_count\":{},\"pairs_compared\":{},\"min_separation_required\":{:.6},\"min_distance_observed\":{},\"collision_count\":{},\"idle_context_tokens\":{},\"passed\":{},\"collisions\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.vector_count,
        r.pairs_compared,
        r.min_separation_required,
        min_json,
        r.collision_count,
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, c) in r.collisions.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let scope_json = c
            .scope_node_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "null".to_string());
        let _ = write!(
            out,
            "{{\"scope_node_id\":{},\"node_a\":{},\"node_b\":{},\"cosine_similarity\":{:.6},\"cosine_distance\":{:.6}}}",
            scope_json, c.node_a, c.node_b, c.cosine_similarity, c.cosine_distance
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
    fn cosine_similarity_handles_identical_and_orthogonal() {
        let a = [10i8, 0, 0, 0];
        let b = [10i8, 0, 0, 0];
        let c = [0i8, 10, 0, 0];
        assert!((cosine_similarity_i8(&a, &b) - 1.0).abs() < 1e-9);
        assert!(cosine_similarity_i8(&a, &c).abs() < 1e-9);
    }
}
