use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_compiler::parse_manifest;
use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};
use taut_router::{local_routing_llm_tokens, QuantizedRouter, RouteDecision};

const GEN_CORPUS_USAGE: &str = "\
USAGE:
    taut gen-corpus <BUNDLE.taut> [OPTIONS]

OPTIONS:
    -o, --out <FILE>           Write generated corpus to FILE (default: print corpus to stdout)
    --format <tsv|jsonl>       Output corpus format (default: inferred from --out or tsv)
    -m, --manifest <FILE>      Optional source .taut.toml manifest for trigger-derived probes (repeatable)
    --variants <N>             Positive query variants per trigger/node (default: 2, max: 5)
    --negatives <N>            Out-of-domain escape_hatch probes to include (default: 3, max: 10)
    --no-header                Omit header row in TSV output
    --json                     Emit machine-readable JSON summary (requires -o/--out)
    -h, --help                 Print help for gen-corpus";

const NEGATIVE_PROBE_BANK: &[&str] = &[
    "compose a haiku about autumn rain over quiet mountains",
    "explain photosynthesis in alpine moss ecosystems",
    "recommend classic italian pasta recipes for sunday dinner",
    "translate ancient maritime navigation terms into latin",
    "compare acoustic guitar wood resonances for folk ballads",
    "describe migrating monarch butterfly routes across valleys",
    "list beginner watercolor brush techniques for landscapes",
    "summarize medieval astronomical astrolabe dial markings",
    "outline sourdough starter fermentation humidity ratios",
    "contrast baroque harpsichord tuning temperaments historically",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Auto,
    Tsv,
    Jsonl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GeneratedRow {
    expected: String,
    query: String,
    verified_match: bool,
}

#[derive(Debug)]
struct GenCorpusArgs {
    bundle: Option<PathBuf>,
    out: Option<PathBuf>,
    format: OutputFormat,
    manifests: Vec<PathBuf>,
    variants: usize,
    negatives: usize,
    no_header: bool,
    json: bool,
}

impl Default for GenCorpusArgs {
    fn default() -> Self {
        Self {
            bundle: None,
            out: None,
            format: OutputFormat::Auto,
            manifests: Vec::new(),
            variants: 2,
            negatives: 3,
            no_header: false,
            json: false,
        }
    }
}

pub fn cmd_gen_corpus(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(GEN_CORPUS_USAGE.to_owned());
    }

    let opts = parse_args(args)?;
    let bundle_path = opts
        .bundle
        .as_ref()
        .ok_or_else(|| "missing <BUNDLE.taut> path. Run `taut gen-corpus --help`.".to_owned())?;
    if opts.json && opts.out.is_none() {
        return Err(
            "`--json` requires `-o/--out <FILE>` (stdout mode emits the raw corpus)".to_owned(),
        );
    }

    let raw_bundle = fs::read(bundle_path)
        .map_err(|e| format!("failed to read `{}`: {e}", bundle_path.display()))?;
    let bundle = TautBundle::decode(&raw_bundle)
        .map_err(|e| format!("invalid bundle `{}`: {e}", bundle_path.display()))?;

    let mut manifest_triggers: Vec<String> = Vec::new();
    for m_path in &opts.manifests {
        let src = fs::read_to_string(m_path)
            .map_err(|e| format!("failed to read manifest `{}`: {e}", m_path.display()))?;
        let parsed = parse_manifest(&src)
            .map_err(|e| format!("failed to parse manifest `{}`: {e}", m_path.display()))?;
        for tr in parsed.triggers {
            if tr.scope_node.is_none() {
                manifest_triggers.push(tr.phrase);
            }
        }
    }

    let rows = synthesize_corpus(&bundle, &manifest_triggers, opts.variants, opts.negatives)?;
    let resolved_format = resolve_output_format(opts.format, opts.out.as_deref());
    let rendered_corpus = match resolved_format {
        OutputFormat::Tsv | OutputFormat::Auto => render_tsv(&rows, !opts.no_header),
        OutputFormat::Jsonl => render_jsonl(&rows),
    };

    if let Some(out_path) = &opts.out {
        fs::write(out_path, &rendered_corpus)
            .map_err(|e| format!("failed to write `{}`: {e}", out_path.display()))?;
        let positive_count = rows.iter().filter(|r| r.expected != "escape_hatch").count();
        let escape_count = rows.len() - positive_count;
        let verified_count = rows.iter().filter(|r| r.verified_match).count();
        let fmt_label = match resolved_format {
            OutputFormat::Jsonl => "jsonl",
            OutputFormat::Tsv | OutputFormat::Auto => "tsv",
        };
        if opts.json {
            Ok(format!(
                "{{\"ok\":true,\"format\":\"{fmt_label}\",\"output\":\"{}\",\"total_queries\":{},\"positive_queries\":{},\"escape_queries\":{},\"verified_matches\":{},\"idle_context_tokens\":{},\"routing_llm_tokens\":{}}}",
                json_escape(&out_path.display().to_string()),
                rows.len(),
                positive_count,
                escape_count,
                verified_count,
                IDLE_CONTEXT_TOKENS,
                local_routing_llm_tokens(),
            ))
        } else {
            Ok(format!(
                "taut gen-corpus: OK\n  output: {} ({fmt_label})\n  queries: {} total ({} positive, {} escape_hatch, {} verified by local router)\n  overhead: {} idle tokens, {} routing LLM tokens",
                out_path.display(),
                rows.len(),
                positive_count,
                escape_count,
                verified_count,
                IDLE_CONTEXT_TOKENS,
                local_routing_llm_tokens(),
            ))
        }
    } else {
        Ok(rendered_corpus.trim_end_matches('\n').to_owned())
    }
}

