//! `public-agent-files`: agent instructions and design collateral are not
//! tracked in a public repository.
//!
//! Matched anywhere in the tree, case-insensitively: a `.claude/` directory,
//! `CLAUDE*.md`, `DESIGN.md` and a `.impeccable/` directory. Only tracked
//! files count, so a gitignored local `CLAUDE.md` is fine. In a private repo
//! `.claude/` and `CLAUDE*.md` are allowed; design collateral is never
//! committed, so `DESIGN.md` and `.impeccable/` are warnings there.

use crate::audit::{Ctx, Finding, Severity, Visibility};

pub const ID: &str = "public-agent-files";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Agent,
    Design,
}

fn classify(path: &str) -> Option<Kind> {
    let lower = path.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    let (name, dirs) = segments.split_last()?;
    if dirs.contains(&".claude") {
        return Some(Kind::Agent);
    }
    if dirs.contains(&".impeccable") {
        return Some(Kind::Design);
    }
    if name.starts_with("claude") && name.ends_with(".md") {
        return Some(Kind::Agent);
    }
    if *name == "design.md" {
        return Some(Kind::Design);
    }
    None
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let public = ctx.visibility == Visibility::Public;
    ctx.repo
        .files()
        .iter()
        .filter_map(|path| {
            let kind = classify(path)?;
            let severity = match (kind, public) {
                (_, true) => Severity::Error,
                (Kind::Design, false) => Severity::Warning,
                (Kind::Agent, false) => return None,
            };
            let what = match kind {
                Kind::Agent => "agent instructions",
                Kind::Design => "design collateral",
            };
            let place = if public { "a public repo" } else { "the repo" };
            Some(Finding {
                check: ID,
                severity,
                path: path.clone(),
                line: None,
                message: format!("{what} tracked in {place}"),
                evidence: Some(path.clone()),
                hint: format!(
                    "untrack it (`git rm --cached {path}`) and make sure a gitignore covers it"
                ),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::checks::testing::{ctx, private_ctx};

    const FILES: &[(&str, &str)] = &[
        ("CLAUDE.md", ""),
        ("docs/CLAUDE.local.md", ""),
        (".claude/settings.json", ""),
        ("DESIGN.md", ""),
        (".impeccable/config.json", ""),
        ("README.md", ""),
        ("AGENTS.md", ""),
        ("docs/design.md.txt", ""),
    ];

    #[test]
    fn public_repo_errors_on_every_tracked_agent_or_design_file() {
        let f = run(&ctx(FILES));
        let paths: Vec<_> = f.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths.len(), 5, "{paths:?}");
        assert!(f.iter().all(|f| f.severity == Severity::Error));
        assert!(!paths.contains(&"README.md") && !paths.contains(&"AGENTS.md"));
    }

    #[test]
    fn nested_and_differently_cased_paths_are_caught() {
        let f = run(&ctx(&[("web/Design.md", ""), ("sub/.Claude/x", "")]));
        assert_eq!(f.len(), 2);
    }

    #[test]
    fn private_repo_allows_agent_files_and_warns_on_design() {
        let f = run(&private_ctx(FILES));
        let paths: Vec<_> = f.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec![".impeccable/config.json", "DESIGN.md"]);
        assert!(f.iter().all(|f| f.severity == Severity::Warning));
    }
}
