use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{QuantizedRouter, RouteDecision, RouterConfig};

const SNAPSHOT_USAGE: &str = "\
USAGE:
    taut snapshot <BUNDLE.taut> --corpus <CORPUS> --snapshot <SNAP.json> [OPTIONS]

OPTIONS:
    --corpus <FILE>            Query corpus file (TOML with query = \"...\" or plain lines)
    --snapshot <FILE>          Golden snapshot JSON path to write (--update) or verify
    --update                   Record/overwrite the golden snapshot file
    --json                     Emit deterministic JSON report
    -h, --help                 Print help information";

#[derive(Debug, Clone, PartialEq, Eq)]
struct SnapshotEntry {
    query: String,
    matched: bool,
    target_node_id: Option<u32>,
    confidence_band: String,
    shard_tokens: u16,
}

/// Executes `taut snapshot <BUNDLE.taut> --corpus <CORPUS> --snapshot <SNAP.json> [OPTIONS]`.
pub fn cmd_snapshot(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SNAPSHOT_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut corpus_path: Option<PathBuf> = None;
    let mut snapshot_path: Option<PathBuf> = None;
    let mut update = false;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--corpus" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --corpus".to_string())?;
                corpus_path = Some(PathBuf::from(val));
            }
            "--snapshot" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --snapshot".to_string())?;
                snapshot_path = Some(PathBuf::from(val));
            }
            "--update" => update = true,
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut snapshot'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut snapshot'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let bpath =
        bundle_path.ok_or_else(|| "taut snapshot requires a <BUNDLE.taut> path".to_string())?;
    let cpath = corpus_path.ok_or_else(|| "taut snapshot requires --corpus <FILE>".to_string())?;
    let spath =
        snapshot_path.ok_or_else(|| "taut snapshot requires --snapshot <FILE>".to_string())?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let corpus_raw = fs::read_to_string(&cpath)
        .map_err(|err| format!("failed to read corpus '{}': {err}", cpath.display()))?;
    let queries = parse_corpus_queries(&corpus_raw);
    if queries.is_empty() {
        return Err(format!("no queries found in corpus '{}'", cpath.display()));
    }

    let entries = evaluate_corpus(&bundle, &queries)?;
    let canonical = render_snapshot_json(&bundle, &entries);

    if update {
        fs::write(&spath, &canonical)
            .map_err(|err| format!("failed to write snapshot '{}': {err}", spath.display()))?;
        return if json {
            Ok(format!(
                "{{\"mode\":\"update\",\"bundle\":{},\"queries\":{},\"idle_context_tokens\":{},\"snapshot\":{},\"passed\":true}}",
                json_str(&bundle.metadata().bundle_name),
                entries.len(),
                IDLE_CONTEXT_TOKENS,
                json_str(&spath.display().to_string())
            ))
        } else {
            Ok(format!(
                "taut snapshot: updated '{}' ({} queries, idle_context_tokens={})",
                spath.display(),
                entries.len(),
                IDLE_CONTEXT_TOKENS
            ))
        };
    }

    let expected = fs::read_to_string(&spath).map_err(|err| {
        format!(
            "failed to read golden snapshot '{}' (run with --update first): {err}",
            spath.display()
        )
    })?;

    let matched = expected.trim() == canonical.trim();
    if matched {
        if json {
            Ok(format!(
                "{{\"mode\":\"verify\",\"bundle\":{},\"queries\":{},\"idle_context_tokens\":{},\"passed\":true,\"drifted\":false}}",
                json_str(&bundle.metadata().bundle_name),
                entries.len(),
                IDLE_CONTEXT_TOKENS
            ))
        } else {
            Ok(format!(
                "taut snapshot: PASS ({} queries matched golden snapshot '{}')",
                entries.len(),
                spath.display()
            ))
        }
    } else {
        let msg = if json {
            format!(
                "{{\"mode\":\"verify\",\"bundle\":{},\"queries\":{},\"idle_context_tokens\":{},\"passed\":false,\"drifted\":true}}",
                json_str(&bundle.metadata().bundle_name),
                entries.len(),
                IDLE_CONTEXT_TOKENS
            )
        } else {
            format!(
                "taut snapshot: FAIL — routing/token snapshot drifted from '{}' (re-run with --update if intentional)",
                spath.display()
            )
        };
        Err(msg)
    }
}

