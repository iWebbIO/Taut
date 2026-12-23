use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use taut_format::{crc32, TautBundle, IDLE_CONTEXT_TOKENS};

const ATTEST_VERIFY_USAGE: &str = "\
USAGE:
    taut attest-verify <BUNDLE.taut> [OPTIONS]

OPTIONS:
    --lock <LOCK.toml>         Verify bundle CRC32 and SHA-256 against a taut lockfile
    --index <INDEX.json>       Verify bundle SHA-256 and byte size against a registry index
    --sbom <SBOM.json>         Verify bundle metadata and SHA-256 against a CycloneDX/JSON SBOM
    --json                     Emit deterministic JSON cross-artifact attestation report
    -h, --help                 Print help information";

#[derive(Debug, Clone)]
struct ArtifactCheck {
    artifact_kind: String,
    path: String,
    passed: bool,
    detail: String,
}

#[derive(Debug, Clone)]
struct AttestVerifyReport {
    bundle_name: String,
    bundle_version: String,
    bundle_bytes: usize,
    bundle_crc32: u32,
    bundle_sha256: String,
    checks: Vec<ArtifactCheck>,
    passed: bool,
}

/// Executes `taut attest-verify <BUNDLE.taut> [OPTIONS]`.
pub fn cmd_attest_verify(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(ATTEST_VERIFY_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut lock_path: Option<PathBuf> = None;
    let mut index_path: Option<PathBuf> = None;
    let mut sbom_path: Option<PathBuf> = None;
    let mut json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--lock" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --lock".to_string())?;
                lock_path = Some(PathBuf::from(val));
            }
            "--index" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --index".to_string())?;
                index_path = Some(PathBuf::from(val));
            }
            "--sbom" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --sbom".to_string())?;
                sbom_path = Some(PathBuf::from(val));
            }
            "--json" => json = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut attest-verify'"));
            }
            pos => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{pos}' for 'taut attest-verify'"
                    ));
                }
                bundle_path = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let bpath = bundle_path
        .ok_or_else(|| "taut attest-verify requires a <BUNDLE.taut> path".to_string())?;
    if lock_path.is_none() && index_path.is_none() && sbom_path.is_none() {
        return Err(
            "taut attest-verify requires at least one of --lock, --index, or --sbom".to_string(),
        );
    }

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("invalid bundle '{}': {err}", bpath.display()))?;

    let actual_crc32 = crc32(&raw);
    let actual_crc_hex = format!("0x{actual_crc32:08x}");
    let actual_sha256 = sha256_hex(&raw);
    let actual_bytes = raw.len();
    let bname = bundle.metadata().bundle_name.clone();
    let bver = bundle.metadata().bundle_version.clone();

    let mut checks: Vec<ArtifactCheck> = Vec::new();

    if let Some(lp) = lock_path {
        let content = fs::read_to_string(&lp)
            .map_err(|err| format!("failed to read lockfile '{}': {err}", lp.display()))?;
        let has_sha = content.contains(&actual_sha256);
        let has_crc = content.to_ascii_lowercase().contains(&actual_crc_hex);
        let ok = has_sha && has_crc;
        let detail = if ok {
            format!("matched lockfile crc32={actual_crc_hex} and sha256")
        } else {
            format!(
                "lockfile mismatch (sha256_match={has_sha}, crc32_match={has_crc} for {actual_crc_hex})"
            )
        };
        checks.push(ArtifactCheck {
            artifact_kind: "lockfile".to_string(),
            path: lp.display().to_string(),
            passed: ok,
            detail,
        });
    }

    if let Some(ip) = index_path {
        let content = fs::read_to_string(&ip)
            .map_err(|err| format!("failed to read registry index '{}': {err}", ip.display()))?;
        let has_sha = content.contains(&actual_sha256);
        let has_bytes = content.contains(&format!("\"bytes\":{actual_bytes}"));
        let ok = has_sha && has_bytes;
        let detail = if ok {
            format!("matched registry index sha256 and bytes={actual_bytes}")
        } else {
            format!(
                "registry index mismatch (sha256_match={has_sha}, bytes_match={has_bytes} for {actual_bytes} B)"
            )
        };
        checks.push(ArtifactCheck {
            artifact_kind: "registry_index".to_string(),
            path: ip.display().to_string(),
            passed: ok,
            detail,
        });
    }

    if let Some(sp) = sbom_path {
        let content = fs::read_to_string(&sp)
            .map_err(|err| format!("failed to read SBOM '{}': {err}", sp.display()))?;
        let has_sha = content.contains(&actual_sha256);
        let has_name = content.contains(&bname);
        let has_ver = content.contains(&bver);
        let ok = has_sha && has_name && has_ver;
        let detail = if ok {
            format!("matched SBOM name={bname}, version={bver}, and sha256")
        } else {
            format!("SBOM mismatch (sha256_match={has_sha}, name_match={has_name}, version_match={has_ver})")
        };
        checks.push(ArtifactCheck {
            artifact_kind: "sbom".to_string(),
            path: sp.display().to_string(),
            passed: ok,
            detail,
        });
    }

    let passed = checks.iter().all(|c| c.passed);
    let report = AttestVerifyReport {
        bundle_name: bname,
        bundle_version: bver,
        bundle_bytes: actual_bytes,
        bundle_crc32: actual_crc32,
        bundle_sha256: actual_sha256,
        checks,
        passed,
    };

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

fn render_text(r: &AttestVerifyReport) -> String {
    let mut out = String::new();
    let verdict = if r.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "taut attest-verify: {} v{} ({} B, crc32=0x{:08x}) | checks={} | verdict={}",
        r.bundle_name,
        r.bundle_version,
        r.bundle_bytes,
        r.bundle_crc32,
        r.checks.len(),
        verdict
    );
    let _ = writeln!(out, "  sha256: {}", r.bundle_sha256);
    for c in &r.checks {
        let st = if c.passed { "OK" } else { "FAIL" };
        let _ = writeln!(
            out,
            "  [{st}] {} ({}): {}",
            c.artifact_kind, c.path, c.detail
        );
    }
    out.trim_end().to_string()
}

fn render_json(r: &AttestVerifyReport) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\"bundle_name\":{},\"bundle_version\":{},\"bundle_bytes\":{},\"bundle_crc32\":\"0x{:08x}\",\"bundle_sha256\":{},\"idle_context_tokens\":{},\"passed\":{},\"checks\":[",
        json_str(&r.bundle_name),
        json_str(&r.bundle_version),
        r.bundle_bytes,
        r.bundle_crc32,
        json_str(&r.bundle_sha256),
        IDLE_CONTEXT_TOKENS,
        r.passed,
    );
    for (idx, c) in r.checks.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"artifact_kind\":{},\"path\":{},\"passed\":{},\"detail\":{}}}",
            json_str(&c.artifact_kind),
            json_str(&c.path),
            c.passed,
            json_str(&c.detail),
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
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut buf = data.to_vec();
    buf.push(0x80);
    while (buf.len() % 64) != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in buf.chunks_exact(64) {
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
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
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
    fn sha256_matches_standard_empty_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
