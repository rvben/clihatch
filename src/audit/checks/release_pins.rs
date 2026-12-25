//! `release-pins`: nothing a pipeline runs floats.
//!
//! - Every `uses:` in a workflow or composite action is pinned to a 40-hex
//!   commit SHA (`docker://` images to a `@sha256:` digest). Local `./` actions
//!   are exempt.
//! - Every tool installed or fetched by a command carries an exact version,
//!   wherever the command lives: workflow `run:` steps, Makefile recipes
//!   (moving an install into a make target does not hide it) and tracked shell
//!   scripts. Covered installers: `uvx`, `uv tool install/run`, `pipx
//!   install/run`, `pip`/`uv pip install`, `cargo install`/`binstall`, global
//!   `npm`/`pnpm`/`yarn`/`bun` installs, `npx`/`pnpm dlx`/`yarn dlx`/`bunx`,
//!   `go install/run pkg@version`, and `taiki-e/install-action` `tool:` lists.
//! - A version given by a variable (`$(MATURIN_VERSION)`, `${{ env.V }}`)
//!   counts as pinned: the pin lives where the variable is set.
//! - `npx` of a package that a tracked package.json declares (or with
//!   `--no-install`) runs the lockfile's version, so it counts as pinned.

use crate::audit::makefile;
use crate::audit::shell;
use crate::audit::workflow;
use crate::audit::{Ctx, Finding, Severity};

use super::clip;

pub const ID: &str = "release-pins";

/// Package names declared by any tracked package.json.
fn local_npm_packages(ctx: &Ctx) -> Vec<String> {
    let mut out = Vec::new();
    for path in ctx
        .repo
        .files()
        .iter()
        .filter(|f| f.rsplit('/').next() == Some("package.json"))
    {
        let Some(json) = ctx
            .repo
            .text(path)
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        for key in [
            "dependencies",
            "devDependencies",
            "optionalDependencies",
            "peerDependencies",
        ] {
            if let Some(deps) = json.get(key).and_then(|d| d.as_object()) {
                out.extend(deps.keys().cloned());
            }
        }
    }
    out
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    let local = local_npm_packages(ctx);
    let mut yaml: Vec<&String> = ctx.repo.workflows();
    yaml.extend(ctx.repo.actions());
    for path in yaml {
        let Some(text) = ctx.repo.text(path) else {
            continue;
        };
        let wf = workflow::parse(&text);
        for uses in &wf.uses {
            if let Some(problem) = uses_problem(&uses.value) {
                out.push(Finding {
                    check: ID,
                    severity: Severity::Error,
                    path: path.clone(),
                    line: Some(uses.line),
                    message: problem,
                    evidence: Some(uses.value.clone()),
                    hint: "pin to the full 40-character commit SHA with the version as a comment: `uses: owner/repo@<sha> # vX.Y.Z`".into(),
                });
            }
        }
        for tool in &wf.install_action_tools {
            let pinned = tool
                .tool
                .split_once('@')
                .is_some_and(|(_, v)| exact_version(v));
            if !pinned {
                out.push(Finding {
                    check: ID,
                    severity: Severity::Error,
                    path: path.clone(),
                    line: Some(tool.line),
                    message: format!(
                        "taiki-e/install-action installs `{}` without an exact version",
                        tool.tool
                    ),
                    evidence: Some(tool.tool.clone()),
                    hint: "write `tool: name@X.Y.Z`".into(),
                });
            }
        }
        for step in &wf.runs {
            scan_lines(path, &step.body, &local, &mut out);
        }
    }
    for path in ctx.repo.makefiles() {
        let Some(text) = ctx.repo.text(path) else {
            continue;
        };
        for rule in makefile::parse(&text) {
            scan_lines(path, &rule.commands, &local, &mut out);
        }
    }
    for path in ctx
        .repo
        .files()
        .iter()
        .filter(|f| f.ends_with(".sh") || f.ends_with(".bash"))
    {
        let Some(text) = ctx.repo.text(path) else {
            continue;
        };
        let lines: Vec<(usize, String)> = text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.to_string()))
            .collect();
        scan_lines(path, &lines, &local, &mut out);
    }
    out
}

