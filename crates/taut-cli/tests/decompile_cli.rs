use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_decompile_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_example_bundle(out_path: &Path) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .join("examples/multi-skill");

    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            examples
                .join("incident_triage.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("billing_refund.taut.toml")
                .to_str()
                .expect("utf8"),
            examples
                .join("git_release.taut.toml")
                .to_str()
                .expect("utf8"),
            "-o",
            out_path.to_str().expect("utf8"),
            "--name",
            "workspace-ops",
            "--version",
            "1.4.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed");
}

#[test]
fn decompile_reconstructs_recompilable_skill_manifests() {
    let dir = temp_dir("roundtrip");
    let bundle_path = dir.join("workspace-ops.taut");
    let out_dir = dir.join("manifests");
    compile_example_bundle(&bundle_path);

    // 1. Decompile to out_dir
    let decomp = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "decompile",
            bundle_path.to_str().expect("utf8"),
            "-o",
            out_dir.to_str().expect("utf8"),
            "--json",
        ])
        .output()
        .expect("run taut decompile");
    assert!(
        decomp.status.success(),
        "taut decompile must succeed: stderr={}",
        String::from_utf8_lossy(&decomp.stderr)
    );
    let json = String::from_utf8(decomp.stdout).expect("utf8");
    assert!(json.contains("\"skill_count\":3"));
    assert!(json.contains("\"idle_context_tokens\":0"));

    let m1 = out_dir.join("billing_refund.taut.toml");
    let m2 = out_dir.join("git_release.taut.toml");
    let m3 = out_dir.join("incident_triage.taut.toml");
    assert!(m1.exists() && m2.exists() && m3.exists());

    // 2. Re-check with `taut check --strict`
    let check = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "check",
            m1.to_str().expect("utf8"),
            m2.to_str().expect("utf8"),
            m3.to_str().expect("utf8"),
            "--strict",
        ])
        .output()
        .expect("run taut check on decompiled manifests");
    assert!(
        check.status.success(),
        "decompiled manifests must pass taut check --strict: stderr={}",
        String::from_utf8_lossy(&check.stderr)
    );

    // 3. Re-compile into a valid .taut bundle
    let recompiled = dir.join("recompiled.taut");
    let recomp = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            m1.to_str().expect("utf8"),
            m2.to_str().expect("utf8"),
            m3.to_str().expect("utf8"),
            "-o",
            recompiled.to_str().expect("utf8"),
            "--name",
            "workspace-ops-rt",
            "--version",
            "1.4.0",
        ])
        .output()
        .expect("recompile decompiled manifests");
    assert!(
        recomp.status.success(),
        "decompiled manifests must recompile cleanly: stderr={}",
        String::from_utf8_lossy(&recomp.stderr)
    );

    // 4. Refusing overwrite without --force, succeeding with --force
    let no_force = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "decompile",
            bundle_path.to_str().expect("utf8"),
            "-o",
            out_dir.to_str().expect("utf8"),
        ])
        .output()
        .expect("run decompile without force");
    assert!(!no_force.status.success());

    let with_force = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "decompile",
            bundle_path.to_str().expect("utf8"),
            "-o",
            out_dir.to_str().expect("utf8"),
            "--force",
        ])
        .output()
        .expect("run decompile with force");
    assert!(with_force.status.success());

    let _ = fs::remove_dir_all(&dir);
}
