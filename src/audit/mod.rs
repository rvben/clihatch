//! `clihatch audit`: check that a repository meets the fleet standards
//! (the fleetlint checks). Works on any git repository, scaffolded by
//! clihatch or not, and reads only tracked files (`git ls-files`), so local
//! ignored files never count.
//!
//! Every check has a stable id, and every finding a severity, a file and
//! line, the evidence and a fix hint. A finding of severity `error` makes the
//! audit fail (exit code 1, the `findings` outcome).

mod checks;
pub mod config;
mod makefile;
mod shell;
mod workflow;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::ClihatchError;
use crate::process::{CommandRunner, SystemRunner};
pub use config::{CONFIG_FILE, Config};

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// Whether the repository is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Private,
}

/// Where the visibility came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VisibilitySource {
    /// `--public` / `--private`.
    Flag,
    /// `visibility` in `.fleetlint.toml`.
    Config,
    /// `gh repo view`, with `--detect-visibility`.
    Github,
    /// Nothing said; the strict assumption (public) applies.
    Default,
}

/// One violation of a standard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub check: &'static str,
    pub severity: Severity,
    /// Repository-relative path the finding is about.
    pub path: String,
    /// 1-based line, or null when the finding is about a whole (or missing) file.
    pub line: Option<usize>,
    pub message: String,
    /// The offending text, when there is one.
    pub evidence: Option<String>,
    pub hint: String,
}

/// A finding hidden by an `[[allow]]` entry, with the entry's reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Suppressed {
    #[serde(flatten)]
    pub finding: Finding,
    pub reason: String,
}

/// The result of one check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckResult {
    pub id: &'static str,
    /// `pass`, `fail` (an error finding), `warn` (warnings only), `skipped`
    /// (does not apply to this repo) or `disabled` (turned off in the config).
    pub status: &'static str,
    pub errors: usize,
    pub warnings: usize,
    /// Why the check was skipped or disabled.
    pub reason: Option<String>,
}

/// The full audit report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditReport {
    pub path: String,
    pub visibility: Visibility,
    pub visibility_source: VisibilitySource,
    /// Ecosystems detected from tracked manifests.
    pub languages: Vec<&'static str>,
    /// The config file read, if any.
    pub config: Option<String>,
    pub checks: Vec<CheckResult>,
    pub findings: Vec<Finding>,
    pub suppressed: Vec<Suppressed>,
    pub errors: usize,
    pub warnings: usize,
    /// True when there is no error finding.
    pub passed: bool,
}

/// What to audit and how.
#[derive(Debug, Clone, Default)]
pub struct AuditOptions {
    pub path: PathBuf,
    /// Visibility from `--public` / `--private`.
    pub visibility: Option<Visibility>,
    /// Ask GitHub (`gh repo view`) when neither a flag nor the config says.
    pub detect_visibility: bool,
    /// The expected `rust-toolchain.toml` channel (overrides the config).
    pub rust_toolchain: Option<String>,
    /// Run only these check ids (empty: all).
    pub only: Vec<String>,
}

/// A static description of a check, for the registry and the schema.
pub struct CheckDef {
    pub id: &'static str,
    pub summary: &'static str,
    /// Why the check does not apply here, if it does not.
    skip: fn(&Ctx) -> Option<String>,
    run: fn(&Ctx) -> Vec<Finding>,
}