fn scan_lines(path: &str, lines: &[(usize, String)], local: &[String], out: &mut Vec<Finding>) {
    for (number, line) in shell::logical_lines(lines) {
        let line = shell::strip_comment(&line).trim().to_string();
        if line.is_empty() {
            continue;
        }
        for (_, command) in shell::commands(&line) {
            let words = shell::command_words(&command);
            if let Some((problem, hint)) = installer_problem(&words, local) {
                out.push(Finding {
                    check: ID,
                    severity: Severity::Error,
                    path: path.to_string(),
                    line: Some(number),
                    message: problem,
                    evidence: Some(clip(&command)),
                    hint,
                });
            }
        }
    }
}

fn uses_problem(value: &str) -> Option<String> {
    if value.starts_with("./") || value.starts_with(".\\") || value.starts_with("${{") {
        return None;
    }
    if let Some(image) = value.strip_prefix("docker://") {
        return (!image.contains("@sha256:"))
            .then(|| format!("docker image `{image}` is not pinned to a digest"));
    }
    match value.rsplit_once('@') {
        Some((_, r)) if r.len() == 40 && r.chars().all(|c| c.is_ascii_hexdigit()) => None,
        Some((action, r)) => Some(format!(
            "`{action}` is pinned to `{r}`, not a 40-character commit SHA"
        )),
        None => Some(format!("`{value}` has no ref at all")),
    }
}

fn is_variable(v: &str) -> bool {
    v.starts_with('$')
}

/// An exact version: `1.2.3`, `v1.2.3`, `=1.2.3`, `1.2`, with an optional
/// pre-release or build suffix, or a variable reference.
pub fn exact_version(v: &str) -> bool {
    if is_variable(v) {
        return true;
    }
    let v = v.strip_prefix('=').unwrap_or(v);
    let v = v.strip_prefix('v').unwrap_or(v);
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A path, URL or archive rather than a package name.
fn is_local_or_url(spec: &str) -> bool {
    spec.starts_with('.')
        || spec.starts_with('/')
        || spec.starts_with('~')
        || spec.contains("://")
        || spec.starts_with("file:")
        || spec.starts_with("git+")
        || spec.ends_with(".whl")
        || spec.ends_with(".tar.gz")
        || spec.ends_with(".zip")
}

/// A Python requirement pinned with `==`/`===` (or uv's `name@1.2.3`).
fn python_spec_pinned(spec: &str, allow_at: bool) -> bool {
    if is_local_or_url(spec) || is_variable(spec) {
        return true;
    }
    let spec = spec.split(';').next().unwrap_or(spec).trim();
    if let Some((_, v)) = spec.split_once("===") {
        return exact_version(v.trim());
    }
    if let Some((_, v)) = spec.split_once("==") {
        return !v.contains(',') && !v.contains('*') && exact_version(v.trim());
    }
    if allow_at && let Some((_, v)) = spec.split_once('@') {
        return exact_version(v.trim());
    }
    false
}

/// `name@1.2.3` or `@scope/name@1.2.3`.
fn npm_spec_pinned(spec: &str) -> bool {
    if is_local_or_url(spec) || spec.starts_with("github:") || is_variable(spec) {
        return true;
    }
    match spec.rfind('@') {
        Some(i) if i > 0 => exact_version(&spec[i + 1..]),
        _ => false,
    }
}

/// Split `args` into positionals and the values of the named flags.
struct Args<'a> {
    positionals: Vec<&'a str>,
    flags: Vec<(&'a str, &'a str)>,
    switches: Vec<&'a str>,
}

