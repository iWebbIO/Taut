#![forbid(unsafe_code)]
#![deny(warnings)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("taut_cli_catalog_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_catalog_indexes_split_bundles_detects_signatures_and_rejects_corrupt_files() {
    let dir = temp_dir("index");
    let bundles_dir = dir.join("bundles");
    let catalog_json = dir.join("taut-catalog.json");
    let key_path = dir.join("hmac.key");
    fs::write(&key_path, "catalog-signing-key\n").expect("write key");

    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let git = examples.join("git_release.taut.toml");
    let incident = examples.join("incident_triage.taut.toml");
    let suite_path = dir.join("ops-suite.taut");

    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing.to_str().expect("billing"),
            git.to_str().expect("git"),
            incident.to_str().expect("incident"),
            "-o",
            suite_path.to_str().expect("suite"),
            "--name",
            "ops-suite",
            "--version",
            "0.7.0",
        ])
        .output()
        .expect("compile");
    assert!(compile.status.success());

    let split = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "extract",
            suite_path.to_str().expect("suite"),
            "--split-dir",
            bundles_dir.to_str().expect("bundles dir"),
        ])
        .output()
        .expect("split");
    assert!(split.status.success());

    // Sign one bundle to verify has_signature detection.
    let sign = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sign",
            bundles_dir
                .join("billing_refund.taut")
                .to_str()
                .expect("billing"),
            "--key-file",
            key_path.to_str().expect("key"),
        ])
        .output()
        .expect("sign");
    assert!(sign.status.success());

    // 1. JSON catalog written to file.
    let cat_json = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "catalog",
            bundles_dir.to_str().expect("bundles dir"),
            "--json",
            "-o",
            catalog_json.to_str().expect("catalog json"),
        ])
        .output()
        .expect("catalog json");
    assert!(
        cat_json.status.success(),
        "catalog json failed: {}",
        String::from_utf8_lossy(&cat_json.stderr)
    );
    let json_text = fs::read_to_string(&catalog_json).expect("read catalog json");
    assert!(json_text.contains(r#""valid_bundles":3"#));
    assert!(json_text.contains(r#""idle_context_tokens":0"#));
    assert!(json_text.contains(r#""has_signature":true"#));

    // 2. Markdown catalog output.
    let cat_md = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "catalog",
            bundles_dir.to_str().expect("bundles dir"),
            "--format",
            "markdown",
        ])
        .output()
        .expect("catalog md");
    assert!(cat_md.status.success());
    let md_stdout = String::from_utf8(cat_md.stdout).expect("utf8");
    assert!(md_stdout.contains("# Taut Bundle Catalog"));
    assert!(md_stdout.contains("billing_refund.taut"));

    // 3. Corrupted bundle causes non-zero exit unless --allow-invalid is set.
    fs::write(bundles_dir.join("broken.taut"), b"corrupt").expect("write broken");
    let cat_fail = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["catalog", bundles_dir.to_str().expect("bundles dir")])
        .output()
        .expect("catalog fail");
    assert!(!cat_fail.status.success());

    let _ = fs::remove_dir_all(&dir);
}
