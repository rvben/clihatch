//! `rust-consistency` (repos with a root Cargo.toml):
//! - every package of the root and its workspace members uses edition 2024;
//! - a `rust-toolchain.toml` is tracked, with the expected channel when one is
//!   given (`--rust-toolchain`, or `rust_toolchain` in the config);
//! - `Cargo.lock` is tracked when any package builds a binary;
//! - `rust-version` is declared (a warning when not);
//! - a declared `rust-version` is verified: a Makefile target named `*msrv*`
//!   that runs a pinned toolchain (`cargo +<version>`, `rustup run`, `cargo
//!   msrv`), or a workflow or Makefile line naming the exact version next to
//!   cargo, rustup or a toolchain key. An MSRV target that no workflow runs is
//!   a warning.

use toml::{Table, Value};

use crate::audit::config::glob_match;
use crate::audit::makefile;
use crate::audit::shell;
use crate::audit::workflow;
use crate::audit::{Ctx, Finding, Severity};

pub const ID: &str = "rust-consistency";

pub fn skip(ctx: &Ctx) -> Option<String> {
    (!ctx.repo.has("Cargo.toml")).then(|| "no root Cargo.toml".to_string())
}

fn finding(
    severity: Severity,
    path: &str,
    line: Option<usize>,
    message: String,
    evidence: Option<String>,
    hint: &str,
) -> Finding {
    Finding {
        check: ID,
        severity,
        path: path.to_string(),
        line,
        message,
        evidence,
        hint: hint.to_string(),
    }
}

/// The 1-based line of the first `key = ...` in `text`.
fn line_of(text: &str, key: &str) -> Option<usize> {
    text.lines()
        .position(|l| {
            let t = l.trim_start();
            t.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with('=') || rest.starts_with('.'))
        })
        .map(|i| i + 1)
}

fn get<'a>(table: &'a Table, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let v = table.get(*first)?;
    if rest.is_empty() {
        Some(v)
    } else {
        get(v.as_table()?, rest)
    }
}