fn split_args<'a>(args: &'a [String], valued: &[&str]) -> Args<'a> {
    let mut out = Args {
        positionals: Vec::new(),
        flags: Vec::new(),
        switches: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            out.positionals
                .extend(args[i + 1..].iter().map(String::as_str));
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            if let Some((name, value)) = a.split_once('=') {
                out.flags.push((name, value));
            } else if valued.contains(&a) {
                if let Some(v) = args.get(i + 1) {
                    out.flags.push((a, v.as_str()));
                    i += 1;
                }
            } else {
                out.switches.push(a);
            }
        } else {
            out.positionals.push(a);
        }
        i += 1;
    }
    out
}

impl Args<'_> {
    fn flag(&self, names: &[&str]) -> Vec<&str> {
        self.flags
            .iter()
            .filter(|(n, _)| names.contains(n))
            .map(|(_, v)| *v)
            .collect()
    }
    fn has(&self, names: &[&str]) -> bool {
        self.switches.iter().any(|s| names.contains(s)) || !self.flag(names).is_empty()
    }
}

const CARGO_VALUED: &[&str] = &[
    "--version",
    "--vers",
    "--root",
    "--target",
    "--features",
    "-F",
    "--profile",
    "--registry",
    "--index",
    "-j",
    "--jobs",
    "--target-dir",
    "--config",
    "-Z",
    "--bin",
    "--example",
    "--branch",
    "--tag",
    "--rev",
    "--git",
    "--path",
    "--color",
    "--install-path",
    "--strategies",
    "--disable-strategies",
    "--manifest-path",
    "--pkg-url",
    "--pkg-fmt",
    "--bin-dir",
    "--targets",
    "--github-token",
    "--rate-limit",
    "--log-level",
    "--min-tls-version",
    "--root-certificate",
];
const PIP_VALUED: &[&str] = &[
    "-r",
    "--requirement",
    "-c",
    "--constraint",
    "-e",
    "--editable",
    "-t",
    "--target",
    "--prefix",
    "--root",
    "-i",
    "--index-url",
    "--extra-index-url",
    "-f",
    "--find-links",
    "--python",
    "-p",
    "--platform",
    "--python-version",
    "--implementation",
    "--abi",
    "--only-binary",
    "--no-binary",
    "--trusted-host",
    "--cache-dir",
    "--src",
    "--upgrade-strategy",
    "--progress-bar",
    "--root-user-action",
    "--report",
    "--index",
];
const UV_TOOL_VALUED: &[&str] = &[
    "--from",
    "--with",
    "-w",
    "--with-requirements",
    "--with-editable",
    "--python",
    "-p",
    "--index",
    "--index-url",
    "--extra-index-url",
    "--default-index",
    "-f",
    "--find-links",
    "--cache-dir",
    "--directory",
    "--project",
    "--constraint",
    "-c",
    "--override",
    "--build-constraint",
    "--env-file",
    "--config-file",
    "--color",
    "--refresh-package",
    "--reinstall-package",
    "--upgrade-package",
    "--index-strategy",
    "--resolution",
    "--prerelease",
    "--exclude-newer",
    "--link-mode",
    "--python-platform",
    "--keyring-provider",
    "--config-setting",
    "-C",
];
const PIPX_VALUED: &[&str] = &[
    "--spec",
    "--python",
    "--pip-args",
    "--index-url",
    "--suffix",
    "--backend",
];
const NPX_VALUED: &[&str] = &[
    "--package",
    "-p",
    "--call",
    "-c",
    "--registry",
    "--cache",
    "--userconfig",
];

fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// What is wrong with an installer command, and how to fix it. `local` lists
/// the npm packages the repo's package.json files declare.
pub fn installer_problem(words: &[String], local: &[String]) -> Option<(String, String)> {
    let mut w: &[String] = words;
    while let Some(first) = w.first() {
        match first.as_str() {
            "sudo" | "exec" | "time" | "command" => w = &w[1..],
            "env" => {
                w = &w[1..];
                while w
                    .first()
                    .is_some_and(|x| shell::is_assignment(x) || x.starts_with('-'))
                {
                    w = &w[1..];
                }
            }
            _ => break,
        }
    }
    let first = basename(w.first()?);
    let s = |i: usize| w.get(i).map(String::as_str);
    let python = first.starts_with("python");

    match (first, s(1), s(2)) {
        ("cargo", Some("install" | "binstall"), _) => cargo_install(&w[2..], s(1).unwrap_or("")),
        ("cargo-binstall", _, _) => cargo_install(&w[1..], "binstall"),
        ("pip" | "pip3", Some("install"), _) => pip_install(&w[2..], "pip install"),
        (_, Some("-m"), Some("pip")) if python && s(3) == Some("install") => {
            pip_install(&w[4..], "pip install")
        }
        ("uv", Some("pip"), Some("install")) => pip_install(&w[3..], "uv pip install"),
        ("uv", Some("tool"), Some("install")) => uv_tool(&w[3..], "uv tool install"),
        ("uv", Some("tool"), Some("run")) => uv_tool(&w[3..], "uv tool run"),
        ("uvx", _, _) => uv_tool(&w[1..], "uvx"),
        ("pipx", Some(sub @ ("install" | "run")), _) => pipx(&w[2..], sub),
        ("npm", Some("install" | "i" | "add" | "isntall"), _)
        | ("pnpm", Some("add" | "install" | "i"), _)
        | ("bun", Some("add" | "install" | "i"), _) => npm_global(&w[2..], first),
        ("yarn", Some("global"), Some("add")) => npm_global_specs(&w[3..], "yarn global add"),
        ("npx" | "bunx" | "pnpx", _, _) => npx(&w[1..], first, local),
        ("pnpm" | "yarn", Some("dlx"), _) => npx(&w[2..], first, &[]),
        ("go", Some("install" | "run"), _) => go_install(&w[2..], s(1).unwrap_or("")),
        _ => None,
    }
}

fn cargo_install(args: &[String], sub: &str) -> Option<(String, String)> {
    let a = split_args(args, CARGO_VALUED);
    if a.has(&["--path"]) {
        return None;
    }
    if a.has(&["--git"]) {
        return (!a.has(&["--rev", "--tag"])).then(|| {
            (
                format!("cargo {sub} --git without --rev or --tag installs a moving branch"),
                "add `--rev <commit>` or `--tag <tag>`".to_string(),
            )
        });
    }
    let version = a.flag(&["--version", "--vers"]).into_iter().next();
    for krate in &a.positionals {
        let pinned = match krate.split_once('@') {
            Some((_, v)) => exact_version(v),
            None => version.is_some_and(exact_version),
        };
        if !pinned {
            let name = krate.split('@').next().unwrap_or(krate);
            return Some((
                format!("cargo {sub} installs `{name}` without an exact version"),
                format!("write `cargo {sub} --locked {name}@X.Y.Z`"),
            ));
        }
    }
    None
}

fn pip_install(args: &[String], label: &str) -> Option<(String, String)> {
    let a = split_args(args, PIP_VALUED);
    for spec in &a.positionals {
        if !python_spec_pinned(spec, false) {
            let name = spec
                .split(['=', '<', '>', '~', '!', '[', ';'])
                .next()
                .unwrap_or(spec);
            return Some((
                format!("{label} installs `{spec}` without an exact version"),
                format!("pin it: `{name}==X.Y.Z`"),
            ));
        }
    }
    None
}

fn uv_tool(args: &[String], label: &str) -> Option<(String, String)> {
    let a = split_args(args, UV_TOOL_VALUED);
    let mut specs: Vec<&str> = Vec::new();
    match a.flag(&["--from"]).into_iter().next() {
        Some(from) => specs.push(from),
        None => specs.extend(a.positionals.first().copied()),
    }
    specs.extend(a.flag(&["--with", "-w"]));
    for spec in specs {
        if !python_spec_pinned(spec, true) {
            let name = spec
                .split(['=', '<', '>', '~', '!', '[', '@', ';'])
                .next()
                .unwrap_or(spec);
            return Some((
                format!("{label} runs `{spec}` without an exact version"),
                format!("pin it: `{label} --from {name}==X.Y.Z {name}` (or `{name}@X.Y.Z`)"),
            ));
        }
    }
    None
}