/// Every check, in report order.
pub static CHECKS: &[CheckDef] = &[
    CheckDef {
        id: "ci-make-only",
        summary: "Every `run:` step in .github/workflows calls only `make <target>` (glue allowed: echo, printf, cd, set, redirection and `| tee` of make output).",
        skip: checks::ci_make_only::skip,
        run: checks::ci_make_only::run,
    },
    CheckDef {
        id: "release-pins",
        summary: "Every `uses:` is pinned to a 40-hex commit SHA (docker:// to a digest), and tools installed in workflows, Makefiles and shell scripts (uvx, uv tool, pipx, pip, cargo install/binstall, npm -g, npx, go install/run, taiki-e/install-action) carry an exact version.",
        skip: checks::never_skip,
        run: checks::release_pins::run,
    },
    CheckDef {
        id: "public-agent-files",
        summary: "No tracked .claude/, CLAUDE*.md, DESIGN.md or .impeccable/ in a public repo (DESIGN.md and .impeccable/ are warnings in a private one).",
        skip: checks::never_skip,
        run: checks::public_agent_files::run,
    },
    CheckDef {
        id: "release-via-vership",
        summary: "No Makefile target creates git tags or runs `cargo update` as part of a release unless vership drives releases (with vership, a hand-rolled tag target is a warning).",
        skip: checks::never_skip,
        run: checks::release_via_vership::run,
    },
    CheckDef {
        id: "private-ips",
        summary: "No 10/8, 172.16/12, 192.168/16 or 100.64/10 address in a tracked text file of a public repo; use 192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24, or allowlist with a reason.",
        skip: checks::private_ips::skip,
        run: checks::private_ips::run,
    },
    CheckDef {
        id: "rust-consistency",
        summary: "Rust repos: edition 2024, a rust-toolchain.toml (matching the expected channel when given), Cargo.lock tracked for binaries, rust-version declared, and a declared rust-version verified by an MSRV check.",
        skip: checks::rust_consistency::skip,
        run: checks::rust_consistency::run,
    },
    CheckDef {
        id: "repo-docs",
        summary: "A public repo has a LICENSE and a SECURITY.md; a LICENSE matches the license the manifests declare; a README without badges is a warning.",
        skip: checks::never_skip,
        run: checks::repo_docs::run,
    },
];

/// What every check sees.
pub struct Ctx {
    pub repo: Repo,
    pub visibility: Visibility,
    pub rust_toolchain: Option<String>,
}

enum Source {
    Disk(PathBuf),
    Memory(BTreeMap<String, String>),
}

/// The tracked files of a repository and a way to read them.
pub struct Repo {
    files: Vec<String>,
    source: Source,
}

impl Repo {
    /// The tracked files of the git work tree rooted at `root`.
    pub fn open(root: &Path) -> Result<Repo, ClihatchError> {
        let runner = SystemRunner;
        let root_str = root.to_string_lossy().to_string();
        let top = git(&runner, &root_str, &["rev-parse", "--show-toplevel"])?;
        let top = PathBuf::from(top.trim());
        let canonical = root.canonicalize().map_err(|e| ClihatchError::Io {
            message: format!("{}: {e}", root.display()),
        })?;
        let top_canonical = top.canonicalize().unwrap_or(top.clone());
        if canonical != top_canonical {
            return Err(ClihatchError::Usage {
                message: format!(
                    "{} is inside a git work tree but not its root; audit {}",
                    root.display(),
                    top.display()
                ),
            });
        }
        let listing = git(&runner, &root_str, &["ls-files", "-z"])?;
        let files = listing
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
        Ok(Repo {
            files,
            source: Source::Disk(canonical),
        })
    }

    /// An in-memory repository (tests).
    pub fn from_files(files: &[(&str, &str)]) -> Repo {
        let map: BTreeMap<String, String> = files
            .iter()
            .map(|(p, c)| (p.to_string(), c.to_string()))
            .collect();
        Repo {
            files: map.keys().cloned().collect(),
            source: Source::Memory(map),
        }
    }

    /// Every tracked path, repository-relative with `/` separators.
    pub fn files(&self) -> &[String] {
        &self.files
    }

    pub fn has(&self, path: &str) -> bool {
        self.files.iter().any(|f| f == path)
    }

