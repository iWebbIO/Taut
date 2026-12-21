use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!("taut_sbom_cli_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn compile_example_bundle(out_path: &Path) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let examples = repo_root.join("examples/multi-skill");

    let status = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "compile",
            examples
                .join("incident_triage.taut.toml")
                .to_str()
                .expect("utf8 path"),
            examples
                .join("billing_refund.taut.toml")
                .to_str()
                .expect("utf8 path"),
            examples
                .join("git_release.taut.toml")
                .to_str()
                .expect("utf8 path"),
            "-o",
            out_path.to_str().expect("utf8 path"),
            "--name",
            "workspace-ops",
            "--version",
            "1.1.0",
        ])
        .status()
        .expect("run taut compile");
    assert!(status.success(), "taut compile must succeed");
}

#[test]
fn sbom_cli_emits_deterministic_spdx_cyclonedx_and_json() {
    let dir = temp_dir("formats");
    let bundle_path = dir.join("workspace-ops.taut");
    compile_example_bundle(&bundle_path);

    // 1. Default format (SPDX 2.3) + determinism check
    let spdx_1 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["sbom", bundle_path.to_str().expect("utf8 path")])
        .output()
        .expect("run taut sbom spdx");
    assert!(spdx_1.status.success());
    let spdx_text_1 = String::from_utf8(spdx_1.stdout).expect("utf8 stdout");
    assert!(spdx_text_1.contains("\"spdxVersion\": \"SPDX-2.3\""));
    assert!(spdx_text_1.contains("\"name\": \"workspace-ops\""));
    assert!(spdx_text_1.contains("\"name\": \"billing_refund\""));
    assert!(spdx_text_1.contains("\"name\": \"incident_triage\""));
    assert!(spdx_text_1.contains("\"name\": \"git_release\""));
    assert!(spdx_text_1.contains("external_runtime_dependencies=0"));
    assert!(spdx_text_1.contains("idle_context_tokens=0"));

    let spdx_2 = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sbom",
            bundle_path.to_str().expect("utf8 path"),
            "--format",
            "spdx",
        ])
        .output()
        .expect("run taut sbom spdx second time");
    assert!(spdx_2.status.success());
    assert_eq!(
        spdx_text_1,
        String::from_utf8(spdx_2.stdout).expect("utf8 stdout"),
        "SPDX output must be byte-for-byte deterministic"
    );

    // 2. CycloneDX 1.5 format written to file via -o
    let cdx_out = dir.join("workspace-ops.cdx.json");
    let cdx = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sbom",
            bundle_path.to_str().expect("utf8 path"),
            "--format",
            "cyclonedx",
            "-o",
            cdx_out.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("run taut sbom cyclonedx");
    assert!(cdx.status.success());
    let cdx_text = fs::read_to_string(&cdx_out).expect("read cdx output");
    assert!(cdx_text.contains("\"bomFormat\": \"CycloneDX\""));
    assert!(cdx_text.contains("\"specVersion\": \"1.5\""));
    assert!(cdx_text.contains("\"serialNumber\": \"urn:uuid:"));
    assert!(cdx_text.contains("\"name\": \"taut:external_runtime_dependencies\", \"value\": \"0\""));
    assert!(cdx_text.contains("\"name\": \"taut:side_effect_class\""));

    // 3. Native JSON format with side-effect summary and attestations
    let native = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args([
            "sbom",
            bundle_path.to_str().expect("utf8 path"),
            "--format",
            "json",
        ])
        .output()
        .expect("run taut sbom json");
    assert!(native.status.success());
    let native_text = String::from_utf8(native.stdout).expect("utf8 stdout");
    assert!(native_text.contains("\"sbom_version\": 1"));
    assert!(native_text.contains("\"zero_external_runtime_dependencies\": true"));
    assert!(native_text.contains("\"idle_context_tokens\": 0"));
    assert!(native_text.contains("\"local_routing_llm_tokens\": 0"));
    assert!(native_text.contains("\"side_effect_summary\""));
    assert!(native_text.contains("\"external_irreversible\""));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sbom_cli_fails_on_corrupted_bundle() {
    let dir = temp_dir("corrupt");
    let bad_path = dir.join("corrupt.taut");
    fs::write(&bad_path, b"not-a-valid-taut-bundle").expect("write corrupt file");

    let out = Command::new(env!("CARGO_BIN_EXE_taut"))
        .args(["sbom", bad_path.to_str().expect("utf8 path")])
        .output()
        .expect("run taut sbom on corrupt file");
    assert!(!out.status.success());
    let stderr = String::from_utf8(out.stderr).expect("utf8 stderr");
    assert!(stderr.contains("failed to decode bundle"));

    let _ = fs::remove_dir_all(&dir);
}
