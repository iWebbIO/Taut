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
    let dir = std::env::temp_dir().join(format!("taut_cli_init_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_init_scaffolds_manifests_that_pass_strict_check_and_compile() {
    let dir = temp_dir("workflow");
    let single_path = dir.join("health_probe.taut.toml");
    let workflow_path = dir.join("release_audit.taut.toml");
    let bundle_path = dir.join("scaffolded.taut");

    // 1. Scaffold single-node manifest
    let init_single = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "init",
            "health_probe",
            "--template",
            "single",
            "--trigger",
            "probe kubernetes ingress health and check readiness",
            "-o",
            single_path.to_str().expect("single path"),
        ])
        .output()
        .expect("run taut init single");
    assert!(
        init_single.status.success(),
        "init single failed: {}",
        String::from_utf8_lossy(&init_single.stderr)
    );
    assert!(single_path.exists());

    // 2. Refuses to overwrite without --force
    let overwrite_err = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "init",
            "health_probe",
            "-o",
            single_path.to_str().expect("single path"),
        ])
        .output()
        .expect("run taut init overwrite");
    assert!(!overwrite_err.status.success());

    // 3. Scaffold 2-node workflow manifest
    let init_wf = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "init",
            "release_audit",
            "--template",
            "workflow",
            "--version",
            "0.4.0",
            "--trigger",
            "audit semantic version changelog and verify release artifact",
            "-o",
            workflow_path.to_str().expect("workflow path"),
        ])
        .output()
        .expect("run taut init workflow");
    assert!(
        init_wf.status.success(),
        "init workflow failed: {}",
        String::from_utf8_lossy(&init_wf.stderr)
    );

    // 4. Both scaffolded manifests pass `taut check --strict` together
    let check = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "check",
            single_path.to_str().expect("single"),
            workflow_path.to_str().expect("workflow"),
            "--strict",
        ])
        .output()
        .expect("run taut check --strict");
    assert!(
        check.status.success(),
        "check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    // 5. Both scaffolded manifests compile cleanly into a single .taut bundle
    let compile = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            single_path.to_str().expect("single"),
            workflow_path.to_str().expect("workflow"),
            "-o",
            bundle_path.to_str().expect("bundle"),
            "--name",
            "scaffold-suite",
            "--version",
            "0.4.0",
        ])
        .output()
        .expect("run taut compile");
    assert!(
        compile.status.success(),
        "compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    assert!(bundle_path.exists());

    let _ = fs::remove_dir_all(&dir);
}
