use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{SideEffectClass, TautBundle, IDLE_CONTEXT_TOKENS};

const RELEASE_NOTES_USAGE: &str = "\
USAGE:
    taut release-notes <OLD.taut> <NEW.taut> [OPTIONS]

OPTIONS:
    -o, --output <FILE>        Write generated Markdown release notes to FILE instead of stdout
    -h, --help                 Print help information";

/// Executes `taut release-notes <OLD.taut> <NEW.taut> [OPTIONS]`.
pub fn cmd_release_notes(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(RELEASE_NOTES_USAGE.to_string());
    }

    let mut pos_args: Vec<PathBuf> = Vec::new();
    let mut output_path: Option<PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--output".to_string())?;
                output_path = Some(PathBuf::from(val));
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut release-notes'"));
            }
            pos => pos_args.push(PathBuf::from(pos)),
        }
        i += 1;
    }

    if pos_args.len() != 2 {
        return Err(
            "taut release-notes requires exactly two bundle paths: <OLD.taut> <NEW.taut>"
                .to_string(),
        );
    }

    let old_raw = fs::read(&pos_args[0])
        .map_err(|err| format!("failed to read '{}': {err}", pos_args[0].display()))?;
    let new_raw = fs::read(&pos_args[1])
        .map_err(|err| format!("failed to read '{}': {err}", pos_args[1].display()))?;

    let old_bundle = TautBundle::decode(&old_raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", pos_args[0].display()))?;
    let new_bundle = TautBundle::decode(&new_raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", pos_args[1].display()))?;

    let md = render_release_notes(&old_bundle, old_raw.len(), &new_bundle, new_raw.len());

    if let Some(out_path) = output_path {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!("failed to create directory '{}': {err}", parent.display())
                })?;
            }
        }
        fs::write(&out_path, &md)
            .map_err(|err| format!("failed to write '{}': {err}", out_path.display()))?;
        Ok(format!(
            "wrote release notes ({} bytes) to {}",
            md.len(),
            out_path.display()
        ))
    } else {
        Ok(md)
    }
}

fn effect_rank(c: SideEffectClass) -> u8 {
    match c {
        SideEffectClass::ReadOnly => 0,
        SideEffectClass::IdempotentWrite => 1,
        SideEffectClass::StateMutating => 2,
        SideEffectClass::ExternalIrreversible => 3,
    }
}

fn effect_name(c: SideEffectClass) -> &'static str {
    match c {
        SideEffectClass::ReadOnly => "ReadOnly",
        SideEffectClass::IdempotentWrite => "IdempotentWrite",
        SideEffectClass::StateMutating => "StateMutating",
        SideEffectClass::ExternalIrreversible => "ExternalIrreversible",
    }
}

fn signed_delta(old_v: usize, new_v: usize) -> String {
    let diff = new_v as isize - old_v as isize;
    if diff > 0 {
        format!("+{diff}")
    } else {
        format!("{diff}")
    }
}

