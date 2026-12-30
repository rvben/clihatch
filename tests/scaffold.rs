//! Offline scaffolding tests: exercise `run()` into a temp dir and assert the
//! tree, full placeholder substitution, and the refuse-if-exists contract.

use std::fs;
use std::path::{Path, PathBuf};

use clihatch::{ClihatchError, Request, run};

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("clihatch-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn request(into: &Path, name: &str) -> Request {
    Request {
        name: name.to_string(),
        description: "A test tool.".into(),
        owner: "rvben".into(),
        author: "Tester <t@example.com>".into(),
        year: "2026".into(),
        into: into.to_path_buf(),
        git: false,
        github: false,
        pypi: true,
    }
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn scaffolds_the_expected_tree_with_no_leftover_placeholders() {
    let base = temp_dir().join("tree");
    let _ = fs::create_dir_all(&base);
    let outcome = run(&request(&base, "neat-tool")).expect("scaffold");
    let crate_dir = base.join("neat-tool");

    for expected in [
        "Cargo.toml",
        "Cargo.lock",
        "flake.nix",
        "flake.lock",
        "nix/package.nix",
        ".envrc",
        "pyproject.toml",
        "Makefile",
        "vership.toml",
        ".mise.toml",
        "README.md",
        "LICENSE",
        "SECURITY.md",
        "rust-toolchain.toml",
        "scripts/release-metadata.sh",
        "scripts/release-archive.sh",
        "scripts/homebrew-formula.sh",
        "scripts/update-homebrew.sh",
        ".gitignore",
        "prek.toml",
        "src/main.rs",
        "src/lib.rs",
        "src/error.rs",
        "src/schema.rs",
        "schemas/clispec-v0.3.json",
        "tests/conformance.rs",
        "tests/cli.rs",
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        "docs/releases.md",
    ] {
        assert!(
            crate_dir.join(expected).exists(),
            "missing generated file: {expected}"
        );
    }

    // Substitution sanity: the package name made it in...
    let cargo = fs::read_to_string(crate_dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains("name = \"neat-tool\""));
    // ...the snake-case crate is used in main.rs...
    let main = fs::read_to_string(crate_dir.join("src/main.rs")).unwrap();
    assert!(main.contains("use neat_tool::"));

    // ...and none of clihatch's own placeholders survive anywhere. (GitHub
    // Actions `${{ ... }}` expressions are left intact and must not trip this.)
    let placeholders = [
        "{{name}}",
        "{{name_snake}}",
        "{{name_pascal}}",
        "{{description}}",
        "{{owner}}",
        "{{author}}",
        "{{year}}",
        "{{clihatch_version}}",
        // Conditional-block markers must never survive rendering.
        "{{#",
        "{{/",
        "{{^",
    ];
    let mut files = Vec::new();
    walk_files(&crate_dir, &mut files);
    for f in &files {
        let content = fs::read_to_string(f).unwrap_or_default();
        for ph in placeholders {
            assert!(
                !content.contains(ph),
                "unsubstituted {ph} in {}",
                f.display()
            );
        }
    }

    assert!(outcome.files.len() >= 19);
    assert!(!outcome.committed);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn no_pypi_omits_pyproject_and_pypi_workflow_jobs() {
    let base = temp_dir().join("nopypi");
    let _ = fs::create_dir_all(&base);
    let mut req = request(&base, "rusttool");
    req.pypi = false;
    let outcome = run(&req).expect("scaffold");
    let crate_dir = base.join("rusttool");

    // pyproject.toml is omitted entirely.
    assert!(
        !crate_dir.join("pyproject.toml").exists(),
        "pyproject.toml must be omitted with --no-pypi"
    );
    assert!(!outcome.files.iter().any(|f| f == "pyproject.toml"));

    // The release workflow keeps crates.io + Homebrew but drops all PyPI/maturin
    // machinery, and leaves no unrendered conditional markers.
    let release = fs::read_to_string(crate_dir.join(".github/workflows/release.yml")).unwrap();
    let lower = release.to_lowercase();
    for needle in ["pypi", "maturin", "wheel", "sdist"] {
        assert!(
            !lower.contains(needle),
            "release.yml should not mention {needle:?} with --no-pypi"
        );
    }
    assert!(!release.contains("{{#") && !release.contains("{{/"));
    assert!(release.contains("publish-crates"));
    assert!(release.contains("update-homebrew"));
    assert!(crate_dir.join("vership.toml").exists());
    assert!(crate_dir.join("docs/releases.md").exists());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn generated_automation_has_the_release_contract() {
    let base = temp_dir().join("release-contract");
    let _ = fs::create_dir_all(&base);
    run(&request(&base, "release-tool")).expect("scaffold");
    let crate_dir = base.join("release-tool");

    let release = fs::read_to_string(crate_dir.join(".github/workflows/release.yml")).unwrap();
    let ci = fs::read_to_string(crate_dir.join(".github/workflows/ci.yml")).unwrap();
    for expected in [
        "version:\n        description: 'Version to rehearse",
        "Validate release metadata",
        "Test crates.io publish (dry run)",
        "Test PyPI artifacts (dry run)",
        "Attest published release archives",
        "run: make release-metadata",
    ] {
        assert!(
            release.contains(expected),
            "missing release contract: {expected}"
        );
    }
    // The metadata guard lives in the script `make release-metadata` runs.
    let metadata = fs::read_to_string(crate_dir.join("scripts/release-metadata.sh")).unwrap();
    assert!(metadata.contains("A non-dry manual release must run from the existing"));

    for workflow in [&release, &ci] {
        for line in workflow.lines() {
            let Some((_, uses)) = line.split_once("uses:") else {
                continue;
            };
            let uses = uses.trim();
            if uses.starts_with("./") {
                continue;
            }
            let reference = uses
                .split_once('@')
                .unwrap_or_else(|| panic!("action has no ref: {uses}"))
                .1
                .split_whitespace()
                .next()
                .unwrap();
            assert!(
                reference.len() == 40 && reference.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "action is not commit-pinned: {uses}"
            );
        }
    }

    let vership = fs::read_to_string(crate_dir.join("vership.toml")).unwrap();
    assert!(vership.contains("test_command = \"make check\""));
    let runbook = fs::read_to_string(crate_dir.join("docs/releases.md")).unwrap();
    assert!(runbook.contains("vership preflight"));
    assert!(runbook.contains("vership verify"));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn git_scaffold_lands_on_main_branch() {
    // The generated CI triggers on `main`, so the initial commit must be there
    // regardless of the host's init.defaultBranch.
    let base = temp_dir().join("branch");
    let _ = fs::create_dir_all(&base);
    let mut req = request(&base, "branchtool");
    req.git = true;
    let outcome = run(&req).expect("scaffold");
    assert!(outcome.committed);
    let crate_dir = base.join("branchtool");
    let branch = std::process::Command::new("git")
        .current_dir(&crate_dir)
        .args(["branch", "--show-current"])
        .output()
        .expect("git");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "main");
    let tracked = std::process::Command::new("git")
        .current_dir(&crate_dir)
        .args(["ls-tree", "--name-only", "HEAD", "Cargo.lock", "flake.lock"])
        .output()
        .expect("git ls-tree");
    assert!(tracked.status.success());
    assert_eq!(
        String::from_utf8_lossy(&tracked.stdout),
        "Cargo.lock\nflake.lock\n"
    );
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn refuses_to_overwrite_an_existing_directory() {
    let base = temp_dir().join("exists");
    let _ = fs::create_dir_all(base.join("taken"));
    let err = run(&request(&base, "taken")).unwrap_err();
    assert!(matches!(err, ClihatchError::Exists { .. }));
    assert_eq!(err.exit_code(), 3);
    let _ = fs::remove_dir_all(&base);
}

/// The `make <target>` calls of every generated workflow `run:` step.
fn workflow_make_targets(crate_dir: &Path) -> Vec<(String, Vec<String>)> {
    let mut calls = Vec::new();
    for wf in ["ci.yml", "release.yml"] {
        let text = fs::read_to_string(crate_dir.join(".github/workflows").join(wf)).unwrap();
        for line in text.lines() {
            let Some((_, cmd)) = line.split_once("run: make ") else {
                continue;
            };
            let mut words = cmd.split_whitespace();
            let target = words.next().unwrap().to_string();
            // Strip GitHub expressions so `make -n` sees plain values.
            let vars = words
                .filter(|w| w.contains('='))
                .map(|w| {
                    let (k, _) = w.split_once('=').unwrap();
                    format!("{k}=x")
                })
                .collect();
            calls.push((target, vars));
        }
    }
    calls
}

#[test]
fn every_make_target_the_workflows_call_exists_and_parses() {
    for pypi in [true, false] {
        let base = temp_dir().join(format!("make-targets-{pypi}"));
        let _ = fs::create_dir_all(&base);
        let mut req = request(&base, "make-tool");
        req.pypi = pypi;
        run(&req).expect("scaffold");
        let crate_dir = base.join("make-tool");
        let makefile = fs::read_to_string(crate_dir.join("Makefile")).unwrap();
        let quick = std::process::Command::new("make")
            .current_dir(&crate_dir)
            .env_remove("MAKELEVEL")
            .env_remove("MAKEFLAGS")
            .args(["-n", "quick"])
            .output()
            .expect("run make");
        assert!(quick.status.success(), "pypi={pypi}: {quick:?}");
        assert_eq!(
            String::from_utf8_lossy(&quick.stdout).trim(),
            "cargo check --locked"
        );
        let calls = workflow_make_targets(&crate_dir);
        assert!(calls.len() >= 15, "pypi={pypi}: {calls:?}");
        for (target, vars) in calls {
            assert!(
                makefile
                    .lines()
                    .any(|l| l.starts_with(&format!("{target}:"))),
                "pypi={pypi}: workflows call `make {target}`, which the Makefile lacks"
            );
            // `make -n` parses the Makefile and expands the recipe without
            // running it.
            let out = std::process::Command::new("make")
                .current_dir(&crate_dir)
                .args(["-n", &target, "RELEASE_TAG=v0.1.0", "RESULTS=success"])
                .args(&vars)
                .output()
                .expect("run make");
            assert!(
                out.status.success(),
                "pypi={pypi}: make -n {target}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let _ = fs::remove_dir_all(&base);
    }
}

#[test]
fn ci_fan_in_fails_on_any_non_success_and_on_no_results() {
    let base = temp_dir().join("fan-in");
    let _ = fs::create_dir_all(&base);
    run(&request(&base, "fan-tool")).expect("scaffold");
    let crate_dir = base.join("fan-tool");
    let fan_in = |results: &str| {
        std::process::Command::new("make")
            .current_dir(&crate_dir)
            .args(["-s", "ci-all-passed", &format!("RESULTS={results}")])
            .output()
            .expect("run make")
            .status
            .success()
    };
    assert!(fan_in("success success"));
    assert!(!fan_in("success failure"));
    assert!(!fan_in("cancelled"));
    assert!(!fan_in(""));
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn release_scripts_produce_metadata_and_a_formula() {
    let base = temp_dir().join("release-scripts");
    let _ = fs::create_dir_all(&base);
    run(&request(&base, "brew-tool")).expect("scaffold");
    let crate_dir = base.join("brew-tool");

    // Metadata: the manifest version, as a tag; a mismatched request fails.
    let out_file = base.join("github-output");
    let meta = |requested: &str| {
        let _ = fs::remove_file(&out_file);
        std::process::Command::new("bash")
            .current_dir(&crate_dir)
            .arg("scripts/release-metadata.sh")
            .env("REQUESTED_VERSION", requested)
            .env("GITHUB_EVENT_NAME", "workflow_dispatch")
            .env("DRY_RUN", "true")
            .env("GITHUB_OUTPUT", &out_file)
            .output()
            .expect("run bash")
    };
    assert!(meta("").status.success());
    assert_eq!(
        fs::read_to_string(&out_file).unwrap(),
        "version=0.1.0\ntag=v0.1.0\n"
    );
    assert!(!meta("9.9.9").status.success());

    // Formula: every target's checksum lands in the formula.
    let artifacts = base.join("artifacts");
    let targets = [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnu",
    ];
    for (i, target) in targets.iter().enumerate() {
        let dir = artifacts.join(format!("release-{target}"));
        fs::create_dir_all(&dir).unwrap();
        let sum = format!("{i}").repeat(64);
        fs::write(
            dir.join(format!("brew-tool-v0.1.0-{target}.tar.gz.sha256")),
            format!("{sum}  brew-tool-v0.1.0-{target}.tar.gz\n"),
        )
        .unwrap();
    }
    let out = std::process::Command::new("bash")
        .current_dir(&crate_dir)
        .args(["scripts/homebrew-formula.sh", "v0.1.0"])
        .arg(&artifacts)
        .output()
        .expect("run bash");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let formula = String::from_utf8(out.stdout).unwrap();
    assert!(formula.contains("class BrewTool < Formula"));
    assert!(formula.contains("version \"0.1.0\""));
    assert!(formula.contains(
        "url \"https://github.com/rvben/brew-tool/releases/download/v0.1.0/brew-tool-v0.1.0-aarch64-apple-darwin.tar.gz\""
    ));
    for i in 0..targets.len() {
        assert!(formula.contains(&format!("sha256 \"{}\"", format!("{i}").repeat(64))));
    }
    assert!(formula.contains("system \"#{bin}/brew-tool\", \"--version\""));

    // A missing checksum fails instead of writing an empty sha256.
    fs::remove_dir_all(artifacts.join("release-x86_64-apple-darwin")).unwrap();
    let out = std::process::Command::new("bash")
        .current_dir(&crate_dir)
        .args(["scripts/homebrew-formula.sh", "v0.1.0"])
        .arg(&artifacts)
        .output()
        .expect("run bash");
    assert!(!out.status.success());
    let _ = fs::remove_dir_all(&base);
}
