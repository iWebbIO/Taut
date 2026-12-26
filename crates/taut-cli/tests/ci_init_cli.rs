use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("taut_ci_init_{label}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn ci_init_writes_github_and_gitlab_workflows_and_guards_overwrite() {
    let bin = env!("CARGO_BIN_EXE_taut");
    let dir = temp_dir("e2e");

    let gha_file = dir.join(".github/workflows/taut.yml");
    let out1 = Command::new(bin)
        .args([
            "ci-init",
            "--provider",
            "github",
            "--bundle",
            "dist/workspace.taut",
            "--baseline",
            "releases/v1.taut",
            "-o",
            gha_file.to_str().unwrap(),
        ])
        .output()
        .expect("run ci-init github");
    assert!(out1.status.success());
    let gha_yaml = fs::read_to_string(&gha_file).expect("read gha yaml");
    assert!(gha_yaml.contains("taut check skills/*.taut.toml --strict"));
    assert!(gha_yaml.contains("taut verify dist/workspace.taut"));
    assert!(gha_yaml.contains("taut policy-diff releases/v1.taut dist/workspace.taut"));
    assert!(gha_yaml.contains("taut budget-gate releases/v1.taut dist/workspace.taut"));
    assert!(gha_yaml.contains("taut sarif dist/workspace.taut -o taut-results.sarif --strict"));

    // Overwrite without --force must fail.
    let no_force = Command::new(bin)
        .args(["ci-init", "-o", gha_file.to_str().unwrap()])
        .output()
        .expect("run ci-init without force");
    assert!(!no_force.status.success());

    // Overwrite with --force succeeds.
    let with_force = Command::new(bin)
        .args([
            "ci-init",
            "--provider",
            "gitlab",
            "-o",
            gha_file.to_str().unwrap(),
            "--force",
        ])
        .output()
        .expect("run ci-init with force");
    assert!(with_force.status.success());
    let gitlab_yaml = fs::read_to_string(&gha_file).expect("read gitlab yaml");
    assert!(gitlab_yaml.contains("taut_lint:"));
    assert!(gitlab_yaml.contains("taut_verify:"));

    let _ = fs::remove_dir_all(&dir);
}
