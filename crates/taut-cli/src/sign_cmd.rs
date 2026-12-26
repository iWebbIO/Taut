use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use taut_format::{crc32, TautBundle, IDLE_CONTEXT_TOKENS};

use crate::lock_cmd::{sha256_bytes, sha256_hex};

const SIG_VERSION: u32 = 1;
const SIG_ALGORITHM: &str = "hmac-sha256";

const SIGN_USAGE: &str = "\
USAGE:
    taut sign <BUNDLE.taut> (--key-file <FILE> | --key-env <VAR>) [OPTIONS]

OPTIONS:
    --key-file <FILE>     Read HMAC-SHA256 signing key bytes from file
    --key-env <VAR>       Read HMAC-SHA256 signing key from environment variable
    -o, --out <FILE>      Output detached signature path (default: <BUNDLE.taut>.sig)
    --key-id <ID>         Logical key identifier recorded in signature (default: default)
    --signer <NAME>       Signer identity recorded in provenance envelope (default: unknown)
    --json                Emit machine-readable JSON signing report
    -h, --help            Print help information";

/// Detached HMAC-SHA256 provenance signature envelope for a `.taut` bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSignature {
    pub sig_version: u32,
    pub algorithm: String,
    pub key_id: String,
    pub signer: String,
    pub bundle_name: String,
    pub bundle_version: String,
    pub bundle_bytes: usize,
    pub bundle_crc32: u32,
    pub bundle_sha256: String,
    pub signature: String,
}

impl BundleSignature {
    /// Builds a deterministic HMAC-SHA256 detached signature over bundle bytes and provenance metadata.
    pub fn sign(
        bundle: &TautBundle,
        raw_bytes: &[u8],
        key: &[u8],
        key_id: impl Into<String>,
        signer: impl Into<String>,
    ) -> Result<Self, String> {
        if key.is_empty() {
            return Err("HMAC signing key must not be empty".to_string());
        }
        let key_id = key_id.into();
        let signer = signer.into();
        if key_id.trim().is_empty() || key_id.contains('\n') || key_id.contains('"') {
            return Err(
                "invalid --key-id (must be non-empty without newlines or quotes)".to_string(),
            );
        }
        if signer.trim().is_empty() || signer.contains('\n') || signer.contains('"') {
            return Err(
                "invalid --signer (must be non-empty without newlines or quotes)".to_string(),
            );
        }

        let meta = bundle.metadata();
        let bundle_crc32 = crc32(raw_bytes);
        let bundle_sha256 = sha256_hex(raw_bytes);

        let mut env = Self {
            sig_version: SIG_VERSION,
            algorithm: SIG_ALGORITHM.to_string(),
            key_id,
            signer,
            bundle_name: meta.bundle_name.clone(),
            bundle_version: meta.bundle_version.clone(),
            bundle_bytes: raw_bytes.len(),
            bundle_crc32,
            bundle_sha256,
            signature: String::new(),
        };
        let payload = env.canonical_payload();
        env.signature = hmac_sha256_hex(key, payload.as_bytes());
        Ok(env)
    }

    /// Verifies that this signature matches the decoded bundle, raw bytes, and HMAC key.
    pub fn verify(&self, bundle: &TautBundle, raw_bytes: &[u8], key: &[u8]) -> Result<(), String> {
        if key.is_empty() {
            return Err("HMAC verification key must not be empty".to_string());
        }
        if self.sig_version != SIG_VERSION {
            return Err(format!(
                "unsupported signature version {} (expected {SIG_VERSION})",
                self.sig_version
            ));
        }
        if self.algorithm != SIG_ALGORITHM {
            return Err(format!(
                "unsupported signature algorithm '{}' (expected '{SIG_ALGORITHM}')",
                self.algorithm
            ));
        }

        let meta = bundle.metadata();
        if self.bundle_name != meta.bundle_name {
            return Err(format!(
                "signature bundle_name '{}' does not match bundle '{}'",
                self.bundle_name, meta.bundle_name
            ));
        }
        if self.bundle_version != meta.bundle_version {
            return Err(format!(
                "signature bundle_version '{}' does not match bundle '{}'",
                self.bundle_version, meta.bundle_version
            ));
        }
        if self.bundle_bytes != raw_bytes.len() {
            return Err(format!(
                "signature bundle_bytes {} does not match actual {} bytes",
                self.bundle_bytes,
                raw_bytes.len()
            ));
        }
        let actual_crc = crc32(raw_bytes);
        if self.bundle_crc32 != actual_crc {
            return Err(format!(
                "signature bundle_crc32 0x{:08x} does not match actual 0x{:08x}",
                self.bundle_crc32, actual_crc
            ));
        }
        let actual_sha = sha256_hex(raw_bytes);
        if !constant_time_eq(self.bundle_sha256.as_bytes(), actual_sha.as_bytes()) {
            return Err("bundle SHA-256 digest does not match signature envelope".to_string());
        }

        let expected_sig = hmac_sha256_hex(key, self.canonical_payload().as_bytes());
        if !constant_time_eq(self.signature.as_bytes(), expected_sig.as_bytes()) {
            return Err(
                "HMAC-SHA256 signature verification failed (invalid key or tampered envelope)"
                    .to_string(),
            );
        }
        Ok(())
    }