fn synthesize_corpus(
    bundle: &TautBundle,
    manifest_triggers: &[String],
    variants: usize,
    negatives: usize,
) -> Result<Vec<GeneratedRow>, String> {
    let router = QuantizedRouter::new(bundle.vectors())
        .map_err(|e| format!("failed to initialize local router: {e}"))?;
    let mut rows: Vec<GeneratedRow> = Vec::new();
    let mut seen_queries: BTreeSet<String> = BTreeSet::new();

    // 1. If source manifests were provided, synthesize verified variants from their root triggers.
    if !manifest_triggers.is_empty() {
        for phrase in manifest_triggers {
            let decision = router
                .route(phrase)
                .map_err(|e| format!("routing failed for trigger: {e}"))?;
            if let RouteDecision::Matched { target_node_id, .. } = decision {
                let expected = format!("node#{target_node_id}");
                let candidates = build_phrase_variants(phrase, variants);
                for cand in candidates {
                    if !seen_queries.insert(cand.clone()) {
                        continue;
                    }
                    let verified_match = matches!(
                        router.route(&cand),
                        Ok(RouteDecision::Matched {
                            target_node_id: got,
                            ..
                        }) if got == target_node_id
                    );
                    rows.push(GeneratedRow {
                        expected: expected.clone(),
                        query: cand,
                        verified_match,
                    });
                }
            }
        }
    }

    // 2. For any root target node not yet covered (or in bundle-only mode), synthesize probes
    //    deterministically from the node's shard prompt and scoped tool names.
    let covered_nodes: BTreeSet<String> = rows.iter().map(|r| r.expected.clone()).collect();
    let mut root_targets: BTreeSet<u32> = BTreeSet::new();
    for entry in bundle.vectors().entries() {
        if entry.scope_node_id.is_none() {
            root_targets.insert(entry.target_node_id);
        }
    }

    for target_node_id in root_targets {
        let expected = format!("node#{target_node_id}");
        if covered_nodes.contains(&expected) {
            continue;
        }
        let candidates = build_bundle_node_probes(bundle, target_node_id, variants);
        for cand in candidates {
            if !seen_queries.insert(cand.clone()) {
                continue;
            }
            let verified_match = matches!(
                router.route(&cand),
                Ok(RouteDecision::Matched {
                    target_node_id: got,
                    ..
                }) if got == target_node_id
            );
            rows.push(GeneratedRow {
                expected: expected.clone(),
                query: cand,
                verified_match,
            });
        }
    }

    // 3. Add deterministic out-of-domain escape_hatch probes verified against the local router.
    let mut added_negatives = 0usize;
    for &probe in NEGATIVE_PROBE_BANK {
        if added_negatives >= negatives {
            break;
        }
        let query = probe.to_owned();
        if !seen_queries.insert(query.clone()) {
            continue;
        }
        let verified_match = matches!(router.route(&query), Ok(RouteDecision::EscapeHatch { .. }));
        rows.push(GeneratedRow {
            expected: "escape_hatch".to_owned(),
            query,
            verified_match,
        });
        added_negatives += 1;
    }

    if rows.is_empty() {
        return Err("unable to synthesize any corpus queries from bundle".to_owned());
    }
    Ok(rows)
}

