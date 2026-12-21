use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{BundleMetadata, EscapePolicy, StateGraph, TautBundle, VectorIndex};

const PATCH_USAGE: &str = "\
USAGE:
    taut patch <BUNDLE.taut> [-o <OUT.taut>] [OPTIONS]

OPTIONS:
    -o, --out <PATH>                  Output path for patched .taut bundle (required unless --dry-run)
    --name <NAME>                     Update bundle metadata name
    --version <VER>                   Update bundle metadata version
    --compiler-version <VER>          Update bundle metadata compiler version
    --epoch <SECS>                    Update compiled_at_epoch_secs (0 = reproducible build)
    --min-confidence <FLOAT>          Set routing vector min_confidence (0.0..=1.0)
    --priority <U16>                  Set routing vector priority
    --target-node <ID>                Restrict vector updates to target node ID (repeatable)
    --escape-min-confidence <FLOAT>   Set node escape_policy.min_confidence (0.0..=1.0)
    --max-retries <U8>                Set node escape_policy.max_retries
    --node <ID>                       Restrict escape-policy updates to node ID (repeatable)
    --dry-run                         Validate and report changes without writing output file
    --json                            Emit machine-readable JSON report
    -h, --help                        Print help for patch";

#[derive(Debug, Default)]
struct PatchArgs {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    name: Option<String>,
    version: Option<String>,
    compiler_version: Option<String>,
    epoch: Option<u64>,
    min_confidence: Option<f32>,
    priority: Option<u16>,
    target_nodes: BTreeSet<u32>,
    escape_min_confidence: Option<f32>,
    max_retries: Option<u8>,
    nodes: BTreeSet<u32>,
    dry_run: bool,
    json: bool,
}

impl PatchArgs {
    fn has_mutation(&self) -> bool {
        self.name.is_some()
            || self.version.is_some()
            || self.compiler_version.is_some()
            || self.epoch.is_some()
            || self.min_confidence.is_some()
            || self.priority.is_some()
            || self.escape_min_confidence.is_some()
            || self.max_retries.is_some()
    }
}

#[derive(Debug)]
struct PatchReport {
    input: String,
    output: Option<String>,
    dry_run: bool,
    metadata_fields_changed: usize,
    vectors_updated: usize,
    nodes_updated: usize,
    old_bytes: usize,
    new_bytes: usize,
    old_name: String,
    new_name: String,
    old_version: String,
    new_version: String,
    old_epoch: u64,
    new_epoch: u64,
}

pub fn cmd_patch(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(PATCH_USAGE.to_owned());
    }

    let opts = parse_args(args)?;
    let input_path = opts
        .input
        .as_ref()
        .ok_or_else(|| "missing input <BUNDLE.taut> path. Run `taut patch --help`.".to_owned())?;
    if !opts.dry_run && opts.output.is_none() {
        return Err("missing required `-o <OUT.taut>` (or pass `--dry-run`)".to_owned());
    }
    if !opts.has_mutation() {
        return Err(
            "no patch mutations specified. Pass at least one metadata, vector, or escape-policy flag."
                .to_owned(),
        );
    }

    let raw_bytes = fs::read(input_path)
        .map_err(|e| format!("failed to read `{}`: {e}", input_path.display()))?;
    let bundle = TautBundle::decode(&raw_bytes)
        .map_err(|e| format!("failed to decode `{}`: {e}", input_path.display()))?;

    let (patched_bundle, report) = apply_patch(&bundle, raw_bytes.len(), &opts, input_path)?;
    let encoded = patched_bundle
        .encode()
        .map_err(|e| format!("failed to encode patched bundle: {e}"))?;

    // Re-decode to guarantee CRC32 and all cross-section invariants pass before writing.
    TautBundle::decode(&encoded)
        .map_err(|e| format!("internal error: patched bundle failed verification: {e}"))?;

    let mut report = report;
    report.new_bytes = encoded.len();

    if !opts.dry_run {
        let out_path = opts.output.as_ref().expect("checked above");
        fs::write(out_path, &encoded)
            .map_err(|e| format!("failed to write `{}`: {e}", out_path.display()))?;
        report.output = Some(out_path.display().to_string());
    }

    if opts.json {
        Ok(render_json(&report))
    } else {
        Ok(render_text(&report))
    }
}

