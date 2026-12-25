//! `repo-docs`: the files a published repository owes its users.
//!
//! - A public repo tracks a license file (`LICENSE*`, `LICENCE*`, `COPYING*`
//!   at the root) and a `SECURITY.md` (root, `.github/` or `docs/`, where
//!   GitHub looks for it).
//! - When Cargo.toml, pyproject.toml or package.json declares a license, every
//!   license in the expression has a license file with that text. The text is
//!   identified by its standard wording (MIT, Apache-2.0, BSD-2/3-Clause, ISC,
//!   MPL-2.0, GPL/LGPL/AGPL, Unlicense); an unrecognized text is a warning.
//! - A README without any badge is a warning.

use toml::{Table, Value};

use crate::audit::{Ctx, Finding, Severity, Visibility};

pub const ID: &str = "repo-docs";

fn finding(
    severity: Severity,
    path: &str,
    line: Option<usize>,
    message: String,
    hint: &str,
) -> Finding {
    Finding {
        check: ID,
        severity,
        path: path.to_string(),
        line,
        message,
        evidence: None,
        hint: hint.to_string(),
    }
}

fn license_files(ctx: &Ctx) -> Vec<&String> {
    ctx.repo
        .files()
        .iter()
        .filter(|f| {
            !f.contains('/') && {
                let up = f.to_ascii_uppercase();
                up.starts_with("LICENSE") || up.starts_with("LICENCE") || up.starts_with("COPYING")
            }
        })
        .collect()
}

/// Identify a license by its standard wording.
pub fn identify(text: &str) -> Option<&'static str> {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let has = |s: &str| t.contains(s);
    if has("Permission is hereby granted, free of charge") {
        Some("MIT")
    } else if has("Apache License") && has("Version 2.0") {
        Some("Apache-2.0")
    } else if has("Mozilla Public License") && (has("Version 2.0") || has("version 2.0")) {
        Some("MPL-2.0")
    } else if has("GNU AFFERO GENERAL PUBLIC LICENSE") {
        Some("AGPL-3.0")
    } else if has("GNU LESSER GENERAL PUBLIC LICENSE") {
        Some(if has("Version 3") {
            "LGPL-3.0"
        } else {
            "LGPL-2.1"
        })
    } else if has("GNU GENERAL PUBLIC LICENSE") {
        Some(if has("Version 3") {
            "GPL-3.0"
        } else {
            "GPL-2.0"
        })
    } else if has(
        "Permission to use, copy, modify, and/or distribute this software for any purpose",
    ) {
        Some("ISC")
    } else if has("Redistribution and use in source and binary forms") {
        Some(if has("Neither the name") {
            "BSD-3-Clause"
        } else {
            "BSD-2-Clause"
        })
    } else if has("This is free and unencumbered software released into the public domain") {
        Some("Unlicense")
    } else {
        None
    }
}

/// Normalize an SPDX id to the family `identify` reports.
fn normalize(id: &str) -> String {
    let id = id.trim().trim_end_matches('+');
    for suffix in ["-only", "-or-later"] {
        if let Some(base) = id.strip_suffix(suffix) {
            return base.to_string();
        }
    }
    id.to_string()
}

/// The license ids of an SPDX expression (`MIT OR Apache-2.0`, `MIT/Apache-2.0`).
fn expression_ids(expr: &str) -> Vec<String> {
    expr.replace(['(', ')', '/'], " ")
        .split_whitespace()
        .filter(|w| !matches!(*w, "OR" | "AND" | "WITH" | "or" | "and"))
        .map(normalize)
        .collect()
}

