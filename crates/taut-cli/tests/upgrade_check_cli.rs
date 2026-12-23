use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("taut_upgrade_check_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn upgrade_check_passes_compatible_upgrade_and_catches_tool_removal() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = temp_dir("e2e");

    let old_bundle = dir.join("ops-v1.taut");
    let new_same = dir.join("ops-v2.taut");
    let new_shrunk = dir.join("ops-v2-shrunk.taut");
    let m1 = root.join("examples/multi-skill/incident_triage.taut.toml");
    let m2 = root.join("examples/multi-skill/billing_refund.taut.toml");

    // Compile v1 with both skills
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "1.0.0",
            "-o",
            old_bundle.to_str().unwrap(),
        ])
        .status()
        .expect("compile v1")
        .success());

    // Compile v2 with both skills (safe drop-in upgrade)
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            m2.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.0.0",
            "-o",
            new_same.to_str().unwrap(),
        ])
        .status()
        .expect("compile v2")
        .success());

    // Compile v2-shrunk with only m1 (removes m2's tools)
    assert!(Command::new(bin)
        .args([
            "compile",
            m1.to_str().unwrap(),
            "--name",
            "workspace-ops",
            "--version",
            "2.0.0",
            "-o",
            new_shrunk.to_str().unwrap(),
        ])
        .status()
        .expect("compile shrunk")
        .success());

    // Safe upgrade passes
    let ok = Command::new(bin)
        .args([
            "upgrade-check",
            old_bundle.to_str().unwrap(),
            new_same.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("upgrade-check ok");
    assert!(ok.status.success());
    let stdout = String::from_utf8(ok.stdout).expect("utf8");
    assert!(stdout.contains("\"passed\":true"));

    // Removed tools fail by default
    let fail = Command::new(bin)
        .args([
            "upgrade-check",
            old_bundle.to_str().unwrap(),
            new_shrunk.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("upgrade-check fail");
    assert!(!fail.status.success());
    let stderr = String::from_utf8(fail.stderr).expect("utf8");
    assert!(stderr.contains("TOOL_REMOVED"));

    // Allowed with --allow-removed-tools
    let allowed = Command::new(bin)
        .args([
            "upgrade-check",
            old_bundle.to_str().unwrap(),
            new_shrunk.to_str().unwrap(),
            "--allow-removed-tools",
            "--json",
        ])
        .output()
        .expect("upgrade-check allowed");
    assert!(allowed.status.success());

    let _ = fs::remove_dir_all(&dir);
}