fn pipx(args: &[String], sub: &str) -> Option<(String, String)> {
    let a = split_args(args, PIPX_VALUED);
    let specs: Vec<&str> = match a.flag(&["--spec"]).into_iter().next() {
        Some(spec) => vec![spec],
        None if sub == "run" => a.positionals.first().copied().into_iter().collect(),
        None => a.positionals.clone(),
    };
    for spec in specs {
        if !python_spec_pinned(spec, false) {
            let name = spec
                .split(['=', '<', '>', '~', '!', '[', ';'])
                .next()
                .unwrap_or(spec);
            return Some((
                format!("pipx {sub} uses `{spec}` without an exact version"),
                format!("pin it: `pipx {sub} --spec {name}==X.Y.Z {name}`"),
            ));
        }
    }
    None
}

fn npm_global(args: &[String], tool: &str) -> Option<(String, String)> {
    let global = args
        .iter()
        .any(|a| a == "-g" || a == "--global" || a == "--location=global");
    if !global {
        return None;
    }
    let specs: Vec<String> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .cloned()
        .collect();
    npm_global_specs(&specs, &format!("{tool} install -g"))
}

fn npm_global_specs(specs: &[String], label: &str) -> Option<(String, String)> {
    for spec in specs.iter().filter(|s| !s.starts_with('-')) {
        if !npm_spec_pinned(spec) {
            return Some((
                format!("{label} installs `{spec}` without an exact version"),
                format!("pin it: `{spec}@X.Y.Z`"),
            ));
        }
    }
    None
}

fn npx(args: &[String], tool: &str, local: &[String]) -> Option<(String, String)> {
    let a = split_args(args, NPX_VALUED);
    if a.has(&["--no-install", "--no"]) {
        return None;
    }
    let specs: Vec<&str> = {
        let p = a.flag(&["--package", "-p"]);
        if p.is_empty() {
            a.positionals.first().copied().into_iter().collect()
        } else {
            p
        }
    };
    for spec in specs {
        if !npm_spec_pinned(spec) && !local.iter().any(|l| l == spec) {
            return Some((
                format!("{tool} fetches `{spec}` without an exact version"),
                format!("pin it: `{tool} {spec}@X.Y.Z`"),
            ));
        }
    }
    None
}

