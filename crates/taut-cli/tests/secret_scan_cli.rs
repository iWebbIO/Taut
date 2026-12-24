use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_secret_scan_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn secret_scan_passes_on_clean_bundle_and_catches_embedded_bearer_token() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let clean_bundle = dir.join("clean.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");

    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "clean-ops",
            "--version",
            "2.7.0",
            "-o",
            clean_bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile clean")
        .success());

    let ok = Command::new(bin)
        .args(["secret-scan", clean_bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("secret-scan clean");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));
    assert!(stdout.contains("\"finding_count\":0"));
    assert!(stdout.contains("\"idle_context_tokens\":0"));

    // Build a manifest with a synthetic bearer token embedded in a shard
    let leaky_manifest = dir.join("leaky.taut.toml");
    let orig = fs::read_to_string(&m1).expect("read manifest");
    let synthetic = format!("prompt = \"Use header Bearer {} ", "z".repeat(24));
    let mutated = orig.replacen("prompt = \"", &synthetic, 1);
    fs::write(&leaky_manifest, mutated).expect("write leaky manifest");

    let leaky_bundle = dir.join("leaky.taut");
    assert!(Command::new(bin)
        .args([
            "compile",
            leaky_manifest.to_str().unwrap(),
            "--name",
            "leaky-ops",
            "--version",
            "2.7.0",
            "-o",
            leaky_bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile leaky")
        .success());

    let fail = Command::new(bin)
        .args(["secret-scan", leaky_bundle.to_str().unwrap(), "--json"])
        .output()
        .expect("secret-scan leaky");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("\"passed\":false"));
    assert!(stderr.contains("\"rule\":\"bearer_token\""));

    let _ = fs::remove_dir_all(&dir);
}
