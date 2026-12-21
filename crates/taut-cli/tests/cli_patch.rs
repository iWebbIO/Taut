use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn taut_bin() -> &'static str {
    env!("CARGO_BIN_EXE_taut")
}

fn temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!("taut_cli_patch_{nanos}_{name}"))
}

#[test]
fn cli_patch_updates_bundle_and_passes_verify_and_diff() {
    let base_bundle = temp_file("base.taut");
    let patched_bundle = temp_file("patched.taut");

    let compile_out = Command::new(taut_bin())
        .args([
            "compile",
            "../../examples/multi-skill/incident_triage.taut.toml",
            "../../examples/multi-skill/billing_refund.taut.toml",
            "../../examples/multi-skill/git_release.taut.toml",
            "-o",
            base_bundle.to_str().expect("utf8 path"),
            "--name",
            "ops-base",
            "--version",
            "0.9.0",
        ])
        .output()
        .expect("run taut compile");
    assert!(
        compile_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // Dry-run does not create output file
    let dry_out = Command::new(taut_bin())
        .args([
            "patch",
            base_bundle.to_str().expect("utf8 path"),
            "--dry-run",
            "--name",
            "ops-patched",
            "--version",
            "0.9.1",
            "--min-confidence",
            "0.55",
            "--max-retries",
            "2",
            "--json",
        ])
        .output()
        .expect("run taut patch --dry-run");
    assert!(
        dry_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let dry_json = String::from_utf8_lossy(&dry_out.stdout);
    assert!(dry_json.contains("\"dry_run\":true"));
    assert!(dry_json.contains("\"metadata_fields_changed\":2"));
    assert!(!patched_bundle.exists());

    // Actual patch writes valid CRC32-verified bundle
    let patch_out = Command::new(taut_bin())
        .args([
            "patch",
            base_bundle.to_str().expect("utf8 path"),
            "-o",
            patched_bundle.to_str().expect("utf8 path"),
            "--name",
            "ops-patched",
            "--version",
            "0.9.1",
            "--min-confidence",
            "0.55",
            "--priority",
            "20",
            "--escape-min-confidence",
            "0.72",
            "--max-retries",
            "2",
            "--json",
        ])
        .output()
        .expect("run taut patch");
    assert!(
        patch_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&patch_out.stderr)
    );
    assert!(patched_bundle.exists());

    // Patched bundle passes `taut verify --require-reproducible`
    let verify_out = Command::new(taut_bin())
        .args([
            "verify",
            patched_bundle.to_str().expect("utf8 path"),
            "--require-reproducible",
            "--json",
        ])
        .output()
        .expect("run taut verify");
    assert!(
        verify_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&verify_out.stderr)
    );

    // `taut diff` detects the patched metadata cleanly
    let diff_out = Command::new(taut_bin())
        .args([
            "diff",
            base_bundle.to_str().expect("utf8 path"),
            patched_bundle.to_str().expect("utf8 path"),
            "--json",
        ])
        .output()
        .expect("run taut diff");
    assert!(
        diff_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let diff_json = String::from_utf8_lossy(&diff_out.stdout);
    assert!(diff_json.contains("ops-base"));
    assert!(diff_json.contains("ops-patched"));
    assert!(diff_json.contains("0.9.1"));

    let _ = fs::remove_file(&base_bundle);
    let _ = fs::remove_file(&patched_bundle);
}