fn render_release_notes(
    old_b: &TautBundle,
    old_bytes: usize,
    new_b: &TautBundle,
    new_bytes: usize,
) -> String {
    let os = old_b.summary();
    let ns = new_b.summary();

    let old_tools: BTreeMap<&str, SideEffectClass> = old_b
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t.side_effect_class))
        .collect();
    let new_tools: BTreeMap<&str, SideEffectClass> = new_b
        .tools()
        .tools()
        .iter()
        .map(|t| (t.name.as_str(), t.side_effect_class))
        .collect();

    let mut added_tools: Vec<(&str, SideEffectClass)> = Vec::new();
    let mut removed_tools: Vec<(&str, SideEffectClass)> = Vec::new();
    let mut escalated_tools: Vec<(&str, SideEffectClass, SideEffectClass)> = Vec::new();

    for (&name, &cls) in &new_tools {
        match old_tools.get(name) {
            None => added_tools.push((name, cls)),
            Some(&old_cls) if effect_rank(cls) > effect_rank(old_cls) => {
                escalated_tools.push((name, old_cls, cls));
            }
            _ => {}
        }
    }
    for (&name, &cls) in &old_tools {
        if !new_tools.contains_key(name) {
            removed_tools.push((name, cls));
        }
    }

    let mut breaking_reasons = Vec::new();
    if !removed_tools.is_empty() {
        breaking_reasons.push(format!("{} tool(s) removed", removed_tools.len()));
    }
    if !escalated_tools.is_empty() {
        breaking_reasons.push(format!(
            "{} tool(s) escalated side-effect class",
            escalated_tools.len()
        ));
    }
    let verdict = if breaking_reasons.is_empty() {
        "COMPATIBLE"
    } else {
        "REVIEW_REQUIRED"
    };

    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Release Notes: {} v{} -> v{}\n",
        ns.bundle_name, os.bundle_version, ns.bundle_version
    );
    let _ = writeln!(out, "**Upgrade Safety Verdict:** `{verdict}`\n");
    if !breaking_reasons.is_empty() {
        for r in &breaking_reasons {
            let _ = writeln!(out, "- {r}");
        }
        out.push('\n');
    }

    let _ = writeln!(out, "## Footprint & Structure Delta\n");
    let _ = writeln!(out, "| Metric | Old | New | Delta |");
    let _ = writeln!(out, "| --- | --- | --- | --- |");
    let _ = writeln!(
        out,
        "| Bundle Size (bytes) | {} | {} | {} |",
        old_bytes,
        new_bytes,
        signed_delta(old_bytes, new_bytes)
    );
    let _ = writeln!(
        out,
        "| Idle Context Tokens | {} | {} | 0 (invariant: {}) |",
        os.idle_context_tokens, ns.idle_context_tokens, IDLE_CONTEXT_TOKENS
    );
    let _ = writeln!(
        out,
        "| Graph Nodes | {} | {} | {} |",
        os.node_count,
        ns.node_count,
        signed_delta(os.node_count, ns.node_count)
    );
    let _ = writeln!(
        out,
        "| Prompt Shards | {} | {} | {} |",
        os.shard_count,
        ns.shard_count,
        signed_delta(os.shard_count, ns.shard_count)
    );
    let _ = writeln!(
        out,
        "| Max Shard Tokens | {} | {} | {} |",
        os.max_shard_tokens,
        ns.max_shard_tokens,
        signed_delta(os.max_shard_tokens as usize, ns.max_shard_tokens as usize)
    );
    let _ = writeln!(
        out,
        "| Tools | {} | {} | {} |",
        os.tool_count,
        ns.tool_count,
        signed_delta(os.tool_count, ns.tool_count)
    );
    let _ = writeln!(
        out,
        "| Quantized Vectors | {} | {} | {} |\n",
        old_b.vectors().entries().len(),
        new_b.vectors().entries().len(),
        signed_delta(
            old_b.vectors().entries().len(),
            new_b.vectors().entries().len()
        )
    );

    let _ = writeln!(out, "## Tool Contract Changes\n");
    if added_tools.is_empty() && removed_tools.is_empty() && escalated_tools.is_empty() {
        let _ = writeln!(
            out,
            "- No tool contract additions, removals, or side-effect escalations."
        );
    } else {
        for (name, cls) in &added_tools {
            let _ = writeln!(out, "- **Added:** `{name}` ({})", effect_name(*cls));
        }
        for (name, cls) in &removed_tools {
            let _ = writeln!(out, "- **Removed:** `{name}` ({})", effect_name(*cls));
        }
        for (name, old_c, new_c) in &escalated_tools {
            let _ = writeln!(
                out,
                "- **Escalated:** `{name}` ({} -> {})",
                effect_name(*old_c),
                effect_name(*new_c)
            );
        }
    }

    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_delta_formats_signs() {
        assert_eq!(signed_delta(10, 15), "+5");
        assert_eq!(signed_delta(10, 10), "0");
        assert_eq!(signed_delta(10, 4), "-6");
    }
}
