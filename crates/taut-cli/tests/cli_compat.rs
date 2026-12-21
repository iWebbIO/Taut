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
    let dir = std::env::temp_dir().join(format!("taut_cli_compat_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_compat_verifies_additive_upgrades_and_blocks_breaking_regressions() {
    let dir = temp_dir("upgrade");
    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/multi-skill");
    let billing = examples.join("billing_refund.taut.toml");
    let git = examples.join("git_release.taut.toml");
    let v1_path = dir.join("v1.taut");
    let v2_path = dir.join("v2.taut");

    let c1 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing.to_str().expect("billing"),
            "-o",
            v1_path.to_str().expect("v1"),
            "--name",
            "ops",
            "--version",
            "1.0.0",
        ])
        .output()
        .expect("compile v1");
    assert!(c1.status.success());

    let c2 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            billing.to_str().expect("billing"),
            git.to_str().expect("git"),
            "-o",
            v2_path.to_str().expect("v2"),
            "--name",
            "ops",
            "--version",
            "1.1.0",
        ])
        .output()
        .expect("compile v2");
    assert!(c2.status.success());

    // 1. Additive upgrade v1 -> v2 passes in JSON mode
    let ok = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compat",
            v1_path.to_str().expect("v1"),
            v2_path.to_str().expect("v2"),
            "--json",
        ])
        .output()
        .expect("compat ok");
    assert!(
        ok.status.success(),
        "additive compat failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let ok_stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(ok_stdout.contains(r#""compatible":true"#));
    assert!(ok_stdout.contains(r#""git_release""#));

    // 2. Breaking downgrade v2 -> v1 fails and reports removed_skill + removed_tool + dropped_root_target
    let breaking = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compat",
            v2_path.to_str().expect("v2"),
            v1_path.to_str().expect("v1"),
        ])
        .output()
        .expect("compat breaking");
    assert!(!breaking.status.success());
    let stderr = String::from_utf8(breaking.stderr).expect("utf8");
    assert!(stderr.contains("TAUT COMPAT: INCOMPATIBLE"));
    assert!(stderr.contains("removed_skill"));
    assert!(stderr.contains("removed_tool"));

    let _ = fs::remove_dir_all(&dir);
}
