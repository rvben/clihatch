//! `clihatch audit` end to end: real git repositories, the scaffold, and the
//! binary's exit codes and JSON envelope.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clihatch::audit::{AuditOptions, AuditReport, Visibility, audit};
use clihatch::{Request, run};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("clihatch-audit-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn audit_public(path: &Path) -> AuditReport {
    audit(&AuditOptions {
        path: path.to_path_buf(),
        visibility: Some(Visibility::Public),
        ..Default::default()
    })
    .expect("audit runs")
}

fn describe(report: &AuditReport) -> String {
    report
        .findings
        .iter()
        .map(|f| {
            format!(
                "{} {}:{:?} {} [{:?}]",
                f.check, f.path, f.line, f.message, f.evidence
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn scaffold(label: &str, pypi: bool) -> PathBuf {
    let base = temp_dir(label);
    let req = Request {
        name: "fleet-probe".into(),
        description: "A fleet audit probe.".into(),
        owner: "rvben".into(),
        author: "Tester <t@example.com>".into(),
        year: "2026".into(),
        into: base.clone(),
        git: true,
        github: false,
        pypi,
    };
    run(&req).expect("scaffold");
    base.join("fleet-probe")
}

#[test]
fn freshly_scaffolded_projects_pass_the_audit_clean() {
    for pypi in [true, false] {
        let dir = scaffold(if pypi { "fresh-pypi" } else { "fresh-rust" }, pypi);
        let report = audit(&AuditOptions {
            path: dir.clone(),
            visibility: Some(Visibility::Public),
            rust_toolchain: Some("1.100.1".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            (report.errors, report.warnings),
            (0, 0),
            "pypi={pypi}: the scaffold violates its own standards:\n{}",
            describe(&report)
        );
        // Every check ran (none skipped on a Rust repo with workflows).
        assert!(
            report.checks.iter().all(|c| c.status == "pass"),
            "{:?}",
            report.checks
        );
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[test]
fn a_violation_added_to_the_scaffold_is_caught() {
    // Positive control for the clean result above: the same tree with one
    // inline tool step fails exactly on that step.
    let dir = scaffold("dirty", true);
    let ci = dir.join(".github/workflows/ci.yml");
    let text = fs::read_to_string(&ci).unwrap();
    fs::write(&ci, text.replacen("run: make lint", "run: cargo clippy", 1)).unwrap();
    git(&dir, &["commit", "-qam", "inline step"]);
    let report = audit_public(&dir);
    assert!(!report.passed);
    let ids: Vec<_> = report.findings.iter().map(|f| f.check).collect();
    assert_eq!(ids, vec!["ci-make-only"], "{}", describe(&report));
    assert_eq!(report.findings[0].evidence.as_deref(), Some("cargo clippy"));
    let _ = fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn only_tracked_files_count() {
    let dir = temp_dir("tracked");
    git(&dir, &["init", "-q"]);
    write(&dir, ".gitignore", "CLAUDE.md\n");
    write(&dir, "CLAUDE.md", "local notes\n");
    git(&dir, &["add", ".gitignore"]);
    git(&dir, &["commit", "-qm", "init"]);
    let only = AuditOptions {
        path: dir.clone(),
        visibility: Some(Visibility::Public),
        only: vec!["public-agent-files".into()],
        ..Default::default()
    };
    let report = audit(&only).unwrap();
    assert!(report.findings.is_empty(), "{}", describe(&report));

    // Tracked despite the ignore rule: now it counts.
    git(&dir, &["add", "-f", "CLAUDE.md"]);
    let report = audit(&only).unwrap();
    assert_eq!(report.findings.len(), 1, "{}", describe(&report));
    assert_eq!(report.findings[0].path, "CLAUDE.md");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn config_sets_visibility_and_allowlists_with_reasons() {
    let dir = temp_dir("config");
    git(&dir, &["init", "-q"]);
    write(
        &dir,
        "src/net.rs",
        "const UPSTREAM: &str = \"10.123.45.67\";\n",
    );
    git(&dir, &["add", "src/net.rs"]);
    let ips = |dir: &Path| {
        audit(&AuditOptions {
            path: dir.to_path_buf(),
            only: vec!["private-ips".into()],
            ..Default::default()
        })
        .unwrap()
    };
    let report = ips(&dir);
    assert_eq!(report.errors, 1);
    assert_eq!(
        serde_json::to_value(report.visibility_source).unwrap(),
        "default"
    );

    write(
        &dir,
        ".fleetlint.toml",
        "visibility = \"public\"\n\n[[allow]]\ncheck = \"private-ips\"\npath = \"src/net.rs\"\nmatch = \"10.123.45.67\"\nreason = \"resolver test upstream\"\n",
    );
    git(&dir, &["add", ".fleetlint.toml"]);
    let report = ips(&dir);
    assert_eq!(report.errors, 0, "{}", describe(&report));
    assert_eq!(report.suppressed.len(), 1);
    assert_eq!(report.config.as_deref(), Some(".fleetlint.toml"));
    assert_eq!(
        serde_json::to_value(report.visibility_source).unwrap(),
        "config"
    );

    write(&dir, ".fleetlint.toml", "visibility = \"private\"\n");
    git(&dir, &["add", ".fleetlint.toml"]);
    let report = ips(&dir);
    assert_eq!(report.checks[0].status, "skipped");
    let _ = fs::remove_dir_all(&dir);
}

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_clihatch"))
}

fn last_stderr_json(out: &std::process::Output) -> serde_json::Value {
    let stderr = String::from_utf8_lossy(&out.stderr);
    serde_json::from_str(stderr.lines().last().unwrap_or("")).expect("error envelope")
}

#[test]
fn cli_exit_codes_and_envelopes() {
    let dir = temp_dir("cli");
    git(&dir, &["init", "-q"]);
    write(&dir, "notes.txt", "nothing to see\n");
    git(&dir, &["add", "notes.txt"]);

    // Clean (private: no LICENSE/SECURITY.md required) -> 0, JSON on stdout.
    let out = bin()
        .args(["audit", "--private", "-o", "json"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["passed"], true);
    assert_eq!(v["visibility"], "private");
    assert!(v["checks"].as_array().unwrap().len() == 7);

    // Public: missing LICENSE and SECURITY.md -> the findings outcome, 1,
    // with the report on stdout and no error envelope.
    let out = bin()
        .args(["audit", "--public", "-o", "json"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["passed"], false);
    assert_eq!(v["errors"], 2);
    assert!(out.stderr.is_empty());

    // Invalid config -> config error, 3.
    write(
        &dir,
        ".fleetlint.toml",
        "[[disable]]\ncheck = \"repo-docs\"\n",
    );
    git(&dir, &["add", ".fleetlint.toml"]);
    let out = bin()
        .args(["audit", "-o", "json"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(last_stderr_json(&out)["error"]["kind"], "config");

    // Not a git repo -> git error, 2.
    let plain = temp_dir("plain");
    let out = bin()
        .args(["audit", "-o", "json"])
        .arg(&plain)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(last_stderr_json(&out)["error"]["kind"], "git");

    // A subdirectory of a repo is refused rather than half-audited.
    fs::create_dir_all(dir.join("sub")).unwrap();
    let out = bin()
        .args(["audit", "-o", "json"])
        .arg(dir.join("sub"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(last_stderr_json(&out)["error"]["kind"], "usage");

    // Unknown --check value -> usage, 3.
    let out = bin()
        .args(["audit", "--private", "--check", "nope"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&plain);
}