    fn canonical_payload(&self) -> String {
        format!(
            "taut-sig-v{SIG_VERSION}\n\
             algorithm={}\n\
             key_id={}\n\
             signer={}\n\
             bundle_name={}\n\
             bundle_version={}\n\
             bundle_bytes={}\n\
             bundle_crc32=0x{:08x}\n\
             bundle_sha256={}\n",
            self.algorithm,
            self.key_id,
            self.signer,
            self.bundle_name,
            self.bundle_version,
            self.bundle_bytes,
            self.bundle_crc32,
            self.bundle_sha256
        )
    }

    /// Serializes the signature envelope into deterministic TOML format.
    pub fn to_toml(&self) -> String {
        format!(
            "# Taut detached bundle provenance signature (HMAC-SHA256)\n\
             sig_version = {}\n\
             algorithm = \"{}\"\n\
             key_id = \"{}\"\n\
             signer = \"{}\"\n\
             bundle_name = \"{}\"\n\
             bundle_version = \"{}\"\n\
             bundle_bytes = {}\n\
             bundle_crc32 = \"0x{:08x}\"\n\
             bundle_sha256 = \"{}\"\n\
             signature = \"{}\"\n",
            self.sig_version,
            self.algorithm,
            self.key_id,
            self.signer,
            self.bundle_name,
            self.bundle_version,
            self.bundle_bytes,
            self.bundle_crc32,
            self.bundle_sha256,
            self.signature
        )
    }

    /// Parses a `.taut.sig` TOML envelope.
    pub fn parse_toml(content: &str) -> Result<Self, String> {
        let mut sig_version: Option<u32> = None;
        let mut algorithm: Option<String> = None;
        let mut key_id: Option<String> = None;
        let mut signer: Option<String> = None;
        let mut bundle_name: Option<String> = None;
        let mut bundle_version: Option<String> = None;
        let mut bundle_bytes: Option<usize> = None;
        let mut bundle_crc32: Option<u32> = None;
        let mut bundle_sha256: Option<String> = None;
        let mut signature: Option<String> = None;

        for (idx, raw_line) in content.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                return Err(format!("signature line {line_no}: expected 'key = value'"));
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "sig_version" => {
                    sig_version =
                        Some(val.parse::<u32>().map_err(|_| {
                            format!("signature line {line_no}: invalid sig_version")
                        })?);
                }
                "algorithm" => algorithm = Some(unquote(val, line_no)?),
                "key_id" => key_id = Some(unquote(val, line_no)?),
                "signer" => signer = Some(unquote(val, line_no)?),
                "bundle_name" => bundle_name = Some(unquote(val, line_no)?),
                "bundle_version" => bundle_version = Some(unquote(val, line_no)?),
                "bundle_bytes" => {
                    bundle_bytes =
                        Some(val.parse::<usize>().map_err(|_| {
                            format!("signature line {line_no}: invalid bundle_bytes")
                        })?);
                }
                "bundle_crc32" => {
                    let s = unquote(val, line_no)?;
                    let hex = s.strip_prefix("0x").unwrap_or(&s);
                    bundle_crc32 =
                        Some(u32::from_str_radix(hex, 16).map_err(|_| {
                            format!("signature line {line_no}: invalid bundle_crc32")
                        })?);
                }
                "bundle_sha256" => bundle_sha256 = Some(unquote(val, line_no)?),
                "signature" => signature = Some(unquote(val, line_no)?),
                other => {
                    return Err(format!("signature line {line_no}: unknown field '{other}'"));
                }
            }
        }

        Ok(Self {
            sig_version: sig_version
                .ok_or_else(|| "missing sig_version in signature".to_string())?,
            algorithm: algorithm.ok_or_else(|| "missing algorithm in signature".to_string())?,
            key_id: key_id.ok_or_else(|| "missing key_id in signature".to_string())?,
            signer: signer.ok_or_else(|| "missing signer in signature".to_string())?,
            bundle_name: bundle_name
                .ok_or_else(|| "missing bundle_name in signature".to_string())?,
            bundle_version: bundle_version
                .ok_or_else(|| "missing bundle_version in signature".to_string())?,
            bundle_bytes: bundle_bytes
                .ok_or_else(|| "missing bundle_bytes in signature".to_string())?,
            bundle_crc32: bundle_crc32
                .ok_or_else(|| "missing bundle_crc32 in signature".to_string())?,
            bundle_sha256: bundle_sha256
                .ok_or_else(|| "missing bundle_sha256 in signature".to_string())?,
            signature: signature.ok_or_else(|| "missing signature field".to_string())?,
        })
    }
}