fn build_phrase_variants(phrase: &str, max_variants: usize) -> Vec<String> {
    let clean = normalize_query(phrase);
    let mut out = Vec::new();
    if clean.is_empty() {
        return out;
    }
    out.push(clean.clone());
    if out.len() < max_variants {
        out.push(format!("please {clean}"));
    }
    if out.len() < max_variants {
        out.push(format!("help me {clean} right away"));
    }
    if out.len() < max_variants {
        let words: Vec<&str> = clean.split_whitespace().collect();
        if words.len() >= 4 {
            let trimmed = words[..words.len() - 1].join(" ");
            out.push(trimmed);
        }
    }
    if out.len() < max_variants {
        out.push(format!("need to {clean}"));
    }
    out.truncate(max_variants);
    out
}

fn build_bundle_node_probes(bundle: &TautBundle, node_id: u32, max_variants: usize) -> Vec<String> {
    let mut out = Vec::new();
    let Some(node) = bundle.graph().get(node_id) else {
        return out;
    };

    let shard_prompt = bundle
        .shards()
        .get(node.shard_id)
        .map(|s| s.prompt.as_str())
        .unwrap_or("");
    let tool_terms: Vec<String> = node
        .tool_ids
        .iter()
        .filter_map(|&tid| bundle.tools().get(tid))
        .map(|t| t.name.replace('_', " "))
        .collect();

    let first_sentence = shard_prompt
        .split(['.', '!', '?'])
        .next()
        .map(normalize_query)
        .unwrap_or_default();

    if !first_sentence.is_empty() {
        out.push(first_sentence.clone());
    }
    if out.len() < max_variants && !tool_terms.is_empty() {
        let combined = normalize_query(&format!(
            "{} {}",
            tool_terms.join(" "),
            first_sentence
                .split_whitespace()
                .take(8)
                .collect::<Vec<_>>()
                .join(" ")
        ));
        if !combined.is_empty() && !out.contains(&combined) {
            out.push(combined);
        }
    }
    if out.len() < max_variants && !first_sentence.is_empty() {
        let variant = format!("please {first_sentence}");
        if !out.contains(&variant) {
            out.push(variant);
        }
    }
    if out.len() < max_variants && !node.register_writes.is_empty() {
        let regs = node
            .register_writes
            .iter()
            .map(|r| r.replace('_', " "))
            .collect::<Vec<_>>()
            .join(" ");
        let variant = normalize_query(&format!("{} {regs}", tool_terms.join(" ")));
        if !variant.is_empty() && !out.contains(&variant) {
            out.push(variant);
        }
    }
    if out.is_empty() {
        out.push(format!("run skill node {node_id}"));
    }
    out.truncate(max_variants);
    out
}

fn normalize_query(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['\t', '\r', '\n'], " ")
        .trim()
        .to_owned()
}

fn resolve_output_format(requested: OutputFormat, out_path: Option<&Path>) -> OutputFormat {
    if requested != OutputFormat::Auto {
        return requested;
    }
    if let Some(ext) = out_path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
    {
        if matches!(ext.to_ascii_lowercase().as_str(), "jsonl" | "ndjson") {
            return OutputFormat::Jsonl;
        }
    }
    OutputFormat::Tsv
}

fn render_tsv(rows: &[GeneratedRow], include_header: bool) -> String {
    let mut out = String::new();
    if include_header {
        out.push_str("expected\tquery\n");
    }
    for row in rows {
        let _ = writeln!(out, "{}\t{}", row.expected, row.query);
    }
    out
}

