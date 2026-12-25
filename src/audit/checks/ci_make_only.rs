//! `ci-make-only`: every CI step runs a make target, so each step also runs
//! locally and nothing pipeline-specific lives in the workflow files.
//!
//! A `run:` script passes when every simple command in it is one of:
//! - `make` / `gmake` with any arguments, optionally prefixed by `NAME=value`
//!   assignments, with redirections (`> file`, `2>&1`);
//! - glue that runs no tool: `cd`, `set` (e.g. `set -euo pipefail`), `echo`
//!   and `printf`, or `tee` receiving piped output.
//!
//! Comments and blank lines are ignored. Command substitution (`$(...)`,
//! backticks), heredocs and shell control flow are never glue: they are how
//! a tool or a script ends up inline.

use crate::audit::shell::{self, Sep};
use crate::audit::workflow::{self, RunStep};
use crate::audit::{Ctx, Finding, Severity};

use super::clip;

pub const ID: &str = "ci-make-only";

pub fn skip(ctx: &Ctx) -> Option<String> {
    ctx.repo
        .workflows()
        .is_empty()
        .then(|| "no tracked .github/workflows/*.yml".to_string())
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    for path in ctx.repo.workflows() {
        let Some(text) = ctx.repo.text(path) else {
            continue;
        };
        for step in workflow::parse(&text).runs {
            if let Some((line, command, count)) = first_offending(&step) {
                let extra = if count > 1 {
                    format!(" (and {} more non-make command line(s))", count - 1)
                } else {
                    String::new()
                };
                out.push(Finding {
                    check: ID,
                    severity: Severity::Error,
                    path: path.clone(),
                    line: Some(line),
                    message: format!("run step does not only call make targets{extra}"),
                    evidence: Some(clip(&command)),
                    hint: "move the commands into a Makefile target and make the step `run: make <target>`".into(),
                });
            }
        }
    }
    out
}

/// The first offending command line of a step, and how many lines offend.
fn first_offending(step: &RunStep) -> Option<(usize, String, usize)> {
    let mut first = None;
    let mut count = 0;
    for (number, line) in shell::logical_lines(&step.body) {
        let line = shell::strip_comment(&line).trim().to_string();
        if line.is_empty() {
            continue;
        }
        let ok = !line.contains("<<")
            && shell::commands(&line)
                .iter()
                .all(|(sep, cmd)| allowed(*sep, cmd));
        if !ok {
            count += 1;
            if first.is_none() {
                first = Some((number, line));
            }
        }
    }
    first.map(|(n, l)| (n, l, count))
}

fn allowed(sep: Sep, command: &str) -> bool {
    if shell::has_command_substitution(command) {
        return false;
    }
    let words = shell::command_words(command);
    match words.first().map(String::as_str) {
        Some("make" | "gmake" | "cd" | "set" | "echo" | "printf") => true,
        Some("tee") => sep == Sep::Pipe,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::checks::testing::ctx;

    fn findings(wf: &str) -> Vec<Finding> {
        run(&ctx(&[(".github/workflows/ci.yml", wf)]))
    }

    const CLEAN: &str = "\
jobs:
  a:
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
      - run: make lint
      - run: |
          set -euo pipefail
          # a comment
          echo \"building ${{ matrix.target }}\"
          cd web && make build TARGET=${{ matrix.target }} 2>&1 | tee -a \"$GITHUB_STEP_SUMMARY\"
          FOO=1 make test > test.log
";

    #[test]
    fn make_and_glue_pass() {
        assert_eq!(findings(CLEAN), vec![]);
    }

    #[test]
    fn inline_tool_is_reported_at_its_line() {
        let wf = CLEAN.replace("FOO=1 make test > test.log", "cargo test --locked");
        let f = findings(&wf);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].line, Some(11));
        assert_eq!(f[0].evidence.as_deref(), Some("cargo test --locked"));
        assert_eq!(f[0].severity, Severity::Error);
    }

    #[test]
    fn tool_hidden_behind_glue_is_still_caught() {
        for script in [
            "make a && cargo build",
            "echo $(cargo --version)",
            "make x VERSION=`git describe`",
            "make a | sh",
            "tee out.txt",
            "if [ -n \"$X\" ]; then make a; fi",
            "VERSION=${GITHUB_REF_NAME#v}",
        ] {
            let wf = format!("jobs:\n  a:\n    steps:\n      - run: {script}\n");
            assert_eq!(findings(&wf).len(), 1, "should flag: {script}");
        }
    }

    #[test]
    fn heredoc_steps_are_flagged() {
        let wf = "jobs:\n  a:\n    steps:\n      - run: |\n          nix develop --command bash -eu <<'SHELL'\n          make test\n          SHELL\n";
        let f = findings(wf);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].line, Some(5));
    }

    #[test]
    fn one_finding_per_step_counts_the_rest() {
        let wf = "jobs:\n  a:\n    steps:\n      - run: |\n          cargo fmt --check\n          cargo clippy\n      - run: npm ci\n";
        let f = findings(wf);
        assert_eq!(f.len(), 2);
        assert!(f[0].message.contains("1 more"), "{}", f[0].message);
        assert_eq!(f[1].line, Some(7));
    }

    #[test]
    fn non_workflow_yaml_is_not_read() {
        // A tool in a file outside .github/workflows is out of scope here.
        let c = ctx(&[(".github/dependabot.yml", "run: cargo test\n")]);
        assert!(skip(&c).is_some());
    }
}