fn apply_patch(
    bundle: &TautBundle,
    old_bytes: usize,
    opts: &PatchArgs,
    input_path: &std::path::Path,
) -> Result<(TautBundle, PatchReport), String> {
    // Validate filter node IDs exist in graph so typos never silently no-op.
    for &id in &opts.target_nodes {
        if bundle.graph().get(id).is_none() {
            return Err(format!(
                "unknown --target-node `{id}` (not present in bundle graph)"
            ));
        }
    }
    for &id in &opts.nodes {
        if bundle.graph().get(id).is_none() {
            return Err(format!(
                "unknown --node `{id}` (not present in bundle graph)"
            ));
        }
    }

    let old_meta = bundle.metadata();
    let new_name = opts
        .name
        .clone()
        .unwrap_or_else(|| old_meta.bundle_name.clone());
    let new_version = opts
        .version
        .clone()
        .unwrap_or_else(|| old_meta.bundle_version.clone());
    let new_compiler_version = opts
        .compiler_version
        .clone()
        .unwrap_or_else(|| old_meta.compiler_version.clone());
    let new_epoch = opts.epoch.unwrap_or(old_meta.compiled_at_epoch_secs);

    let mut metadata_fields_changed = 0usize;
    if new_name != old_meta.bundle_name {
        metadata_fields_changed += 1;
    }
    if new_version != old_meta.bundle_version {
        metadata_fields_changed += 1;
    }
    if new_compiler_version != old_meta.compiler_version {
        metadata_fields_changed += 1;
    }
    if new_epoch != old_meta.compiled_at_epoch_secs {
        metadata_fields_changed += 1;
    }

    let new_meta = BundleMetadata::new(
        new_name.clone(),
        new_version.clone(),
        new_compiler_version,
        new_epoch,
        old_meta.skill_names.clone(),
    )
    .map_err(|e| format!("invalid metadata patch: {e}"))?;

    // Patch routing vectors
    let mut new_entries = bundle.vectors().entries().to_vec();
    let mut vectors_updated = 0usize;
    if opts.min_confidence.is_some() || opts.priority.is_some() {
        for entry in &mut new_entries {
            if !opts.target_nodes.is_empty() && !opts.target_nodes.contains(&entry.target_node_id) {
                continue;
            }
            let mut changed = false;
            if let Some(conf) = opts.min_confidence {
                if (entry.min_confidence - conf).abs() > f32::EPSILON {
                    entry.min_confidence = conf;
                    changed = true;
                }
            }
            if let Some(prio) = opts.priority {
                if entry.priority != prio {
                    entry.priority = prio;
                    changed = true;
                }
            }
            if changed {
                vectors_updated += 1;
            }
        }
    }
    let new_vectors = VectorIndex::new(bundle.vectors().vector_dim(), new_entries)
        .map_err(|e| format!("invalid vector threshold patch: {e}"))?;

    // Patch node escape policies
    let mut new_nodes = bundle.graph().nodes().to_vec();
    let mut nodes_updated = 0usize;
    if opts.escape_min_confidence.is_some() || opts.max_retries.is_some() {
        for node in &mut new_nodes {
            if !opts.nodes.is_empty() && !opts.nodes.contains(&node.node_id) {
                continue;
            }
            let new_min_conf = opts
                .escape_min_confidence
                .unwrap_or(node.escape_policy.min_confidence);
            let new_max_retries = opts.max_retries.unwrap_or(node.escape_policy.max_retries);
            let changed = (node.escape_policy.min_confidence - new_min_conf).abs() > f32::EPSILON
                || node.escape_policy.max_retries != new_max_retries;
            node.escape_policy =
                EscapePolicy::new(new_max_retries, new_min_conf, node.escape_policy.action)
                    .map_err(|e| format!("invalid escape policy patch: {e}"))?;
            if changed {
                nodes_updated += 1;
            }
        }
    }
    let new_graph = StateGraph::new(new_nodes)
        .map_err(|e| format!("invalid graph after escape-policy patch: {e}"))?;

    let patched = TautBundle::new(
        new_meta,
        bundle.entry_node_id(),
        bundle.shards().clone(),
        bundle.tools().clone(),
        new_vectors,
        new_graph,
    )
    .map_err(|e| format!("patched bundle failed cross-section validation: {e}"))?;

    let report = PatchReport {
        input: input_path.display().to_string(),
        output: None,
        dry_run: opts.dry_run,
        metadata_fields_changed,
        vectors_updated,
        nodes_updated,
        old_bytes,
        new_bytes: old_bytes,
        old_name: old_meta.bundle_name.clone(),
        new_name,
        old_version: old_meta.bundle_version.clone(),
        new_version,
        old_epoch: old_meta.compiled_at_epoch_secs,
        new_epoch,
    };

    Ok((patched, report))
}