fn render_jsonl(rows: &[GeneratedRow]) -> String {
    let mut out = String::new();
    for row in rows {
        let _ = writeln!(
            out,
            "{{\"expected\":\"{}\",\"query\":\"{}\"}}",
            json_escape(&row.expected),
            json_escape(&row.query)
        );
    }
    out
}

fn parse_args(args: &[String]) -> Result<GenCorpusArgs, String> {
    let mut opts = GenCorpusArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-o" | "--out" => {
                opts.out = Some(PathBuf::from(next_val(args, &mut i, arg)?));
            }
            "--format" => {
                let raw = next_val(args, &mut i, arg)?;
                opts.format = match raw.to_ascii_lowercase().as_str() {
                    "tsv" => OutputFormat::Tsv,
                    "jsonl" | "ndjson" => OutputFormat::Jsonl,
                    _ => {
                        return Err(format!("invalid --format `{raw}` (expected tsv or jsonl)"));
                    }
                };
            }
            "-m" | "--manifest" => {
                opts.manifests
                    .push(PathBuf::from(next_val(args, &mut i, arg)?));
            }
            "--variants" => {
                let raw = next_val(args, &mut i, arg)?;
                let n = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --variants `{raw}` (expected 1..=5)"))?;
                if !(1..=5).contains(&n) {
                    return Err(format!("invalid --variants `{raw}` (must be within 1..=5)"));
                }
                opts.variants = n;
            }
            "--negatives" => {
                let raw = next_val(args, &mut i, arg)?;
                let n = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --negatives `{raw}` (expected 0..=10)"))?;
                if n > NEGATIVE_PROBE_BANK.len() {
                    return Err(format!(
                        "invalid --negatives `{raw}` (must be within 0..={})",
                        NEGATIVE_PROBE_BANK.len()
                    ));
                }
                opts.negatives = n;
            }
            "--no-header" => opts.no_header = true,
            "--json" => opts.json = true,
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown option '{other}' for `taut gen-corpus`. Run `taut gen-corpus --help`."
                ));
            }
            path => {
                if opts.bundle.is_some() {
                    return Err(format!(
                        "unexpected extra positional argument `{path}`. Expected single <BUNDLE.taut>."
                    ));
                }
                opts.bundle = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }
    Ok(opts)
}

fn next_val<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for `{flag}`"))
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_routing_cmd::{parse_corpus, CorpusFormat};
    use taut_compiler::{compile_sources, CompileOptions};

    #[test]
    fn gen_corpus_synthesizes_deterministic_tsv_and_jsonl_parseable_by_audit_routing() {
        let manifest = r#"
[skill]
name = "billing_check"
version = "0.1.0"
entry_node = "check"

[[triggers]]
phrase = "refund customer billing invoice and reverse duplicate stripe charge"
target_node = "check"
min_confidence = 0.50
priority = 10

[[shards]]
id = "s1"
tokens = 32
prompt = "Look up customer billing invoice and verify duplicate stripe charge eligibility concisely."

[[tools]]
name = "lookup_invoice"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "check"
shard = "s1"
tools = ["lookup_invoice"]
max_retries = 1
min_confidence = 0.70
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;

        let opts = CompileOptions::new("billing-test", "0.1.0");
        let artifact = compile_sources(&[manifest], &opts).expect("compile");
        let bundle = TautBundle::decode(&artifact.bytes).expect("decode");

        let triggers =
            vec!["refund customer billing invoice and reverse duplicate stripe charge".to_owned()];
        let rows = synthesize_corpus(&bundle, &triggers, 2, 2).expect("synthesize");
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| r.verified_match));

        let tsv = render_tsv(&rows, true);
        let parsed_tsv = parse_corpus(&tsv, CorpusFormat::Tsv).expect("parse TSV");
        assert_eq!(parsed_tsv.len(), 4);

        let jsonl = render_jsonl(&rows);
        let parsed_jsonl = parse_corpus(&jsonl, CorpusFormat::Jsonl).expect("parse JSONL");
        assert_eq!(parsed_jsonl.len(), 4);
    }
}
