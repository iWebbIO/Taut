use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::{optimize_bundle, OptimizeConfig, OptimizeStats};
use taut_format::{crc32, TautBundle, IDLE_CONTEXT_TOKENS};

const OPTIMIZE_USAGE: &str = "\
USAGE:
    taut optimize <INPUT.taut> -o <OUTPUT.taut> [OPTIONS]
    taut optimize <INPUT.taut> --dry-run [OPTIONS]

OPTIONS:
    -o, --out <FILE>          Output path for optimized .taut bundle (required unless --dry-run)
    --dry-run                 Report optimization savings without writing an output file
    --keep-unreachable-nodes  Disable unreachable node pruning
    --keep-unused-shards      Disable unused shard pruning
    --keep-unused-tools       Disable unused tool pruning
    --keep-duplicate-vectors  Disable duplicate vector deduplication
    --json                    Emit machine-readable JSON optimization report
    -h, --help                Print help information";

pub fn cmd_optimize(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(OPTIMIZE_USAGE.to_string());
    }

    let mut input_path: Option<PathBuf> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut cfg = OptimizeConfig::default();
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            "--dry-run" => {
                dry_run = true;
            }
            "--keep-unreachable-nodes" => {
                cfg.prune_unreachable_nodes = false;
            }
            "--keep-unused-shards" => {
                cfg.prune_unused_shards = false;
            }
            "--keep-unused-tools" => {
                cfg.prune_unused_tools = false;
            }
            "--keep-duplicate-vectors" => {
                cfg.dedup_vectors = false;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut optimize'"));
            }
            positional => {
                if input_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut optimize'"
                    ));
                }
                input_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let in_path = input_path.ok_or_else(|| {
        "taut optimize requires an <INPUT.taut> path. Run 'taut optimize --help'.".to_string()
    })?;
    if !dry_run && output_path.is_none() {
        return Err(
            "taut optimize requires -o/--out <OUTPUT.taut> (or pass --dry-run)".to_string(),
        );
    }

    let raw = fs::read(&in_path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", in_path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", in_path.display()))?;

    let artifact = optimize_bundle(&bundle, &cfg)
        .map_err(|err| format!("optimization failed for '{}': {err}", in_path.display()))?;

    // Verify optimized bytes decode cleanly before writing.
    TautBundle::decode(&artifact.bytes)
        .map_err(|err| format!("internal verification failed on optimized bundle: {err}"))?;

    if !dry_run {
        if let Some(ref out_path) = output_path {
            fs::write(out_path, &artifact.bytes).map_err(|err| {
                format!(
                    "failed to write optimized bundle '{}': {err}",
                    out_path.display()
                )
            })?;
        }
    }

    let out_crc = crc32(&artifact.bytes);
    let meta = artifact.bundle.metadata();
    let out_label = if dry_run {
        None
    } else {
        output_path
            .as_ref()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
    };

    if json_mode {
        Ok(render_json(
            &meta.bundle_name,
            &meta.bundle_version,
            dry_run,
            out_label.as_deref(),
            out_crc,
            &artifact.stats,
        ))
    } else {
        Ok(render_human(
            &meta.bundle_name,
            &meta.bundle_version,
            dry_run,
            out_label.as_deref(),
            out_crc,
            &artifact.stats,
        ))
    }
}

fn render_human(
    name: &str,
    version: &str,
    dry_run: bool,
    out_path: Option<&str>,
    out_crc: u32,
    stats: &OptimizeStats,
) -> String {
    let mut out = String::new();
    let mode = if dry_run { "DRY-RUN" } else { "WRITTEN" };
    let _ = writeln!(out, "TAUT OPTIMIZE: {mode} ({name} v{version})");
    if let Some(p) = out_path {
        let _ = writeln!(out, "Output: {p} | CRC32: 0x{out_crc:08x}");
    } else {
        let _ = writeln!(out, "Projected CRC32: 0x{out_crc:08x}");
    }
    let _ = writeln!(
        out,
        "Size: {} -> {} bytes (saved {} bytes) | Idle context: {} tokens",
        stats.bytes_before,
        stats.bytes_after,
        stats.bytes_saved(),
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(
        out,
        "Pruned: nodes {}->{} (-{}), shards {}->{} (-{}), tools {}->{} (-{}), vectors {}->{} (-{})",
        stats.nodes_before,
        stats.nodes_after,
        stats.nodes_removed,
        stats.shards_before,
        stats.shards_after,
        stats.shards_removed,
        stats.tools_before,
        stats.tools_after,
        stats.tools_removed,
        stats.vectors_before,
        stats.vectors_after,
        stats.vectors_removed
    );
    out.trim_end().to_string()
}

fn render_json(
    name: &str,
    version: &str,
    dry_run: bool,
    out_path: Option<&str>,
    out_crc: u32,
    stats: &OptimizeStats,
) -> String {
    let out_json = match out_path {
        Some(p) => format!("\"{}\"", escape_json(p)),
        None => "null".to_string(),
    };
    format!(
        "{{\"status\":\"{}\",\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\
         \"output\":{},\"output_crc32\":\"0x{:08x}\",\"idle_context_tokens\":{},\
         \"bytes_before\":{},\"bytes_after\":{},\"bytes_saved\":{},\
         \"nodes_removed\":{},\"shards_removed\":{},\"tools_removed\":{},\"vectors_removed\":{}}}",
        if dry_run { "dry_run" } else { "written" },
        escape_json(name),
        escape_json(version),
        out_json,
        out_crc,
        IDLE_CONTEXT_TOKENS,
        stats.bytes_before,
        stats.bytes_after,
        stats.bytes_saved(),
        stats.nodes_removed,
        stats.shards_removed,
        stats.tools_removed,
        stats.vectors_removed,
    )
}

fn escape_json(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}