fn parse_corpus_queries(raw: &str) -> Vec<String> {
    let mut queries = Vec::new();
    let mut saw_toml_query = false;

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('[') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("query") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let val = val.trim();
                if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
                    saw_toml_query = true;
                    queries.push(val[1..val.len() - 1].replace("\\\"", "\""));
                }
            }
        }
    }

    if !saw_toml_query {
        for line in raw.lines() {
            let t = line.trim();
            if !t.is_empty() && !t.starts_with('#') && !t.starts_with('[') && !t.contains('=') {
                queries.push(t.to_string());
            }
        }
    }

    queries
}

fn confidence_band(conf: f32) -> &'static str {
    if conf >= 0.80 {
        "high"
    } else if conf >= 0.50 {
        "mid"
    } else {
        "low"
    }
}

fn evaluate_corpus(bundle: &TautBundle, queries: &[String]) -> Result<Vec<SnapshotEntry>, String> {
    let router = QuantizedRouter::from_bundle_with_config(bundle, RouterConfig::default())
        .map_err(|err| format!("failed to initialize local router: {err}"))?;

    let shard_tokens: BTreeMap<u32, u16> = bundle
        .shards()
        .shards()
        .iter()
        .map(|s| (s.shard_id, s.token_count))
        .collect();
    let node_to_shard: BTreeMap<u32, u32> = bundle
        .graph()
        .nodes()
        .iter()
        .map(|n| (n.node_id, n.shard_id))
        .collect();

    let mut entries = Vec::with_capacity(queries.len());
    for q in queries {
        let trace = router
            .route_hierarchical_with_trace(q, 3)
            .map_err(|err| format!("routing failed for query '{q}': {err}"))?;
        let (matched, target_node_id, band, toks) = match trace.final_decision {
            RouteDecision::Matched {
                target_node_id,
                confidence,
            } => {
                let toks = node_to_shard
                    .get(&target_node_id)
                    .and_then(|sid| shard_tokens.get(sid))
                    .copied()
                    .unwrap_or(0);
                (
                    true,
                    Some(target_node_id),
                    confidence_band(confidence).to_string(),
                    toks,
                )
            }
            _ => (false, None, "none".to_string(), 0),
        };
        entries.push(SnapshotEntry {
            query: q.clone(),
            matched,
            target_node_id,
            confidence_band: band,
            shard_tokens: toks,
        });
    }
    Ok(entries)
}

fn render_snapshot_json(bundle: &TautBundle, entries: &[SnapshotEntry]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(
        out,
        "  \"bundle_name\": {},",
        json_str(&bundle.metadata().bundle_name)
    );
    let _ = writeln!(out, "  \"idle_context_tokens\": {},", IDLE_CONTEXT_TOKENS);
    let _ = writeln!(out, "  \"entries\": [");
    for (idx, e) in entries.iter().enumerate() {
        let comma = if idx + 1 < entries.len() { "," } else { "" };
        let target = match e.target_node_id {
            Some(id) => id.to_string(),
            None => "null".to_string(),
        };
        let _ = writeln!(
            out,
            "    {{\"query\":{},\"matched\":{},\"target_node_id\":{},\"confidence_band\":{},\"shard_tokens\":{}}}{}",
            json_str(&e.query),
            e.matched,
            target,
            json_str(&e.confidence_band),
            e.shard_tokens,
            comma
        );
    }
    let _ = writeln!(out, "  ]");
    let _ = writeln!(out, "}}");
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
    fn parses_toml_and_plain_corpora() {
        let toml = "[[cases]]\nquery = \"refund invoice\"\n[[cases]]\nquery = \"check outage\"\n";
        assert_eq!(
            parse_corpus_queries(toml),
            vec!["refund invoice".to_string(), "check outage".to_string()]
        );
        let plain = "# comment\nrefund invoice\ncheck outage\n";
        assert_eq!(
            parse_corpus_queries(plain),
            vec!["refund invoice".to_string(), "check outage".to_string()]
        );
    }
}