/// Executes `taut sign <BUNDLE.taut> (--key-file <FILE> | --key-env <VAR>) [OPTIONS]`.
pub fn cmd_sign(args: &[String]) -> Result<String, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(SIGN_USAGE.to_string());
    }

    let mut bundle_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut key_file: Option<PathBuf> = None;
    let mut key_env: Option<String> = None;
    let mut key_id = "default".to_string();
    let mut signer = "unknown".to_string();
    let mut json_mode = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--key-file" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --key-file".to_string())?;
                key_file = Some(PathBuf::from(val));
            }
            "--key-env" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --key-env".to_string())?;
                key_env = Some(val.clone());
            }
            "-o" | "--out" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            "--key-id" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --key-id".to_string())?;
                key_id = val.clone();
            }
            "--signer" => {
                idx += 1;
                let val = args
                    .get(idx)
                    .ok_or_else(|| "missing value for --signer".to_string())?;
                signer = val.clone();
            }
            "--json" => {
                json_mode = true;
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut sign'"));
            }
            positional => {
                if bundle_path.is_some() {
                    return Err(format!(
                        "unexpected extra argument '{positional}' for 'taut sign'"
                    ));
                }
                bundle_path = Some(PathBuf::from(positional));
            }
        }
        idx += 1;
    }

    let bpath = bundle_path.ok_or_else(|| {
        "taut sign requires a <BUNDLE.taut> path. Run 'taut sign --help'.".to_string()
    })?;
    let key_bytes = load_hmac_key(key_file.as_deref(), key_env.as_deref())?;

    let raw = fs::read(&bpath)
        .map_err(|err| format!("failed to read bundle '{}': {err}", bpath.display()))?;
    let bundle = TautBundle::decode(&raw)
        .map_err(|err| format!("cannot sign invalid bundle '{}': {err}", bpath.display()))?;

    let sig = BundleSignature::sign(&bundle, &raw, &key_bytes, key_id, signer)?;
    let sig_dest = out_path.unwrap_or_else(|| default_sig_path(&bpath));
    if let Some(parent) = sig_dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create signature directory '{}': {err}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(&sig_dest, sig.to_toml().as_bytes())
        .map_err(|err| format!("failed to write signature '{}': {err}", sig_dest.display()))?;

    let dest_str = sig_dest.to_string_lossy().replace('\\', "/");
    if json_mode {
        Ok(format!(
            "{{\"status\":\"signed\",\"algorithm\":\"{}\",\"key_id\":\"{}\",\"signer\":\"{}\",\
             \"bundle_name\":\"{}\",\"bundle_version\":\"{}\",\"bundle_bytes\":{},\
             \"bundle_crc32\":\"0x{:08x}\",\"bundle_sha256\":\"{}\",\"signature\":\"{}\",\
             \"output\":\"{}\",\"idle_context_tokens\":{}}}",
            sig.algorithm,
            sig.key_id,
            sig.signer,
            sig.bundle_name,
            sig.bundle_version,
            sig.bundle_bytes,
            sig.bundle_crc32,
            sig.bundle_sha256,
            sig.signature,
            escape_json(&dest_str),
            IDLE_CONTEXT_TOKENS
        ))
    } else {
        Ok(format!(
            "TAUT SIGN: SIGNED ({} v{})\n\
             Output: {dest_str}\n\
             Algorithm: {} | Key ID: {} | Signer: {}\n\
             Bundle CRC32: 0x{:08x} | SHA-256: {}\n\
             Signature: {}",
            sig.bundle_name,
            sig.bundle_version,
            sig.algorithm,
            sig.key_id,
            sig.signer,
            sig.bundle_crc32,
            sig.bundle_sha256,
            sig.signature
        ))
    }
}

