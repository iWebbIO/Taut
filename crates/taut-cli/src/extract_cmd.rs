use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_compiler::{
    extract_bundle, split_bundle_by_skills, ExtractArtifact, ExtractSpec, ExtractStats,
};
use taut_format::{crc32, TautBundle, IDLE_CONTEXT_TOKENS};

const EXTRACT_USAGE: &str = "\
USAGE:
    taut extract <INPUT.taut> --skill <NAME> [-o <OUTPUT.taut>] [OPTIONS]
    taut extract <INPUT.taut> --entry-node <ID> [-o <OUTPUT.taut>] [OPTIONS]
    taut extract <INPUT.taut> --split-dir <DIR> [OPTIONS]

OPTIONS:
    --skill <NAME>            Extract named skill from bundle (repeatable)
    --entry-node <ID>         Extract explicit entry node ID and reachable closure (repeatable)
    --split-dir <DIR>         Split bundle into one standalone <skill>.taut file per skill
    -o, --out <FILE>          Output path for extracted .taut bundle
    --name <NAME>             Override output bundle_name metadata
    --version <VERSION>       Override output bundle_version metadata
    --keep-duplicate-vectors  Disable duplicate vector deduplication
    --dry-run                 Report extraction metrics without writing files
    --json                    Emit machine-readable JSON extraction report
    -h, --help                Print help information";

/// Executes `taut extract <INPUT.taut> ...`.
pub fn cmd_extract(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(EXTRACT_USAGE.to_string());
    }

    let mut input_path: Option<PathBuf> = None;
    let mut output_path: Option<PathBuf> = None;
    let mut split_dir: Option<PathBuf> = None;
    let mut spec = ExtractSpec::default();
    let mut dry_run = false;
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--skill" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --skill".to_string())?;
                spec.skill_names.push(val.clone());
            }
            "--entry-node" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --entry-node".to_string())?;
                let id = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid u32 node ID '{val}' for --entry-node"))?;
                spec.entry_node_ids.push(id);
            }
            "--split-dir" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --split-dir".to_string())?;
                split_dir = Some(PathBuf::from(val));
            }
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            "--name" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --name".to_string())?;
                spec.bundle_name = Some(val.clone());
            }
            "--version" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --version".to_string())?;
                spec.bundle_version = Some(val.clone());
            }
            "--keep-duplicate-vectors" => {
                spec.dedup_vectors = false;
            }
            "--dry-run" => {
                dry_run = true;
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut extract'"));
            }
            positional => {
                if input_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut extract'"
                    ));
                }
                input_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let in_path = input_path.ok_or_else(|| {
        "taut extract requires an <INPUT.taut> path. Run 'taut extract --help'.".to_string()
    })?;

    let raw = fs::read(&in_path)
        .map_err(|err| format!("failed to read bundle '{}': {err}", in_path.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", in_path.display()))?;

    if let Some(dir) = split_dir {
        if !spec.skill_names.is_empty() || !spec.entry_node_ids.is_empty() || output_path.is_some()
        {
            return Err(
                "--split-dir cannot be combined with --skill, --entry-node, or --out".to_string(),
            );
        }
        return run_split(&bundle, &dir, dry_run, json_mode);
    }

    if !dry_run && output_path.is_none() {
        return Err(
            "taut extract requires -o/--out <OUTPUT.taut> (or pass --dry-run / --split-dir)"
                .to_string(),
        );
    }

    let artifact = extract_bundle(&bundle, &spec)
        .map_err(|err| format!("extraction failed for '{}': {err}", in_path.display()))?;

    if !dry_run {
        if let Some(ref out_path) = output_path {
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).map_err(|err| {
                        format!(
                            "failed to create output directory '{}': {err}",
                            parent.display()
                        )
                    })?;
                }
            }
            fs::write(out_path, &artifact.bytes).map_err(|err| {
                format!(
                    "failed to write extracted bundle '{}': {err}",
                    out_path.display()
                )
            })?;
        }
    }

    let out_crc = crc32(&artifact.bytes);
    let out_label = if dry_run {
        None
    } else {
        output_path
            .as_ref()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
    };

    if json_mode {
        Ok(render_single_json(
            &artifact,
            dry_run,
            out_label.as_deref(),
            out_crc,
        ))
    } else {
        Ok(render_single_human(
            &artifact,
            dry_run,
            out_label.as_deref(),
            out_crc,
        ))
    }
}