fn go_install(args: &[String], sub: &str) -> Option<(String, String)> {
    for arg in args.iter().filter(|a| !a.starts_with('-')) {
        if let Some((pkg, v)) = arg.split_once('@') {
            let hash = v.len() == 40 && v.chars().all(|c| c.is_ascii_hexdigit());
            if !(hash || (v.starts_with('v') && exact_version(v)) || is_variable(v)) {
                return Some((
                    format!("go {sub} `{arg}` is not pinned to a version"),
                    format!("pin it: `go {sub} {pkg}@vX.Y.Z`"),
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::checks::testing::ctx;

    fn problem(cmd: &str) -> Option<String> {
        installer_problem(&shell::command_words(cmd), &[]).map(|(p, _)| p)
    }

    #[test]
    fn pinned_installers_pass() {
        for cmd in [
            "uvx --from maturin==1.14.1 maturin sdist --out dist",
            "uvx ruff@0.6.9 check",
            "uv tool run --from twine==6.2.0 twine check dist/*",
            "uv tool install vership==1.2.3",
            "pipx run --spec twine==6.2.0 twine upload",
            "pip install -r requirements.txt -e .",
            "python -m pip install pyte==0.8.2",
            "uv pip install maturin==1.14.1 ziglang==0.13.0",
            "cargo install --locked cargo-nextest@0.9.143",
            "cargo install cross --version 0.2.5 --locked",
            "cargo install --path .",
            "cargo install --git https://github.com/x/y --rev 0123abc",
            "cargo binstall -y cargo-about@0.6.4",
            "npm install -g @scope/tool@1.2.3",
            "npm install",
            "npx -y prettier@3.3.3 --check .",
            "npx --no-install playwright install chromium",
            "go install golang.org/x/tools/cmd/goimports@v0.24.0",
            "go install ./...",
            "uvx --from \"maturin==$(MATURIN_VERSION)\" maturin",
            "cargo build --release",
        ] {
            assert_eq!(problem(cmd), None, "should pass: {cmd}");
        }
    }

    #[test]
    fn floating_installers_are_flagged() {
        for cmd in [
            "uvx maturin sdist",
            "uvx --from 'maturin>=1.8,<2' maturin sdist",
            "uv tool run twine upload artifacts/*",
            "uvx --from twine==6.2.0 --with 'twine>=7' twine check",
            "pipx run twine upload",
            "pip install uv twine",
            "python3 -m pip install --upgrade pip",
            "uv pip install maturin ziglang",
            "cargo install cross --locked",
            "cargo install cargo-tarpaulin",
            "cargo install cargo-nextest --version ^0.9",
            "cargo install --git https://github.com/x/y",
            "sudo npm i -g vership",
            "npx prettier --check .",
            "go install golang.org/x/tools/cmd/goimports@latest",
        ] {
            assert!(problem(cmd).is_some(), "should flag: {cmd}");
        }
    }

    #[test]
    fn uses_must_be_sha_pinned() {
        assert_eq!(
            uses_problem("actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"),
            None
        );
        assert_eq!(uses_problem("./.github/actions/setup"), None);
        assert!(uses_problem("actions/checkout@v4").is_some());
        assert!(uses_problem("actions/checkout@3d3c42e").is_some());
        assert!(uses_problem("docker://alpine:3.20").is_some());
        assert_eq!(uses_problem("docker://alpine@sha256:abc"), None);
    }

    const WF: &str = "\
jobs:
  a:
    steps:
      - uses: actions/checkout@v4
      - uses: taiki-e/install-action@062d82859d20a0f57c83c675991076a8024f2d02 # v2
        with:
          tool: nextest
      - run: uvx maturin sdist
";

    #[test]
    fn workflow_findings_carry_lines() {
        let f = run(&ctx(&[(".github/workflows/release.yml", WF)]));
        let lines: Vec<_> = f.iter().map(|f| f.line.unwrap()).collect();
        assert_eq!(lines, vec![4, 7, 8], "{f:?}");
    }

    #[test]
    fn install_moved_into_makefile_or_script_is_still_caught() {
        let mk = "sdist:\n\tuvx maturin sdist --out dist\n";
        let f = run(&ctx(&[("Makefile", mk)]));
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].path.as_str(), f[0].line), ("Makefile", Some(2)));

        let sh = "#!/bin/sh\nset -eu\ncargo install cross --locked\n";
        let f = run(&ctx(&[("scripts/release.sh", sh)]));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].line, Some(3));

        // npx of a package the repo declares runs the locked version.
        let pkg = "{\"devDependencies\": {\"wrangler\": \"4.1.0\"}}";
        let wf = "jobs:\n  a:\n    steps:\n      - run: npx wrangler deploy\n";
        assert!(
            run(&ctx(&[
                ("package.json", pkg),
                (".github/workflows/d.yml", wf)
            ]))
            .is_empty()
        );
        assert_eq!(run(&ctx(&[(".github/workflows/d.yml", wf)])).len(), 1);

        // The same text in a file nothing executes is not an install.
        let f = run(&ctx(&[("docs/notes.md", "uvx maturin sdist\n")]));
        assert!(f.is_empty());
    }
}