/// The declared license expression and where it was declared.
fn declared(ctx: &Ctx) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    if let Some(table) = ctx
        .repo
        .text("Cargo.toml")
        .and_then(|t| t.parse::<Table>().ok())
    {
        let lic = table
            .get("package")
            .and_then(|p| p.get("license"))
            .and_then(Value::as_str)
            .or_else(|| {
                table
                    .get("workspace")
                    .and_then(|w| w.get("package"))
                    .and_then(|p| p.get("license"))
                    .and_then(Value::as_str)
            });
        if let Some(l) = lic {
            out.push((l.to_string(), "Cargo.toml"));
        }
    }
    if let Some(table) = ctx
        .repo
        .text("pyproject.toml")
        .and_then(|t| t.parse::<Table>().ok())
    {
        let lic = table.get("project").and_then(|p| p.get("license"));
        let expr = match lic {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Table(t)) => t.get("text").and_then(Value::as_str).map(str::to_string),
            _ => None,
        };
        if let Some(e) = expr {
            out.push((e, "pyproject.toml"));
        }
    }
    if let Some(json) = ctx
        .repo
        .text("package.json")
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        && let Some(l) = json.get("license").and_then(|v| v.as_str())
        && l != "UNLICENSED"
        && !l.starts_with("SEE LICENSE")
    {
        out.push((l.to_string(), "package.json"));
    }
    out
}

