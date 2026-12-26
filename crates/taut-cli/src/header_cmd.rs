use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{BundleContainer, SectionKind, IDLE_CONTEXT_TOKENS};

const HEADER_USAGE: &str = "\
USAGE:
    taut header <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON binary header and directory report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct SectionRow {
    kind: &'static str,
    offset: u32,
    length: u32,
    item_count: u32,
    crc32: String,
}

#[derive(Debug, Clone)]
struct HeaderReport {
    magic_ascii: String,
    version_major: u16,
    version_minor: u16,
    flags: u32,
    section_count: u16,
    vector_dim: u16,
    entry_node_id: u32,
    payload_size: u32,
    total_bytes: usize,
    footer_crc32: String,
    sections: Vec<SectionRow>,
}

/// Executes `taut header <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_header(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(HEADER_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut header'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut header'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
    }

    let path =
        bundle_path.ok_or_else(|| "taut header requires a <BUNDLE.taut> path".to_string())?;
    let raw =
        fs::read(&path).map_err(|err| format!("failed to read '{}': {err}", path.display()))?;
    let container = BundleContainer::parse(&raw)
        .map_err(|err| format!("invalid bundle container '{}': {err}", path.display()))?;

    let report = build_header_report(&raw, &container);
    Ok(if json {
        render_json(&report)
    } else {
        render_text(&report)
    })
}

fn kind_name(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Metadata => "metadata",
        SectionKind::Shards => "shards",
        SectionKind::Tools => "tools",
        SectionKind::Graph => "graph",
        SectionKind::Vectors => "vectors",
    }
}

fn build_header_report(raw: &[u8], container: &BundleContainer<'_>) -> HeaderReport {
    let hdr = container.header();
    let magic_ascii = String::from_utf8_lossy(&raw[..4.min(raw.len())]).to_string();
    let footer_crc = if raw.len() >= 4 {
        let s = &raw[raw.len() - 4..];
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    } else {
        0
    };

    let sections = container
        .entries()
        .iter()
        .map(|e| SectionRow {
            kind: kind_name(e.kind),
            offset: e.offset,
            length: e.length,
            item_count: e.item_count,
            crc32: format!("{:08x}", e.crc32),
        })
        .collect();

    HeaderReport {
        magic_ascii,
        version_major: hdr.version_major,
        version_minor: hdr.version_minor,
        flags: hdr.flags,
        section_count: hdr.section_count,
        vector_dim: hdr.vector_dim,
        entry_node_id: hdr.entry_node_id,
        payload_size: hdr.payload_size,
        total_bytes: raw.len(),
        footer_crc32: format!("{footer_crc:08x}"),
        sections,
    }
}

fn render_text(r: &HeaderReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "taut header: magic={} | format=v{}.{} | total_bytes={} | payload_size={} | sections={} | vector_dim={} | entry_node={} | footer_crc32={} | idle_tokens={}",
        r.magic_ascii,
        r.version_major,
        r.version_minor,
        r.total_bytes,
        r.payload_size,
        r.section_count,
        r.vector_dim,
        r.entry_node_id,
        r.footer_crc32,
        IDLE_CONTEXT_TOKENS
    );
    for s in &r.sections {
        let _ = writeln!(
            out,
            "  {:<10} offset={:<6} length={:<6} items={:<4} crc32={}",
            s.kind, s.offset, s.length, s.item_count, s.crc32
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &HeaderReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"magic\":{},\"version_major\":{},\"version_minor\":{},\"flags\":{},\"section_count\":{},\"vector_dim\":{},\"entry_node_id\":{},\"payload_size\":{},\"total_bytes\":{},\"footer_crc32\":{},\"idle_context_tokens\":{},\"sections\":[",
        json_str(&r.magic_ascii),
        r.version_major,
        r.version_minor,
        r.flags,
        r.section_count,
        r.vector_dim,
        r.entry_node_id,
        r.payload_size,
        r.total_bytes,
        json_str(&r.footer_crc32),
        IDLE_CONTEXT_TOKENS
    );
    for (idx, s) in r.sections.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"kind\":{},\"offset\":{},\"length\":{},\"item_count\":{},\"crc32\":{}}}",
            json_str(s.kind),
            s.offset,
            s.length,
            s.item_count,
            json_str(&s.crc32)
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
    fn kind_name_maps_all_sections() {
        assert_eq!(kind_name(SectionKind::Metadata), "metadata");
        assert_eq!(kind_name(SectionKind::Vectors), "vectors");
    }
}