fn run_split(
    bundle: &TautBundle,
    dir: &std::path::Path,
    dry_run: bool,
    json_mode: bool,
) -> Result<String, String> {
    let split =
        split_bundle_by_skills(bundle).map_err(|err| format!("bundle split failed: {err}"))?;

    if !dry_run {
        fs::create_dir_all(dir).map_err(|err| {
            format!(
                "failed to create split directory '{}': {err}",
                dir.display()
            )
        })?;
    }

    let mut written: Vec<(String, String, u32, ExtractStats)> = Vec::with_capacity(split.len());
    for (skill, artifact) in split {
        let dest = dir.join(format!("{skill}.taut"));
        if !dry_run {
            fs::write(&dest, &artifact.bytes).map_err(|err| {
                format!("failed to write split bundle '{}': {err}", dest.display())
            })?;
        }
        let dest_str = dest.to_string_lossy().replace('\\', "/");
        let crc = crc32(&artifact.bytes);
        written.push((skill, dest_str, crc, artifact.stats));
    }

    if json_mode {
        let mut items = String::new();
        for (idx, (skill, path, crc, stats)) in written.iter().enumerate() {
            if idx > 0 {
                items.push(',');
            }
            let _ = write!(
                items,
                "{{\"skill\":\"{}\",\"output\":\"{}\",\"crc32\":\"0x{:08x}\",\"bytes\":{},\"nodes\":{},\"shards\":{},\"tools\":{},\"vectors\":{}}}",
                escape_json(skill),
                escape_json(path),
                crc,
                stats.bytes_after,
                stats.nodes_after,
                stats.shards_after,
                stats.tools_after,
                stats.vectors_after,
            );
        }
        Ok(format!(
            "{{\"mode\":\"split\",\"status\":\"{}\",\"source_bundle\":\"{}\",\"idle_context_tokens\":{},\"count\":{},\"bundles\":[{}]}}",
            if dry_run { "dry_run" } else { "written" },
            escape_json(&bundle.metadata().bundle_name),
            IDLE_CONTEXT_TOKENS,
            written.len(),
            items
        ))
    } else {
        let mut out = String::new();
        let mode = if dry_run { "DRY-RUN" } else { "WRITTEN" };
        let _ = writeln!(
            out,
            "TAUT EXTRACT SPLIT: {mode} ({} -> {} skills | Idle context: {} tokens)",
            bundle.metadata().bundle_name,
            written.len(),
            IDLE_CONTEXT_TOKENS
        );
        for (skill, path, crc, stats) in &written {
            let _ = writeln!(
                out,
                "  - {skill}: {path} ({} bytes, nodes={}, shards={}, tools={}, vectors={}, CRC32=0x{crc:08x})",
                stats.bytes_after,
                stats.nodes_after,
                stats.shards_after,
                stats.tools_after,
                stats.vectors_after
            );
        }
        Ok(out.trim_end().to_string())
    }
}

fn render_single_human(
    artifact: &ExtractArtifact,
    dry_run: bool,
    out_path: Option<&str>,
    out_crc: u32,
) -> String {
    let meta = artifact.bundle.metadata();
    let stats = &artifact.stats;
    let mut out = String::new();
    let mode = if dry_run { "DRY-RUN" } else { "WRITTEN" };
    let _ = writeln!(
        out,
        "TAUT EXTRACT: {mode} ({} v{})",
        meta.bundle_name, meta.bundle_version
    );
    if let Some(p) = out_path {
        let _ = writeln!(out, "Output: {p} | CRC32: 0x{out_crc:08x}");
    } else {
        let _ = writeln!(out, "Projected CRC32: 0x{out_crc:08x}");
    }
    let _ = writeln!(
        out,
        "Skills: {} | Entry nodes: {:?} | Idle context: {} tokens",
        meta.skill_names.join(", "),
        artifact.selected_entry_nodes,
        IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(
        out,
        "Size: {} -> {} bytes (saved {} bytes) | Nodes: {}->{} | Shards: {}->{} | Tools: {}->{} | Vectors: {}->{}",
        stats.bytes_before,
        stats.bytes_after,
        stats.bytes_saved(),
        stats.nodes_before,
        stats.nodes_after,
        stats.shards_before,
        stats.shards_after,
        stats.tools_before,
        stats.tools_after,
        stats.vectors_before,
        stats.vectors_after
    );
    out.trim_end().to_string()
}

fn render_single_json(
    artifact: &ExtractArtifact,
    dry_run: bool,
    out_path: Option<&str>,
    out_crc: u32,
) -> String {
    let meta = artifact.bundle.metadata();
    let stats = &artifact.stats;
    let out_json = match out_path {
        Some(p) => format!("\"{}\"", escape_json(p)),
        None => "null".to_string(),
    };
    let skills_json: Vec<String> = meta
        .skill_names
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();
    let entries_json: Vec<String> = artifact
        .selected_entry_nodes
        .iter()
        .map(|n| n.to_string())
        .collect();
    format!(
        "{{\"mode\":\"extract\",\"status\":\"{}\",\"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\
         \"skills\":[{}],\"entry_nodes\":[{}],\"output\":{},\"output_crc32\":\"0x{:08x}\",\
         \"idle_context_tokens\":{},\"bytes_before\":{},\"bytes_after\":{},\"bytes_saved\":{},\
         \"nodes_before\":{},\"nodes_after\":{},\"shards_before\":{},\"shards_after\":{},\
         \"tools_before\":{},\"tools_after\":{},\"vectors_before\":{},\"vectors_after\":{}}}",
        if dry_run { "dry_run" } else { "written" },
        escape_json(&meta.bundle_name),
        escape_json(&meta.bundle_version),
        skills_json.join(","),
        entries_json.join(","),
        out_json,
        out_crc,
        IDLE_CONTEXT_TOKENS,
        stats.bytes_before,
        stats.bytes_after,
        stats.bytes_saved(),
        stats.nodes_before,
        stats.nodes_after,
        stats.shards_before,
        stats.shards_after,
        stats.tools_before,
        stats.tools_after,
        stats.vectors_before,
        stats.vectors_after
    )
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
