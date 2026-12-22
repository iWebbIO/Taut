use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

const CI_INIT_USAGE: &str = "\
USAGE:
    taut ci-init [OPTIONS]

OPTIONS:
    --provider <github|gitlab>   Target CI provider (default: github)
    --manifests <GLOB>           Manifest glob pattern to check/compile (default: skills/*.taut.toml)
    --bundle <PATH>              Compiled bundle output path (default: dist/skills.taut)
    --baseline <PATH>            Optional baseline .taut bundle for policy-diff and budget-gate checks
    -o, --out <FILE>             Write workflow YAML to FILE (default: stdout)
    --force                      Overwrite existing output file if present
    -h, --help                   Print help information";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CiProvider {
    GitHub,
    GitLab,
}

impl CiProvider {
    const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }
}

struct CiConfig {
    provider: CiProvider,
    manifests: String,
    bundle: String,
    baseline: Option<String>,
}

/// Executes `taut ci-init [OPTIONS]`.
pub fn cmd_ci_init(args: &[String]) -> Result<String, String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(CI_INIT_USAGE.to_string());
    }

    let mut provider = CiProvider::GitHub;
    let mut manifests = "skills/*.taut.toml".to_string();
    let mut bundle = "dist/skills.taut".to_string();
    let mut baseline: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut force = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--provider" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --provider".to_string())?;
                provider = match val.to_ascii_lowercase().as_str() {
                    "github" | "github-actions" | "gha" => CiProvider::GitHub,
                    "gitlab" | "gitlab-ci" => CiProvider::GitLab,
                    _ => {
                        return Err(format!(
                            "invalid --provider '{val}' (expected github or gitlab)"
                        ));
                    }
                };
            }
            "--manifests" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --manifests".to_string())?;
                validate_path_arg("--manifests", val)?;
                manifests = val.clone();
            }
            "--bundle" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --bundle".to_string())?;
                validate_path_arg("--bundle", val)?;
                bundle = val.clone();
            }
            "--baseline" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --baseline".to_string())?;
                validate_path_arg("--baseline", val)?;
                baseline = Some(val.clone());
            }
            "-o" | "--out" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for -o/--out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            "--force" => force = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}' for 'taut ci-init'"));
            }
            other => {
                return Err(format!(
                    "unexpected positional argument '{other}' for 'taut ci-init'"
                ));
            }
        }
        i += 1;
    }

    let cfg = CiConfig {
        provider,
        manifests,
        bundle,
        baseline,
    };

    let yaml = match cfg.provider {
        CiProvider::GitHub => render_github_workflow(&cfg),
        CiProvider::GitLab => render_gitlab_ci(&cfg),
    };

    if let Some(out) = out_path {
        if out.exists() && !force {
            return Err(format!(
                "output file '{}' already exists (pass --force to overwrite)",
                out.display()
            ));
        }
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    format!(
                        "failed to create parent directory '{}': {err}",
                        parent.display()
                    )
                })?;
            }
        }
        fs::write(&out, &yaml)
            .map_err(|err| format!("failed to write '{}': {err}", out.display()))?;
        Ok(format!(
            "taut ci-init: wrote {} CI workflow to {} (bundle={}, baseline={})",
            cfg.provider.as_str(),
            out.display(),
            cfg.bundle,
            cfg.baseline.as_deref().unwrap_or("none")
        ))
    } else {
        Ok(yaml.trim_end().to_string())
    }
}

fn validate_path_arg(flag: &str, val: &str) -> Result<(), String> {
    if val.trim().is_empty() || val.contains('\n') || val.contains('\r') {
        return Err(format!(
            "invalid value for {flag}: must be single-line non-empty"
        ));
    }
    Ok(())
}

fn render_github_workflow(cfg: &CiConfig) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Generated deterministically by `taut ci-init --provider github`"
    );
    let _ = writeln!(out, "name: Taut Bundle Verification");
    let _ = writeln!(out);
    let _ = writeln!(out, "on:");
    let _ = writeln!(out, "  push:");
    let _ = writeln!(out, "    branches: [main]");
    let _ = writeln!(out, "  pull_request:");
    let _ = writeln!(out);
    let _ = writeln!(out, "permissions:");
    let _ = writeln!(out, "  contents: read");
    let _ = writeln!(out, "  security-events: write");
    let _ = writeln!(out);
    let _ = writeln!(out, "jobs:");
    let _ = writeln!(out, "  taut-gates:");
    let _ = writeln!(out, "    runs-on: ubuntu-latest");
    let _ = writeln!(out, "    steps:");
    let _ = writeln!(out, "      - name: Checkout repository");
    let _ = writeln!(out, "        uses: actions/checkout@v4");
    let _ = writeln!(out);
    let _ = writeln!(out, "      - name: Format and lint skill manifests");
    let _ = writeln!(out, "        run: |");
    let _ = writeln!(out, "          taut fmt {} --check", cfg.manifests);
    let _ = writeln!(out, "          taut check {} --strict", cfg.manifests);
    let _ = writeln!(out);
    let _ = writeln!(out, "      - name: Compile and verify .taut bundle");
    let _ = writeln!(out, "        run: |");
    let _ = writeln!(out, "          mkdir -p \"$(dirname '{}')\"", cfg.bundle);
    let _ = writeln!(
        out,
        "          taut compile {} -o {}",
        cfg.manifests, cfg.bundle
    );
    let _ = writeln!(
        out,
        "          taut verify {} --require-reproducible --max-shard-tokens 80 --max-tools-per-node 3",
        cfg.bundle
    );
    if let Some(ref base) = cfg.baseline {
        let _ = writeln!(out);
        let _ = writeln!(out, "      - name: Gate policy drift and token budgets");
        let _ = writeln!(out, "        run: |");
        let _ = writeln!(
            out,
            "          taut policy-diff {} {} --fail-on-escalation",
            base, cfg.bundle
        );
        let _ = writeln!(
            out,
            "          taut budget-gate {} {} --max-token-delta 0",
            base, cfg.bundle
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "      - name: Run SARIF 2.1.0 static analysis");
    let _ = writeln!(out, "        run: |");
    let _ = writeln!(
        out,
        "          taut sarif {} -o taut-results.sarif --strict",
        cfg.bundle
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "      - name: Upload SARIF to GitHub Code Scanning");
    let _ = writeln!(out, "        if: always()");
    let _ = writeln!(out, "        uses: github/codeql-action/upload-sarif@v3");
    let _ = writeln!(out, "        with:");
    let _ = writeln!(out, "          sarif_file: taut-results.sarif");
    out
}

fn render_gitlab_ci(cfg: &CiConfig) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Generated deterministically by `taut ci-init --provider gitlab`"
    );
    let _ = writeln!(out, "stages:");
    let _ = writeln!(out, "  - lint");
    let _ = writeln!(out, "  - build");
    let _ = writeln!(out, "  - verify");
    let _ = writeln!(out);
    let _ = writeln!(out, "taut_lint:");
    let _ = writeln!(out, "  stage: lint");
    let _ = writeln!(out, "  script:");
    let _ = writeln!(out, "    - taut fmt {} --check", cfg.manifests);
    let _ = writeln!(out, "    - taut check {} --strict", cfg.manifests);
    let _ = writeln!(out);
    let _ = writeln!(out, "taut_compile:");
    let _ = writeln!(out, "  stage: build");
    let _ = writeln!(out, "  script:");
    let _ = writeln!(out, "    - mkdir -p \"$(dirname '{}')\"", cfg.bundle);
    let _ = writeln!(
        out,
        "    - taut compile {} -o {}",
        cfg.manifests, cfg.bundle
    );
    let _ = writeln!(out, "  artifacts:");
    let _ = writeln!(out, "    paths:");
    let _ = writeln!(out, "      - {}", cfg.bundle);
    let _ = writeln!(out);
    let _ = writeln!(out, "taut_verify:");
    let _ = writeln!(out, "  stage: verify");
    let _ = writeln!(out, "  needs: [taut_compile]");
    let _ = writeln!(out, "  script:");
    let _ = writeln!(
        out,
        "    - taut verify {} --require-reproducible --max-shard-tokens 80 --max-tools-per-node 3",
        cfg.bundle
    );
    if let Some(ref base) = cfg.baseline {
        let _ = writeln!(
            out,
            "    - taut policy-diff {} {} --fail-on-escalation",
            base, cfg.bundle
        );
        let _ = writeln!(
            out,
            "    - taut budget-gate {} {} --max-token-delta 0",
            base, cfg.bundle
        );
    }
    let _ = writeln!(
        out,
        "    - taut sarif {} -o taut-results.sarif --strict",
        cfg.bundle
    );
    let _ = writeln!(out, "  artifacts:");
    let _ = writeln!(out, "    when: always");
    let _ = writeln!(out, "    paths:");
    let _ = writeln!(out, "      - taut-results.sarif");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_github_and_gitlab_deterministically() {
        let gha = CiConfig {
            provider: CiProvider::GitHub,
            manifests: "skills/*.taut.toml".to_string(),
            bundle: "dist/ops.taut".to_string(),
            baseline: Some("baseline/ops.taut".to_string()),
        };
        let out = render_github_workflow(&gha);
        assert!(out.contains("security-events: write"));
        assert!(
            out.contains("taut policy-diff baseline/ops.taut dist/ops.taut --fail-on-escalation")
        );
        assert!(
            out.contains("taut budget-gate baseline/ops.taut dist/ops.taut --max-token-delta 0")
        );
        assert!(out.contains("taut sarif dist/ops.taut -o taut-results.sarif --strict"));

        let gl = CiConfig {
            provider: CiProvider::GitLab,
            manifests: "skills/*.taut.toml".to_string(),
            bundle: "dist/ops.taut".to_string(),
            baseline: None,
        };
        let gl_out = render_gitlab_ci(&gl);
        assert!(gl_out.contains("stages:"));
        assert!(gl_out.contains("taut_verify:"));
        assert!(!gl_out.contains("policy-diff"));
    }
}