    /// The text of a tracked file; None when missing, unreadable or binary.
    pub fn text(&self, path: &str) -> Option<String> {
        if !self.has(path) {
            return None;
        }
        match &self.source {
            Source::Memory(map) => map.get(path).cloned(),
            Source::Disk(root) => {
                let bytes = std::fs::read(root.join(path)).ok()?;
                if bytes.iter().take(8192).any(|&b| b == 0) {
                    return None;
                }
                Some(String::from_utf8_lossy(&bytes).into_owned())
            }
        }
    }

    /// Tracked GitHub Actions workflow files.
    pub fn workflows(&self) -> Vec<&String> {
        self.files
            .iter()
            .filter(|f| {
                f.starts_with(".github/workflows/")
                    && !f[".github/workflows/".len()..].contains('/')
                    && (f.ends_with(".yml") || f.ends_with(".yaml"))
            })
            .collect()
    }

    /// Tracked composite-action definitions (`action.yml` anywhere).
    pub fn actions(&self) -> Vec<&String> {
        self.files
            .iter()
            .filter(|f| {
                let name = f.rsplit('/').next().unwrap_or(f);
                name == "action.yml" || name == "action.yaml"
            })
            .collect()
    }

    /// Tracked Makefiles (`Makefile`, `GNUmakefile`, `*.mk`).
    pub fn makefiles(&self) -> Vec<&String> {
        self.files
            .iter()
            .filter(|f| makefile::is_makefile(f))
            .collect()
    }
}

fn git(runner: &dyn CommandRunner, dir: &str, args: &[&str]) -> Result<String, ClihatchError> {
    let mut full = vec!["-C", dir];
    full.extend_from_slice(args);
    let out = runner
        .run("git", &full, None)
        .map_err(|e| ClihatchError::Git {
            message: format!("could not run git: {e}"),
        })?;
    if !out.success {
        return Err(ClihatchError::Git {
            message: format!("{dir} is not a git work tree: {}", out.stderr.trim()),
        });
    }
    Ok(out.stdout)
}

/// Ecosystems detected from root manifests.
fn languages(repo: &Repo) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (file, lang) in [
        ("Cargo.toml", "rust"),
        ("go.mod", "go"),
        ("pyproject.toml", "python"),
        ("setup.py", "python"),
        ("package.json", "javascript"),
    ] {
        if repo.has(file) && !out.contains(&lang) {
            out.push(lang);
        }
    }
    if repo.has("tsconfig.json") {
        out.retain(|l| *l != "javascript");
        out.push("typescript");
    }
    out
}

