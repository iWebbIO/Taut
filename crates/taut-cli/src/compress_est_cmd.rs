use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const COMPRESS_EST_USAGE: &str = "\
USAGE:
    taut compress-est <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON compression savings report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct CompressEstReport {
    bundle_name: String,
    bundle_version: String,
    bundle_bytes: usize,
    raw_text_bytes: usize,
    whitespace_normalized_bytes: usize,
    dict_coded_bytes: usize,
    repeated_words: usize,
    estimated_savings_bytes: usize,
    estimated_savings_pct: f64,
}

/// Executes `taut compress-est <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_compress_est(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(COMPRESS_EST_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut compress-est'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut compress-est'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut compress-est requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", path.display()))?;

    let report = estimate_compression(&bundle, raw.len());
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn normalize_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !in_ws && !out.is_empty() {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn estimate_compression(bundle: &TautBundle, bundle_bytes: usize) -> CompressEstReport {
    let mut raw_text_bytes = 0usize;
    let mut normalized_chunks: Vec<String> = Vec::new();

    for shard in bundle.shards().shards() {
        raw_text_bytes += shard.prompt.len();
        normalized_chunks.push(normalize_ws(&shard.prompt));
    }
    for tool in bundle.tools().tools() {
        raw_text_bytes += tool.compact_schema.len();
        let text = String::from_utf8_lossy(&tool.compact_schema);
        normalized_chunks.push(normalize_ws(&text));
    }

    let whitespace_normalized_bytes: usize = normalized_chunks.iter().map(String::len).sum();

    let mut freq: BTreeMap<String, usize> = BTreeMap::new();
    for chunk in &normalized_chunks {
        for word in chunk.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            if word.len() >= 4 {
                *freq.entry(word.to_string()).or_insert(0) += 1;
            }
        }
    }

    let mut dict_savings = 0usize;
    let mut repeated_words = 0usize;
    for (word, count) in freq {
        if count >= 2 {
            // Replacing each occurrence with a 2-byte dict ID plus one-time word + 2-byte len entry
            let raw_cost = word.len() * count;
            let coded_cost = (word.len() + 2) + (2 * count);
            if raw_cost > coded_cost {
                dict_savings += raw_cost - coded_cost;
                repeated_words += 1;
            }
        }
    }

    let dict_coded_bytes = whitespace_normalized_bytes.saturating_sub(dict_savings);
    let estimated_savings_bytes = raw_text_bytes.saturating_sub(dict_coded_bytes);
    let estimated_savings_pct = if raw_text_bytes == 0 {
        0.0
    } else {
        (estimated_savings_bytes as f64) * 100.0 / (raw_text_bytes as f64)
    };

    CompressEstReport {
        bundle_name: bundle.metadata().bundle_name.clone(),
        bundle_version: bundle.metadata().bundle_version.clone(),
        bundle_bytes,
        raw_text_bytes,
        whitespace_normalized_bytes,
        dict_coded_bytes,
        repeated_words,
        estimated_savings_bytes,
        estimated_savings_pct,
    }
}

fn render_text(r: &CompressEstReport) -> String {
    format!(
        "taut compress-est: {} v{} | bundle_bytes={} | raw_text={} | ws_norm={} | dict_coded={} | repeated_words={} | savings={}B ({:.1}%) | idle_tokens={}",
        r.bundle_name,
        r.bundle_version,
        r.bundle_bytes,
        r.raw_text_bytes,
        r.whitespace_normalized_bytes,
        r.dict_coded_bytes,
        r.repeated_words,
        r.estimated_savings_bytes,
        r.estimated_savings_pct,
        IDLE_CONTEXT_TOKENS
    )
}

fn render_json(r: &CompressEstReport) -> String {
    format!(
        "{{\"bundle_name\":{},\"bundle_version\":{},\"bundle_bytes\":{},\"raw_text_bytes\":{},\"whitespace_normalized_bytes\":{},\"dict_coded_bytes\":{},\"repeated_words\":{},\"estimated_savings_bytes\":{},\"estimated_savings_pct\":{:.2},\"idle_context_tokens\":{}}}",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.bundle_bytes,
        r.raw_text_bytes,
        r.whitespace_normalized_bytes,
        r.dict_coded_bytes,
        r.repeated_words,
        r.estimated_savings_bytes,
        r.estimated_savings_pct,
        IDLE_CONTEXT_TOKENS
    )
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
    fn normalize_ws_collapses_runs() {
        assert_eq!(normalize_ws("  hello\n\t  world  "), "hello world");
    }
}