/// A package field: its own string, or the workspace's when it says
/// `{ workspace = true }`.
fn package_field(pkg: &Table, root: &Table, field: &str) -> Option<String> {
    match pkg.get(field)? {
        Value::String(s) => Some(s.clone()),
        Value::Table(t) if t.get("workspace").and_then(Value::as_bool) == Some(true) => {
            get(root, &["workspace", "package", field])
                .and_then(Value::as_str)
                .map(str::to_string)
        }
        _ => None,
    }
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let repo = &ctx.repo;
    let mut out = Vec::new();
    let Some(root_text) = repo.text("Cargo.toml") else {
        return out;
    };
    let root: Table = match root_text.parse() {
        Ok(t) => t,
        Err(e) => {
            out.push(finding(
                Severity::Error,
                "Cargo.toml",
                None,
                format!("Cargo.toml does not parse: {e}"),
                None,
                "fix the manifest",
            ));
            return out;
        }
    };

    // The root and its workspace members (fixture crates elsewhere in the
    // tree are not part of the build).
    let members: Vec<String> = get(&root, &["workspace", "members"])
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let excluded: Vec<String> = get(&root, &["workspace", "exclude"])
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut manifests: Vec<(String, String, Table)> =
        vec![("Cargo.toml".into(), root_text.clone(), root.clone())];
    for path in repo.files() {
        if path == "Cargo.toml" || path.rsplit('/').next() != Some("Cargo.toml") {
            continue;
        }
        let dir = dir_of(path);
        let member = members
            .iter()
            .any(|m| glob_match(m.trim_end_matches('/'), dir))
            && !excluded
                .iter()
                .any(|m| glob_match(m.trim_end_matches('/'), dir));
        if !member {
            continue;
        }
        if let Some(text) = repo.text(path)
            && let Ok(table) = text.parse::<Table>()
        {
            manifests.push((path.clone(), text, table));
        }
    }

    // Edition.
    if let Some(ws) = get(&root, &["workspace", "package", "edition"]).and_then(Value::as_str)
        && ws != "2024"
    {
        out.push(finding(
            Severity::Error,
            "Cargo.toml",
            line_of(&root_text, "edition"),
            format!("[workspace.package] edition is {ws}, not 2024"),
            Some(format!("edition = \"{ws}\"")),
            "set `edition = \"2024\"` (run `cargo fix --edition` first)",
        ));
    }
    let mut binary = false;
    for (path, text, table) in &manifests {
        let Some(pkg) = table.get("package").and_then(Value::as_table) else {
            continue;
        };
        let explicit = matches!(pkg.get("edition"), Some(Value::String(_)));
        let edition = package_field(pkg, &root, "edition").unwrap_or_else(|| "2015".into());
        if edition != "2024" && (explicit || pkg.get("edition").is_none()) {
            out.push(finding(
                Severity::Error,
                path,
                line_of(text, "edition"),
                format!("package edition is {edition}, not 2024"),
                Some(format!("edition = \"{edition}\"")),
                "set `edition = \"2024\"` (run `cargo fix --edition` first)",
            ));
        }
        let dir = dir_of(path);
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        binary |= table.get("bin").is_some()
            || repo.has(&format!("{prefix}src/main.rs"))
            || repo
                .files()
                .iter()
                .any(|f| f.starts_with(&format!("{prefix}src/bin/")));
    }

    // Toolchain file.
    if repo.has("rust-toolchain.toml") {
        let text = repo.text("rust-toolchain.toml").unwrap_or_default();
        let channel = text.parse::<Table>().ok().and_then(|t| {
            get(&t, &["toolchain", "channel"])
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        match (&ctx.rust_toolchain, channel) {
            (Some(want), Some(have)) if *want != have => out.push(finding(
                Severity::Error,
                "rust-toolchain.toml",
                line_of(&text, "channel"),
                format!("toolchain channel is {have}, expected {want}"),
                Some(format!("channel = \"{have}\"")),
                "set the channel to the fleet toolchain",
            )),
            (_, None) => out.push(finding(
                Severity::Error,
                "rust-toolchain.toml",
                None,
                "rust-toolchain.toml has no [toolchain] channel".into(),
                None,
                "pin an exact channel, e.g. `channel = \"1.100.1\"`",
            )),
            _ => {}
        }
    } else if repo.has("rust-toolchain") {
        out.push(finding(
            Severity::Error,
            "rust-toolchain",
            None,
            "legacy rust-toolchain file instead of rust-toolchain.toml".into(),
            None,
            "rename it to rust-toolchain.toml with a [toolchain] channel",
        ));
    } else {
        out.push(finding(
            Severity::Error,
            "rust-toolchain.toml",
            None,
            "no rust-toolchain.toml".into(),
            None,
            "add rust-toolchain.toml with `[toolchain] channel = \"<fleet version>\"`, profile and components",
        ));
    }

    if binary && !repo.has("Cargo.lock") {
        out.push(finding(
            Severity::Error,
            "Cargo.lock",
            None,
            "a binary crate without a tracked Cargo.lock".into(),
            None,
            "commit Cargo.lock so installs and CI build the tested dependency set",
        ));
    }

    // rust-version and its verification.
    let rust_version = root
        .get("package")
        .and_then(Value::as_table)
        .and_then(|p| package_field(p, &root, "rust-version"))
        .or_else(|| {
            get(&root, &["workspace", "package", "rust-version"])
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    match rust_version {
        None => out.push(finding(
            Severity::Warning,
            "Cargo.toml",
            None,
            "no rust-version (MSRV) declared".into(),
            None,
            "declare `rust-version` and add an `msrv` make target plus a CI job that runs it",
        )),
        Some(rv) => {
            if let Some(f) = msrv_unverified(ctx, &rv, &root_text) {
                out.push(f);
            }
        }
    }
    out
}

/// Does `line` name `version` as a whole token?
fn names_version(line: &str, version: &str) -> bool {
    line.match_indices(version).any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + version.len()..].chars().next();
        let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_ascii_digit() || c == '.'));
        edge(before) && edge(after)
    })
}

fn toolchain_context(line: &str) -> bool {
    [
        "cargo",
        "toolchain",
        "rustup",
        "RUSTUP_TOOLCHAIN",
        "msrv",
        "MSRV",
    ]
    .iter()
    .any(|k| line.contains(k))
}