/// The GitHub `owner/name` of a remote URL, if it is a GitHub remote.
pub fn github_slug(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("git@github.com:")
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .or_else(|| url.strip_prefix("https://github.com/"))
        .or_else(|| url.strip_prefix("http://github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Ask GitHub whether the repo at `root` (its `origin` remote) is private.
fn detect_visibility(runner: &dyn CommandRunner, root: &Path) -> Result<Visibility, ClihatchError> {
    let root_str = root.to_string_lossy().to_string();
    let url = git(runner, &root_str, &["remote", "get-url", "origin"]).map_err(|_| {
        ClihatchError::Usage {
            message: "--detect-visibility needs an `origin` remote; pass --public or --private"
                .into(),
        }
    })?;
    let slug = github_slug(&url).ok_or_else(|| ClihatchError::Usage {
        message: format!(
            "origin {} is not a GitHub remote; pass --public or --private",
            url.trim()
        ),
    })?;
    let out = runner
        .run(
            "gh",
            &[
                "repo",
                "view",
                &slug,
                "--json",
                "isPrivate",
                "--jq",
                ".isPrivate",
            ],
            None,
        )
        .map_err(|e| ClihatchError::backend("gh", e.to_string()))?;
    if !out.success {
        return Err(ClihatchError::backend("gh", out.stderr));
    }
    match out.stdout.trim() {
        "true" => Ok(Visibility::Private),
        "false" => Ok(Visibility::Public),
        other => Err(ClihatchError::backend(
            "gh",
            format!("unexpected isPrivate value {other:?} for {slug}"),
        )),
    }
}

/// Audit the repository at `opts.path`.
pub fn audit(opts: &AuditOptions) -> Result<AuditReport, ClihatchError> {
    if !opts.path.is_dir() {
        return Err(ClihatchError::Usage {
            message: format!("{} is not a directory", opts.path.display()),
        });
    }
    let repo = Repo::open(&opts.path)?;
    let config = match repo.text(CONFIG_FILE) {
        Some(text) => Some(config::parse(&text)?),
        None => None,
    };
    let (visibility, source) = match (opts.visibility, config.as_ref().and_then(|c| c.visibility)) {
        (Some(v), _) => (v, VisibilitySource::Flag),
        (None, Some(v)) => (v, VisibilitySource::Config),
        (None, None) if opts.detect_visibility => (
            detect_visibility(&SystemRunner, &opts.path)?,
            VisibilitySource::Github,
        ),
        (None, None) => (Visibility::Public, VisibilitySource::Default),
    };
    let rust_toolchain = opts
        .rust_toolchain
        .clone()
        .or_else(|| config.as_ref().and_then(|c| c.rust_toolchain.clone()));
    let mut report = audit_repo(
        repo,
        visibility,
        source,
        rust_toolchain,
        config.as_ref(),
        &opts.only,
    )?;
    report.path = opts.path.display().to_string();
    if config.is_some() {
        report.config = Some(CONFIG_FILE.to_string());
    }
    Ok(report)
}

/// Run the checks over an opened repository.
pub fn audit_repo(
    repo: Repo,
    visibility: Visibility,
    visibility_source: VisibilitySource,
    rust_toolchain: Option<String>,
    config: Option<&Config>,
    only: &[String],
) -> Result<AuditReport, ClihatchError> {
    for id in only {
        if !CHECKS.iter().any(|c| c.id == id) {
            let ids: Vec<&str> = CHECKS.iter().map(|c| c.id).collect();
            return Err(ClihatchError::Usage {
                message: format!("unknown check {id:?} (known: {})", ids.join(", ")),
            });
        }
    }
    let languages = languages(&repo);
    let ctx = Ctx {
        repo,
        visibility,
        rust_toolchain,
    };
    let empty = Config::default();
    let config = config.unwrap_or(&empty);
    let mut allow_used = vec![false; config.allow.len()];
    let mut checks = Vec::new();
    let mut findings = Vec::new();
    let mut suppressed = Vec::new();

    for def in CHECKS {
        if !only.is_empty() && !only.iter().any(|id| id == def.id) {
            continue;
        }
        if let Some(d) = config.disable.iter().find(|d| d.check == def.id) {
            checks.push(CheckResult {
                id: def.id,
                status: "disabled",
                errors: 0,
                warnings: 0,
                reason: Some(d.reason.clone()),
            });
            continue;
        }
        if let Some(reason) = (def.skip)(&ctx) {
            checks.push(CheckResult {
                id: def.id,
                status: "skipped",
                errors: 0,
                warnings: 0,
                reason: Some(reason),
            });
            continue;
        }
        let mut kept = Vec::new();
        for finding in (def.run)(&ctx) {
            let hit = config.allow.iter().position(|a| {
                a.check == finding.check
                    && config::glob_match(&a.path, &finding.path)
                    && a.matches.as_ref().is_none_or(|m| {
                        finding
                            .evidence
                            .as_deref()
                            .is_some_and(|e| e.contains(m.as_str()))
                    })
            });
            match hit {
                Some(i) => {
                    allow_used[i] = true;
                    suppressed.push(Suppressed {
                        finding,
                        reason: config.allow[i].reason.clone(),
                    });
                }
                None => kept.push(finding),
            }
        }
        // An allow entry that hides nothing is stale: say so, or it will
        // silently hide a future, unrelated finding.
        for (i, entry) in config.allow.iter().enumerate() {
            if entry.check == def.id && !allow_used[i] {
                kept.push(Finding {
                    check: def.id,
                    severity: Severity::Warning,
                    path: CONFIG_FILE.to_string(),
                    line: None,
                    message: "allow entry matches no finding".into(),
                    evidence: Some(entry.describe()),
                    hint: "remove the stale [[allow]] entry, or fix its path/match".into(),
                });
            }
        }
        let errors = kept
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        let warnings = kept.len() - errors;
        checks.push(CheckResult {
            id: def.id,
            status: if errors > 0 {
                "fail"
            } else if warnings > 0 {
                "warn"
            } else {
                "pass"
            },
            errors,
            warnings,
            reason: None,
        });
        findings.extend(kept);
    }

    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warnings = findings.len() - errors;
    Ok(AuditReport {
        path: String::new(),
        visibility,
        visibility_source,
        languages,
        config: None,
        checks,
        findings,
        suppressed,
        errors,
        warnings,
        passed: errors == 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(files: &[(&str, &str)], config: Option<&str>) -> AuditReport {
        let cfg = config.map(|c| config::parse(c).unwrap());
        audit_repo(
            Repo::from_files(files),
            Visibility::Public,
            VisibilitySource::Flag,
            None,
            cfg.as_ref(),
            &["private-ips".to_string()],
        )
        .unwrap()
    }

    #[test]
    fn allow_entry_suppresses_with_reason_and_stale_entries_warn() {
        let files = [("src/a.rs", "let ip = \"10.123.45.67\";\n")];
        let report = run(&files, None);
        assert_eq!(report.errors, 1);
        assert!(!report.passed);

        let cfg = "[[allow]]\ncheck = \"private-ips\"\npath = \"src/*.rs\"\nmatch = \"10.123.45.67\"\nreason = \"resolver test\"\n";
        let report = run(&files, Some(cfg));
        assert_eq!(report.errors, 0, "{:?}", report.findings);
        assert!(report.passed);
        assert_eq!(report.suppressed.len(), 1);
        assert_eq!(report.suppressed[0].reason, "resolver test");

        // The same address moved to another file is not covered by the entry,
        // and the now-unused entry is reported as stale.
        let moved = [("tests/b.rs", "let ip = \"10.123.45.67\";\n")];
        let report = run(&moved, Some(cfg));
        assert_eq!(report.errors, 1);
        assert_eq!(report.warnings, 1);
        assert!(report.findings.iter().any(|f| f.path == CONFIG_FILE));
    }

    #[test]
    fn disabled_check_reports_its_reason() {
        let cfg =
            config::parse("[[disable]]\ncheck = \"private-ips\"\nreason = \"lab repo\"\n").unwrap();
        let report = audit_repo(
            Repo::from_files(&[("a.txt", "10.0.0.5\n")]),
            Visibility::Public,
            VisibilitySource::Flag,
            None,
            Some(&cfg),
            &[],
        )
        .unwrap();
        let check = report
            .checks
            .iter()
            .find(|c| c.id == "private-ips")
            .unwrap();
        assert_eq!(check.status, "disabled");
        assert_eq!(check.reason.as_deref(), Some("lab repo"));
        assert!(report.findings.iter().all(|f| f.check != "private-ips"));
    }

    #[test]
    fn unknown_only_check_is_a_usage_error() {
        let err = audit_repo(
            Repo::from_files(&[]),
            Visibility::Public,
            VisibilitySource::Flag,
            None,
            None,
            &["nope".to_string()],
        )
        .unwrap_err();
        assert_eq!(err.kind(), "usage");
    }

    #[test]
    fn github_slugs_from_remote_urls() {
        assert_eq!(
            github_slug("git@github.com:rvben/clihatch.git").as_deref(),
            Some("rvben/clihatch")
        );
        assert_eq!(
            github_slug("https://github.com/rvben/clihatch\n").as_deref(),
            Some("rvben/clihatch")
        );
        assert_eq!(github_slug("https://gitea.example/rvben/x.git"), None);
    }
}