fn parse_args(args: &[String]) -> Result<PatchArgs, String> {
    let mut opts = PatchArgs::default();
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-o" | "--out" => {
                opts.output = Some(PathBuf::from(next_val(args, &mut i, arg)?));
            }
            "--name" => {
                opts.name = Some(next_val(args, &mut i, arg)?.to_owned());
            }
            "--version" => {
                opts.version = Some(next_val(args, &mut i, arg)?.to_owned());
            }
            "--compiler-version" => {
                opts.compiler_version = Some(next_val(args, &mut i, arg)?.to_owned());
            }
            "--epoch" => {
                let raw = next_val(args, &mut i, arg)?;
                opts.epoch = Some(
                    raw.parse::<u64>()
                        .map_err(|_| format!("invalid --epoch `{raw}` (expected u64)"))?,
                );
            }
            "--min-confidence" => {
                opts.min_confidence = Some(parse_confidence(next_val(args, &mut i, arg)?, arg)?);
            }
            "--priority" => {
                let raw = next_val(args, &mut i, arg)?;
                opts.priority = Some(
                    raw.parse::<u16>()
                        .map_err(|_| format!("invalid --priority `{raw}` (expected u16)"))?,
                );
            }
            "--target-node" => {
                let raw = next_val(args, &mut i, arg)?;
                let id = raw
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --target-node `{raw}` (expected u32)"))?;
                opts.target_nodes.insert(id);
            }
            "--escape-min-confidence" => {
                opts.escape_min_confidence =
                    Some(parse_confidence(next_val(args, &mut i, arg)?, arg)?);
            }
            "--max-retries" => {
                let raw = next_val(args, &mut i, arg)?;
                opts.max_retries = Some(
                    raw.parse::<u8>()
                        .map_err(|_| format!("invalid --max-retries `{raw}` (expected u8)"))?,
                );
            }
            "--node" => {
                let raw = next_val(args, &mut i, arg)?;
                let id = raw
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --node `{raw}` (expected u32)"))?;
                opts.nodes.insert(id);
            }
            "--dry-run" => opts.dry_run = true,
            "--json" => opts.json = true,
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown option '{other}' for `taut patch`. Run `taut patch --help`."
                ));
            }
            path => {
                if opts.input.is_some() {
                    return Err(format!(
                        "unexpected extra positional argument `{path}`. Expected single <BUNDLE.taut>."
                    ));
                }
                opts.input = Some(PathBuf::from(path));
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

fn parse_confidence(raw: &str, flag: &str) -> Result<f32, String> {
    let val = raw
        .parse::<f32>()
        .map_err(|_| format!("invalid {flag} `{raw}` (expected float in 0.0..=1.0)"))?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(format!("invalid {flag} `{raw}` (must be within 0.0..=1.0)"));
    }
    Ok(val)
}

fn render_text(r: &PatchReport) -> String {
    let mut out = String::new();
    let mode = if r.dry_run { "dry-run" } else { "written" };
    let _ = writeln!(out, "taut patch ({mode}): OK");
    let _ = writeln!(out, "  input: {}", r.input);
    if let Some(ref output) = r.output {
        let _ = writeln!(out, "  output: {output}");
    }
    let _ = writeln!(
        out,
        "  bundle: {}@{} (epoch {}) -> {}@{} (epoch {})",
        r.old_name, r.old_version, r.old_epoch, r.new_name, r.new_version, r.new_epoch
    );
    let _ = writeln!(
        out,
        "  changes: {} metadata field(s), {} vector(s), {} node escape polic(ies)",
        r.metadata_fields_changed, r.vectors_updated, r.nodes_updated
    );
    let _ = write!(out, "  size: {} -> {} bytes", r.old_bytes, r.new_bytes);
    out
}