/// Returns the default detached signature path (`<bundle>.sig`).
pub(crate) fn default_sig_path(bundle_path: &Path) -> PathBuf {
    let mut os = bundle_path.as_os_str().to_os_string();
    os.push(".sig");
    PathBuf::from(os)
}

/// Loads raw HMAC key bytes from either a file or an environment variable (mutually exclusive).
pub(crate) fn load_hmac_key(
    key_file: Option<&Path>,
    key_env: Option<&str>,
) -> Result<Vec<u8>, String> {
    match (key_file, key_env) {
        (Some(_), Some(_)) => Err("specify only one of --key-file or --key-env".to_string()),
        (None, None) => {
            Err("HMAC key required: pass --key-file <FILE> or --key-env <VAR>".to_string())
        }
        (Some(path), None) => {
            let mut bytes = fs::read(path).map_err(|err| {
                format!("failed to read HMAC key file '{}': {err}", path.display())
            })?;
            while bytes.last() == Some(&b'\n') || bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            if bytes.is_empty() {
                return Err(format!("HMAC key file '{}' is empty", path.display()));
            }
            Ok(bytes)
        }
        (None, Some(var)) => {
            let val = env::var(var)
                .map_err(|_| format!("HMAC key environment variable '{var}' is not set"))?;
            let trimmed = val.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                return Err(format!("HMAC key environment variable '{var}' is empty"));
            }
            Ok(trimmed.as_bytes().to_vec())
        }
    }
}

/// Zero-dependency RFC 2104 HMAC-SHA256 returning lowercase 64-character hex.
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = sha256_bytes(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner_input = Vec::with_capacity(BLOCK_SIZE + message.len());
    inner_input.extend_from_slice(&ipad);
    inner_input.extend_from_slice(message);
    let inner_hash = sha256_bytes(&inner_input);

    let mut outer_input = Vec::with_capacity(BLOCK_SIZE + 32);
    outer_input.extend_from_slice(&opad);
    outer_input.extend_from_slice(&inner_hash);
    let mac = sha256_bytes(&outer_input);

    let mut hex = String::with_capacity(64);
    for byte in mac {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn unquote(val: &str, line_no: usize) -> Result<String, String> {
    if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
        Ok(val[1..val.len() - 1].to_string())
    } else {
        Err(format!(
            "signature line {line_no}: expected quoted string value"
        ))
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use taut_compiler::{compile_sources, CompileOptions};

    #[test]
    fn hmac_sha256_matches_rfc4231_test_vectors() {
        // RFC 4231 Test Case 1
        let key1 = [0x0bu8; 20];
        assert_eq!(
            hmac_sha256_hex(&key1, b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // RFC 4231 Test Case 2
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // RFC 4231 Test Case 3
        let key3 = [0xaau8; 20];
        let data3 = [0xddu8; 50];
        assert_eq!(
            hmac_sha256_hex(&key3, &data3),
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe"
        );
        // RFC 4231 Test Case 6 (key > 64-byte block size)
        let key6 = [0xaau8; 131];
        assert_eq!(
            hmac_sha256_hex(
                &key6,
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            ),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn signature_round_trip_and_tamper_detection() {
        let src = include_str!("../../../examples/multi-skill/billing_refund.taut.toml");
        let artifact =
            compile_sources(&[src], &CompileOptions::new("billing", "0.7.0")).expect("compile");
        let key = b"super-secret-ci-signing-key";

        let sig = BundleSignature::sign(
            &artifact.bundle,
            &artifact.bytes,
            key,
            "ci-k1",
            "release-bot",
        )
        .expect("sign");
        let toml = sig.to_toml();
        let parsed = BundleSignature::parse_toml(&toml).expect("parse toml");
        assert_eq!(parsed, sig);
        assert!(parsed
            .verify(&artifact.bundle, &artifact.bytes, key)
            .is_ok());

        // Wrong key fails
        assert!(parsed
            .verify(&artifact.bundle, &artifact.bytes, b"wrong-key")
            .is_err());

        // Tampered signer field fails
        let mut tampered_sig = parsed.clone();
        tampered_sig.signer = "attacker".to_string();
        assert!(tampered_sig
            .verify(&artifact.bundle, &artifact.bytes, key)
            .is_err());

        // Tampered bundle bytes fail
        let mut tampered_bytes = artifact.bytes.clone();
        tampered_bytes[0] ^= 0xff;
        assert!(parsed
            .verify(&artifact.bundle, &tampered_bytes, key)
            .is_err());
    }
}
