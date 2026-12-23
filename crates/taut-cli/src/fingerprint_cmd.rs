use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{TautBundle, IDLE_CONTEXT_TOKENS};

const FINGERPRINT_USAGE: &str = "\
USAGE:
    taut fingerprint <BUNDLE.taut>... [OPTIONS]

OPTIONS:
    --json                     Emit deterministic JSON section fingerprint report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct BundleFingerprint {
    path: String,
    bundle_name: String,
    bundle_version: String,
    bytes: usize,
    bundle_sha256: String,
    sections: BTreeMap<&'static str, String>,
}

#[derive(Debug, Clone)]
struct SharedSection {
    section: &'static str,
    sha256: String,
    bundles: Vec<String>,
}

/// Executes `taut fingerprint <BUNDLE.taut>... [OPTIONS]`.
pub fn cmd_fingerprint(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(FINGERPRINT_USAGE.to_string());
    }

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut json = false;

    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut fingerprint'"));
            }
            pos => paths.push(PathBuf::from(pos)),
        }
    }

    if paths.is_empty() {
        return Err("taut fingerprint requires at least one <BUNDLE.taut> path".to_string());
    }

    let mut fingerprints = Vec::with_capacity(paths.len());
    for p in &paths {
        let raw = fs::read(p).map_err(|err| format!("failed to read '{}': {err}", p.display()))?;
        let bundle = TautBundle::decode(&raw)
            .map_err(|err| format!("invalid bundle '{}': {err}", p.display()))?;

        let mut sections: BTreeMap<&'static str, String> = BTreeMap::new();
        let meta_bytes = bundle
            .metadata()
            .encode()
            .map_err(|err| format!("failed to encode metadata: {err}"))?;
        let shard_bytes = bundle
            .shards()
            .encode()
            .map_err(|err| format!("failed to encode shards: {err}"))?;
        let tool_bytes = bundle
            .tools()
            .encode()
            .map_err(|err| format!("failed to encode tools: {err}"))?;
        let vec_bytes = bundle
            .vectors()
            .encode()
            .map_err(|err| format!("failed to encode vectors: {err}"))?;
        let graph_bytes = bundle
            .graph()
            .encode()
            .map_err(|err| format!("failed to encode graph: {err}"))?;

        sections.insert("metadata", sha256_hex(&meta_bytes));
        sections.insert("shards", sha256_hex(&shard_bytes));
        sections.insert("tools", sha256_hex(&tool_bytes));
        sections.insert("vectors", sha256_hex(&vec_bytes));
        sections.insert("graph", sha256_hex(&graph_bytes));

        fingerprints.push(BundleFingerprint {
            path: p.display().to_string(),
            bundle_name: bundle.metadata().bundle_name.clone(),
            bundle_version: bundle.metadata().bundle_version.clone(),
            bytes: raw.len(),
            bundle_sha256: sha256_hex(&raw),
            sections,
        });
    }

    let shared = find_shared_sections(&fingerprints);

    if json {
        Ok(render_json(&fingerprints, &shared))
    } else {
        Ok(render_text(&fingerprints, &shared))
    }
}

fn find_shared_sections(fps: &[BundleFingerprint]) -> Vec<SharedSection> {
    if fps.len() < 2 {
        return Vec::new();
    }
    let mut groups: BTreeMap<(&'static str, String), Vec<String>> = BTreeMap::new();
    for fp in fps {
        let label = format!("{}@{}", fp.bundle_name, fp.bundle_version);
        for (&sec, hash) in &fp.sections {
            groups
                .entry((sec, hash.clone()))
                .or_default()
                .push(label.clone());
        }
    }
    let mut shared = Vec::new();
    for ((section, sha256), bundles) in groups {
        if bundles.len() >= 2 {
            shared.push(SharedSection {
                section,
                sha256,
                bundles,
            });
        }
    }
    shared
}

fn render_text(fps: &[BundleFingerprint], shared: &[SharedSection]) -> String {
    let mut out = String::new();
    for fp in fps {
        let _ = writeln!(
            out,
            "taut fingerprint: {} v{} ({} B) sha256={}",
            fp.bundle_name, fp.bundle_version, fp.bytes, fp.bundle_sha256
        );
        for (sec, hash) in &fp.sections {
            let _ = writeln!(out, "  {:10} {}", sec, hash);
        }
    }
    if !shared.is_empty() {
        let _ = writeln!(out, "shared sections ({}):", shared.len());
        for s in shared {
            let _ = writeln!(
                out,
                "  {:10} {} -> [{}]",
                s.section,
                &s.sha256[..16],
                s.bundles.join(", ")
            );
        }
    }
    out.trim_end().to_string()
}

fn render_json(fps: &[BundleFingerprint], shared: &[SharedSection]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_count\":{},\"idle_context_tokens\":{},\"shared_section_count\":{},\"bundles\":[",
        fps.len(),
        IDLE_CONTEXT_TOKENS,
        shared.len()
    );
    for (idx, fp) in fps.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"path\":{},\"bundle_name\":{},\"bundle_version\":{},\"bytes\":{},\"bundle_sha256\":{},\"sections\":{{",
            json_str(&fp.path),
            json_str(&fp.bundle_name),
            json_str(&fp.bundle_version),
            fp.bytes,
            json_str(&fp.bundle_sha256),
        );
        for (sidx, (sec, hash)) in fp.sections.iter().enumerate() {
            if sidx > 0 {
                out.push(',');
            }
            let _ = write!(out, "{}:{}", json_str(sec), json_str(hash));
        }
        out.push_str("}}");
    }
    out.push_str("],\"shared_sections\":[");
    for (idx, s) in shared.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"section\":{},\"sha256\":{},\"bundles\":[",
            json_str(s.section),
            json_str(&s.sha256),
        );
        for (bidx, b) in s.bundles.iter().enumerate() {
            if bidx > 0 {
                out.push(',');
            }
            out.push_str(&json_str(b));
        }
        out.push_str("]}");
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

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut hex = String::with_capacity(64);
    for word in h {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