fn has_badge(readme: &str) -> bool {
    readme.contains("[![")
        || readme.contains("shields.io")
        || readme.contains("/badge.svg")
        || readme.contains("badge") && readme.contains("<img")
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let public = ctx.visibility == Visibility::Public;
    let mut out = Vec::new();
    let files = license_files(ctx);
    let identified: Vec<(&String, Option<&'static str>)> = files
        .iter()
        .map(|f| (*f, ctx.repo.text(f).as_deref().and_then(identify)))
        .collect();

    if files.is_empty() && public {
        out.push(finding(
            Severity::Error,
            "LICENSE",
            None,
            "no license file in a public repo".into(),
            "add LICENSE with the full text of the declared license",
        ));
    }
    let declared = declared(ctx);
    if !files.is_empty() {
        for (expr, source) in &declared {
            for id in expression_ids(expr) {
                if identified.iter().any(|(_, got)| *got == Some(id.as_str())) {
                    continue;
                }
                let unknown: Vec<&str> = identified
                    .iter()
                    .filter(|(_, got)| got.is_none())
                    .map(|(f, _)| f.as_str())
                    .collect();
                if unknown.is_empty() {
                    let found: Vec<String> = identified
                        .iter()
                        .map(|(f, got)| format!("{f}: {}", got.unwrap_or("?")))
                        .collect();
                    out.push(finding(
                        Severity::Error,
                        files[0],
                        None,
                        format!(
                            "{source} declares {id}, but the license files hold {}",
                            found.join(", ")
                        ),
                        "make the license file and the manifest's `license` agree",
                    ));
                } else {
                    out.push(finding(
                        Severity::Warning,
                        unknown[0],
                        None,
                        format!(
                            "{source} declares {id}; could not recognize the license text in {}",
                            unknown.join(", ")
                        ),
                        "use the license's standard text",
                    ));
                }
            }
        }
    }

    if public {
        let security = ctx.repo.files().iter().any(|f| {
            let lower = f.to_ascii_lowercase();
            matches!(
                lower.as_str(),
                "security.md" | ".github/security.md" | "docs/security.md"
            )
        });
        if !security {
            out.push(finding(
                Severity::Error,
                "SECURITY.md",
                None,
                "no SECURITY.md in a public repo".into(),
                "add SECURITY.md saying how to report a vulnerability privately (GitHub security advisories)",
            ));
        }
    }

    let readme = ctx
        .repo
        .files()
        .iter()
        .find(|f| !f.contains('/') && f.to_ascii_uppercase().starts_with("README"));
    match readme {
        Some(path) => {
            if !ctx.repo.text(path).is_some_and(|t| has_badge(&t)) {
                out.push(finding(
                    Severity::Warning,
                    path,
                    None,
                    "README has no badges".into(),
                    "add CI and registry badges at the top of the README",
                ));
            }
        }
        None if public => out.push(finding(
            Severity::Warning,
            "README.md",
            None,
            "no README".into(),
            "add a README.md",
        )),
        None => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::checks::testing::{ctx, private_ctx};

    const MIT: &str = "MIT License\n\nCopyright (c) 2026 A\n\nPermission is hereby granted, free of charge, to any person\nobtaining a copy...";
    const APACHE: &str = "                                 Apache License\n                           Version 2.0, January 2004\n";
    const README: &str =
        "# x\n\n[![CI](https://github.com/o/x/actions/workflows/ci.yml/badge.svg)](...)\n";
    const CARGO_MIT: &str = "[package]\nname = \"x\"\nlicense = \"MIT\"\n";

    fn messages(c: &Ctx) -> Vec<String> {
        run(c).into_iter().map(|f| f.message).collect()
    }

    #[test]
    fn complete_public_repo_passes() {
        let c = ctx(&[
            ("LICENSE", MIT),
            ("SECURITY.md", ""),
            ("README.md", README),
            ("Cargo.toml", CARGO_MIT),
        ]);
        assert_eq!(messages(&c), Vec::<String>::new());
    }

    #[test]
    fn missing_files_in_public_repo_are_errors() {
        let c = ctx(&[("README.md", README), ("Cargo.toml", CARGO_MIT)]);
        let f = run(&c);
        let paths: Vec<_> = f.iter().map(|f| (f.path.as_str(), f.severity)).collect();
        assert_eq!(
            paths,
            vec![
                ("LICENSE", Severity::Error),
                ("SECURITY.md", Severity::Error)
            ]
        );
        // A SECURITY.md under .github/ counts; one in a random folder does not.
        let c = ctx(&[
            ("LICENSE", MIT),
            (".github/SECURITY.md", ""),
            ("README.md", README),
        ]);
        assert!(messages(&c).is_empty());
        let c = ctx(&[
            ("LICENSE", MIT),
            ("src/SECURITY.md", ""),
            ("README.md", README),
        ]);
        assert_eq!(messages(&c).len(), 1);
    }

    #[test]
    fn private_repo_needs_neither() {
        let c = private_ctx(&[("README.md", README), ("Cargo.toml", CARGO_MIT)]);
        assert!(messages(&c).is_empty());
    }

    #[test]
    fn declared_license_must_match_the_text() {
        let c = ctx(&[
            ("LICENSE", APACHE),
            ("SECURITY.md", ""),
            ("README.md", README),
            ("Cargo.toml", CARGO_MIT),
        ]);
        let m = messages(&c);
        assert_eq!(m.len(), 1, "{m:?}");
        assert!(
            m[0].contains("declares MIT") && m[0].contains("Apache-2.0"),
            "{m:?}"
        );

        let dual = "[package]\nlicense = \"MIT OR Apache-2.0\"\n";
        let c = ctx(&[
            ("LICENSE-MIT", MIT),
            ("LICENSE-APACHE", APACHE),
            ("SECURITY.md", ""),
            ("README.md", README),
            ("Cargo.toml", dual),
        ]);
        assert!(messages(&c).is_empty());
        let c = ctx(&[
            ("LICENSE-MIT", MIT),
            ("SECURITY.md", ""),
            ("README.md", README),
            ("Cargo.toml", dual),
        ]);
        assert_eq!(messages(&c).len(), 1);

        let py = "[project]\nname = \"x\"\nlicense = { text = \"MIT\" }\n";
        let c = ctx(&[
            ("LICENSE", APACHE),
            ("SECURITY.md", ""),
            ("README.md", README),
            ("pyproject.toml", py),
        ]);
        assert_eq!(messages(&c).len(), 1);
        let pkg = "{\"name\": \"x\", \"license\": \"MIT\"}";
        let c = ctx(&[
            ("LICENSE", MIT),
            ("SECURITY.md", ""),
            ("README.md", README),
            ("package.json", pkg),
        ]);
        assert!(messages(&c).is_empty());
    }

    #[test]
    fn badge_less_readme_is_only_a_warning() {
        let c = ctx(&[
            ("LICENSE", MIT),
            ("SECURITY.md", ""),
            ("README.md", "# x\n"),
        ]);
        let f = run(&c);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Warning);
    }

    #[test]
    fn identifies_common_licenses() {
        assert_eq!(identify(MIT), Some("MIT"));
        assert_eq!(identify(APACHE), Some("Apache-2.0"));
        assert_eq!(identify("some custom terms"), None);
        assert_eq!(expression_ids("MIT/Apache-2.0"), vec!["MIT", "Apache-2.0"]);
        assert_eq!(
            expression_ids("(GPL-3.0-only OR MIT)"),
            vec!["GPL-3.0", "MIT"]
        );
    }
}
