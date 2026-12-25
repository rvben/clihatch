//! `release-via-vership`: releases are cut with vership, not hand-rolled
//! Makefile targets.
//!
//! Flagged in any Makefile: a recipe that creates a git tag (listing,
//! verifying or deleting tags is fine), and `cargo update` in a release-like
//! target (its name contains release, bump, tag, version, publish or ship).
//! These are errors when nothing uses vership, and warnings ("a second release
//! path") when vership is used (a tracked `vership.toml`, or a Makefile recipe
//! or workflow step running `vership`).

use crate::audit::makefile;
use crate::audit::shell;
use crate::audit::workflow;
use crate::audit::{Ctx, Finding, Severity};

use super::clip;

pub const ID: &str = "release-via-vership";

const RELEASE_WORDS: &[&str] = &["release", "bump", "tag", "version", "publish", "ship"];

/// Read-only `git tag` options: with any of these the command creates nothing.
const READ_ONLY_TAG: &[&str] = &[
    "-l",
    "--list",
    "--contains",
    "--no-contains",
    "--points-at",
    "--merged",
    "--no-merged",
    "-d",
    "--delete",
    "-v",
    "--verify",
    "-n",
    "--column",
    "--sort",
    "--format",
];

/// Does this command create a git tag?
fn creates_tag(words: &[String]) -> bool {
    let Some(git) = words.iter().position(|w| w == "git") else {
        return false;
    };
    let mut i = git + 1;
    // Global options before the subcommand.
    while let Some(w) = words.get(i) {
        match w.as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" => i += 2,
            w if w.starts_with('-') => i += 1,
            _ => break,
        }
    }
    if words.get(i).map(String::as_str) != Some("tag") {
        return false;
    }
    let args = &words[i + 1..];
    !args.is_empty()
        && !args
            .iter()
            .any(|a| READ_ONLY_TAG.contains(&a.split('=').next().unwrap_or(a)))
}

fn is_cargo_update(words: &[String]) -> bool {
    words.first().is_some_and(|w| w == "cargo") && words.get(1).is_some_and(|w| w == "update")
}

fn first_word_is_vership(command: &str) -> bool {
    shell::commands(command).iter().any(|(_, c)| {
        shell::command_words(c)
            .first()
            .is_some_and(|w| w.rsplit('/').next() == Some("vership"))
    })
}

fn uses_vership(ctx: &Ctx) -> bool {
    if ctx.repo.has("vership.toml") {
        return true;
    }
    for path in ctx.repo.makefiles() {
        if let Some(text) = ctx.repo.text(path)
            && makefile::parse(&text)
                .iter()
                .flat_map(|r| &r.commands)
                .any(|(_, c)| first_word_is_vership(c))
        {
            return true;
        }
    }
    for path in ctx.repo.workflows() {
        if let Some(text) = ctx.repo.text(path)
            && workflow::parse(&text)
                .runs
                .iter()
                .flat_map(|s| &s.body)
                .any(|(_, l)| first_word_is_vership(l))
        {
            return true;
        }
    }
    false
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let vership = uses_vership(ctx);
    let severity = if vership {
        Severity::Warning
    } else {
        Severity::Error
    };
    let mut out = Vec::new();
    for path in ctx.repo.makefiles() {
        let Some(text) = ctx.repo.text(path) else {
            continue;
        };
        for rule in makefile::parse(&text) {
            let release_like = rule.targets.iter().any(|t| {
                let t = t.to_ascii_lowercase();
                RELEASE_WORDS.iter().any(|w| t.contains(w))
            });
            let target = rule.targets.join(" ");
            for (line, command) in &rule.commands {
                for (_, simple) in shell::commands(command) {
                    let words = shell::command_words(&simple);
                    let what = if creates_tag(&words) {
                        "creates a git tag by hand"
                    } else if release_like && is_cargo_update(&words) {
                        "runs `cargo update` while releasing"
                    } else {
                        continue;
                    };
                    let message = if vership {
                        format!("target `{target}` {what}: a second release path next to vership")
                    } else {
                        format!("target `{target}` {what} instead of using vership")
                    };
                    out.push(Finding {
                        check: ID,
                        severity,
                        path: path.clone(),
                        line: Some(*line),
                        message,
                        evidence: Some(clip(&simple)),
                        hint: "release with vership (`vership bump patch --prepare`, then `vership release`) and delete the hand-rolled target".into(),
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::checks::testing::ctx;

    const HAND_ROLLED: &str = "\
update-deps:
\tcargo update

release:
\t@cargo update
\t@git tag $$VERSION
\t@git push origin $$VERSION
";

    #[test]
    fn hand_rolled_release_without_vership_is_an_error() {
        let f = run(&ctx(&[("Makefile", HAND_ROLLED)]));
        let lines: Vec<_> = f.iter().map(|f| f.line.unwrap()).collect();
        // `cargo update` in update-deps (line 2) is routine, not a release.
        assert_eq!(lines, vec![5, 6], "{f:?}");
        assert!(f.iter().all(|f| f.severity == Severity::Error));
    }

    #[test]
    fn tag_target_under_another_name_is_still_caught() {
        let mk = "ship-it:\n\tgit -C . tag -a v1.0.0 -m release\n";
        assert_eq!(run(&ctx(&[("Makefile", mk)])).len(), 1);
        let mk = "tags:\n\tgit tag --list\n\tgit tag -d old\n";
        assert!(run(&ctx(&[("Makefile", mk)])).is_empty());
    }

    #[test]
    fn with_vership_a_second_path_is_a_warning() {
        let mk = format!("{HAND_ROLLED}\nrelease-patch:\n\tvership bump patch\n");
        let f = run(&ctx(&[("Makefile", &mk)]));
        assert_eq!(f.len(), 2);
        assert!(f.iter().all(|f| f.severity == Severity::Warning));
    }

    #[test]
    fn vership_only_passes() {
        let mk = "release-patch:\n\tvership bump patch\n";
        assert!(run(&ctx(&[("Makefile", mk), ("vership.toml", "")])).is_empty());
    }
}