fn msrv_unverified(ctx: &Ctx, rv: &str, root_text: &str) -> Option<Finding> {
    let repo = &ctx.repo;
    let mut msrv_targets: Vec<String> = Vec::new();
    let mut verified_in_ci = false;
    for path in repo.makefiles() {
        let Some(text) = repo.text(path) else {
            continue;
        };
        for rule in makefile::parse(&text) {
            let named = rule
                .targets
                .iter()
                .any(|t| t.to_ascii_lowercase().contains("msrv"));
            let pinned = rule.commands.iter().any(|(_, c)| {
                c.contains("cargo +")
                    || c.contains("rustup run")
                    || c.contains("cargo msrv")
                    || c.contains("cargo-msrv")
            });
            let literal = rule
                .commands
                .iter()
                .any(|(_, c)| names_version(c, rv) && toolchain_context(c));
            if (named && pinned) || literal {
                msrv_targets.extend(rule.targets.iter().cloned());
            }
        }
    }
    let mut make_calls: Vec<String> = Vec::new();
    for path in repo.workflows() {
        let Some(text) = repo.text(path) else {
            continue;
        };
        for line in text.lines() {
            if names_version(line, rv) && toolchain_context(line) {
                verified_in_ci = true;
            }
        }
        for step in workflow::parse(&text).runs {
            for (_, l) in &step.body {
                for (_, c) in shell::commands(l) {
                    let w = shell::command_words(&c);
                    if w.first().is_some_and(|f| f == "make") {
                        make_calls.extend(w[1..].iter().cloned());
                    }
                }
            }
        }
    }
    if verified_in_ci {
        return None;
    }
    let line = line_of(root_text, "rust-version");
    if msrv_targets.is_empty() {
        return Some(finding(
            Severity::Error,
            "Cargo.toml",
            line,
            format!("rust-version {rv} is declared but nothing checks it"),
            Some(format!("rust-version = \"{rv}\"")),
            "add an `msrv` make target (`cargo +$(MSRV) check --locked`) and a CI job running `make msrv`",
        ));
    }
    let run_by_ci = msrv_targets.iter().any(|t| make_calls.contains(t));
    if !repo.workflows().is_empty() && !run_by_ci {
        return Some(finding(
            Severity::Warning,
            "Cargo.toml",
            line,
            format!(
                "rust-version {rv} has a make target ({}) but no workflow runs it",
                msrv_targets.join(", ")
            ),
            Some(format!("rust-version = \"{rv}\"")),
            "add a CI job step `run: make msrv`",
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Ctx;
    use crate::audit::checks::testing::ctx;

    const CARGO: &str = "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2024\"\nrust-version = \"1.90\"\n";
    const TOOLCHAIN: &str = "[toolchain]\nchannel = \"1.100.1\"\n";
    const MAKE: &str = "MSRV := 1.90\nmsrv:\n\trustup toolchain install $(MSRV)\n\tcargo +$(MSRV) check --locked\n";
    const CI: &str = "jobs:\n  msrv:\n    steps:\n      - run: make msrv\n";

    fn good() -> Vec<(&'static str, &'static str)> {
        vec![
            ("Cargo.toml", CARGO),
            ("Cargo.lock", ""),
            ("src/main.rs", ""),
            ("rust-toolchain.toml", TOOLCHAIN),
            ("Makefile", MAKE),
            (".github/workflows/ci.yml", CI),
        ]
    }

    fn with(
        files: &[(&'static str, &'static str)],
        path: &'static str,
        content: Option<&'static str>,
    ) -> Vec<(&'static str, &'static str)> {
        let mut v: Vec<_> = files.iter().filter(|(p, _)| *p != path).cloned().collect();
        if let Some(c) = content {
            v.push((path, c));
        }
        v
    }

    fn messages(files: &[(&str, &str)]) -> Vec<String> {
        run(&ctx(files)).into_iter().map(|f| f.message).collect()
    }

    #[test]
    fn consistent_repo_passes() {
        assert_eq!(messages(&good()), Vec::<String>::new());
        assert!(skip(&ctx(&[("go.mod", "")])).is_some());
    }

    #[test]
    fn each_gap_is_reported() {
        let old = CARGO.replace("2024", "2021");
        let m = messages(&with(
            &good(),
            "Cargo.toml",
            Some(Box::leak(old.into_boxed_str())),
        ));
        assert!(m.iter().any(|m| m.contains("edition is 2021")), "{m:?}");

        let m = messages(&with(&good(), "rust-toolchain.toml", None));
        assert!(m.iter().any(|m| m == "no rust-toolchain.toml"), "{m:?}");

        let m = messages(&with(&good(), "Cargo.lock", None));
        assert!(m.iter().any(|m| m.contains("Cargo.lock")), "{m:?}");

        let no_rv = CARGO.replace("rust-version = \"1.90\"\n", "");
        let f = run(&ctx(&with(
            &good(),
            "Cargo.toml",
            Some(Box::leak(no_rv.into_boxed_str())),
        )));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Warning);
    }

    #[test]
    fn library_without_lock_is_fine() {
        let files = with(&with(&good(), "Cargo.lock", None), "src/main.rs", Some(""));
        let files = with(&files, "src/main.rs", None);
        assert!(!messages(&files).iter().any(|m| m.contains("Cargo.lock")));
    }

    #[test]
    fn expected_toolchain_mismatch_is_an_error() {
        let c = Ctx {
            rust_toolchain: Some("1.100.1".into()),
            ..ctx(&with(
                &good(),
                "rust-toolchain.toml",
                Some("[toolchain]\nchannel = \"1.100.0\"\n"),
            ))
        };
        let f = run(&c);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].line, Some(2));
    }

    #[test]
    fn msrv_must_be_checked_and_run() {
        // No msrv target and nothing in CI: a false claim.
        let f = run(&ctx(&with(
            &good(),
            "Makefile",
            Some("test:\n\tcargo test\n"),
        )));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Error);
        assert_eq!(f[0].line, Some(5));

        // The target exists but CI runs another one.
        let f = run(&ctx(&with(
            &good(),
            ".github/workflows/ci.yml",
            Some("jobs:\n  t:\n    steps:\n      - run: make test\n"),
        )));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Warning);

        // A target named msrv that does not pin a toolchain proves nothing.
        let f = run(&ctx(&with(
            &good(),
            "Makefile",
            Some("msrv:\n\tcargo check\n"),
        )));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Error);

        // A workflow that installs the exact MSRV toolchain verifies it.
        let ci = "jobs:\n  m:\n    steps:\n      - uses: dtolnay/rust-toolchain@df2a88e9fe4098bad09cb42c3dec7187f15861fc\n        with:\n          toolchain: 1.90\n";
        let files = with(
            &with(&good(), "Makefile", None),
            ".github/workflows/ci.yml",
            Some(ci),
        );
        assert_eq!(messages(&files), Vec::<String>::new());

        // ... but not a different version that merely contains the digits.
        let ci = ci.replace("1.90", "1.901");
        let files = with(
            &with(&good(), "Makefile", None),
            ".github/workflows/ci.yml",
            Some(Box::leak(ci.into_boxed_str())),
        );
        assert_eq!(messages(&files).len(), 1);
    }

    #[test]
    fn workspace_members_are_checked_and_fixtures_ignored() {
        let root = "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nedition = \"2024\"\nrust-version = \"1.90\"\n";
        let member_ok = "[package]\nname = \"a\"\nedition.workspace = true\n";
        let member_old = "[package]\nname = \"b\"\nedition = \"2021\"\n";
        let files = vec![
            ("Cargo.toml", root),
            ("crates/a/Cargo.toml", member_ok),
            ("crates/b/Cargo.toml", member_old),
            ("tests/fixtures/old/Cargo.toml", member_old),
            ("rust-toolchain.toml", TOOLCHAIN),
            ("Makefile", MAKE),
            (".github/workflows/ci.yml", CI),
        ];
        let f = run(&ctx(&files));
        let paths: Vec<_> = f.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["crates/b/Cargo.toml"], "{f:?}");
    }
}