fn render_json(r: &PatchReport) -> String {
    let output_json = match &r.output {
        Some(p) => format!("\"{}\"", json_escape(p)),
        None => "null".to_owned(),
    };
    format!(
        "{{\"ok\":true,\"dry_run\":{},\"input\":\"{}\",\"output\":{output_json},\"old_name\":\"{}\",\"new_name\":\"{}\",\"old_version\":\"{}\",\"new_version\":\"{}\",\"old_epoch\":{},\"new_epoch\":{},\"metadata_fields_changed\":{},\"vectors_updated\":{},\"nodes_updated\":{},\"old_bytes\":{},\"new_bytes\":{}}}",
        r.dry_run,
        json_escape(&r.input),
        json_escape(&r.old_name),
        json_escape(&r.new_name),
        json_escape(&r.old_version),
        json_escape(&r.new_version),
        r.old_epoch,
        r.new_epoch,
        r.metadata_fields_changed,
        r.vectors_updated,
        r.nodes_updated,
        r.old_bytes,
        r.new_bytes
    )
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
    use std::time::{SystemTime, UNIX_EPOCH};
    use taut_compiler::{compile_sources, CompileOptions};

    fn temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("taut_patch_unit_{nanos}_{name}"))
    }

    fn sample_bundle_bytes() -> Vec<u8> {
        let manifest = r#"
[skill]
name = "demo_patch"
version = "0.1.0"
entry_node = "start"

[[triggers]]
phrase = "check cluster health status"
target_node = "start"
min_confidence = 0.50
priority = 5

[[shards]]
id = "s1"
tokens = 32
prompt = "Inspect cluster health status using read_status and store summary register concisely."

[[tools]]
name = "read_status"
side_effect = "read_only"
schema = '{"type":"object"}'

[[nodes]]
id = "start"
shard = "s1"
tools = ["read_status"]
max_retries = 1
min_confidence = 0.70
escape_action = "escalate_to_llm"

[[nodes.transitions]]
priority = 1
condition = "always"
target = "terminal"
"#;
        let opts = CompileOptions::new("orig-bundle", "1.0.0");
        let artifact = compile_sources(&[manifest], &opts).expect("compile sample");
        artifact.bytes
    }

    #[test]
    fn patch_updates_metadata_vectors_and_escape_policies_cleanly() {
        let in_path = temp_file("in.taut");
        let out_path = temp_file("out.taut");
        fs::write(&in_path, sample_bundle_bytes()).expect("write input");

        let report_json = cmd_patch(&[
            in_path.to_string_lossy().to_string(),
            "-o".to_owned(),
            out_path.to_string_lossy().to_string(),
            "--name".to_owned(),
            "patched-bundle".to_owned(),
            "--version".to_owned(),
            "1.2.0".to_owned(),
            "--epoch".to_owned(),
            "42".to_owned(),
            "--min-confidence".to_owned(),
            "0.65".to_owned(),
            "--priority".to_owned(),
            "12".to_owned(),
            "--escape-min-confidence".to_owned(),
            "0.80".to_owned(),
            "--max-retries".to_owned(),
            "3".to_owned(),
            "--json".to_owned(),
        ])
        .expect("patch should succeed");

        assert!(report_json.contains("\"ok\":true"));
        assert!(report_json.contains("\"metadata_fields_changed\":3"));
        assert!(report_json.contains("\"vectors_updated\":1"));
        assert!(report_json.contains("\"nodes_updated\":1"));

        let decoded = TautBundle::decode(&fs::read(&out_path).expect("read out"))
            .expect("patched bundle must decode cleanly");
        assert_eq!(decoded.metadata().bundle_name, "patched-bundle");
        assert_eq!(decoded.metadata().bundle_version, "1.2.0");
        assert_eq!(decoded.metadata().compiled_at_epoch_secs, 42);
        let v = &decoded.vectors().entries()[0];
        assert!((v.min_confidence - 0.65).abs() < 1e-6);
        assert_eq!(v.priority, 12);
        let n = &decoded.graph().nodes()[0];
        assert!((n.escape_policy.min_confidence - 0.80).abs() < 1e-6);
        assert_eq!(n.escape_policy.max_retries, 3);

        // Reject out-of-range confidence and unknown node filter
        assert!(cmd_patch(&[
            in_path.to_string_lossy().to_string(),
            "--dry-run".to_owned(),
            "--min-confidence".to_owned(),
            "1.5".to_owned(),
        ])
        .is_err());
        assert!(cmd_patch(&[
            in_path.to_string_lossy().to_string(),
            "--dry-run".to_owned(),
            "--target-node".to_owned(),
            "999".to_owned(),
            "--priority".to_owned(),
            "10".to_owned(),
        ])
        .is_err());

        let _ = fs::remove_file(&in_path);
        let _ = fs::remove_file(&out_path);
    }
}
