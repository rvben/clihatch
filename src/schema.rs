//! The clispec v0.3 contract emitted by `clihatch schema`.

use serde_json::{Value, json};

use crate::audit::CHECKS;

/// The version of The CLI Spec this document conforms to.
pub const CLISPEC_VERSION: &str = "0.3";

/// Build the clispec contract as a JSON value.
pub fn contract() -> Value {
    json!({
        "clispec": CLISPEC_VERSION,
        "name": "clihatch",
        "version": env!("CARGO_PKG_VERSION"),
        "description": env!("CARGO_PKG_DESCRIPTION"),
        "output": {"tty": "text", "piped": "json"},
        "global_args": [
            {
                "name": "--output",
                "type": "string",
                "enum": ["auto", "json", "text"],
                "default": "auto",
                "description": "Output format. auto = text on a TTY, JSON when piped."
            }
        ],
        "commands": [
            {
                "name": "new",
                "description": "Scaffold a new clispec-compliant Rust CLI into ./<name>. Refuses if the directory exists.",
                "effects": "non_idempotent",
                "mutating": true,
                "cardinality": "single",
                "stability": "stable",
                "args": [
                    {"name": "name", "type": "string", "required": true, "description": "Crate/binary name ([a-z][a-z0-9_-]*)."},
                    {"name": "--description", "type": "string", "required": false, "description": "One-line package description."},
                    {"name": "--owner", "type": "string", "required": false, "default": "rvben", "description": "GitHub owner for repo URLs."},
                    {"name": "--author", "type": "string", "required": false, "description": "Cargo/LICENSE author (default: git config)."},
                    {"name": "--into", "type": "path", "required": false, "default": ".", "description": "Directory to create the crate inside."},
                    {"name": "--no-git", "type": "boolean", "required": false, "default": false, "description": "Skip git init + initial commit."},
                    {"name": "--github", "type": "boolean", "required": false, "default": false, "description": "Also create the GitHub repo (owner/name) and push the initial commit. Requires git."},
                    {"name": "--no-pypi", "type": "boolean", "required": false, "default": false, "description": "Omit the PyPI/maturin pipeline; the crate publishes to crates.io + Homebrew only."}
                ],
                "output_fields": [
                    {"name": "created", "type": "string", "description": "Path of the new crate directory."},
                    {"name": "files", "type": "array", "items": {"type": "string"}, "description": "Files written, relative to the crate."},
                    {"name": "committed", "type": "boolean"},
                    {"name": "repo", "type": "string", "description": "The owner/name of the GitHub repo created with --github (null otherwise)."},
                    {"name": "next", "type": "array", "items": {"type": "string"}, "description": "Suggested next commands, through to a published release."}
                ]
            },
            {
                "name": "check",
                "description": "Validate a crate name and report whether its destination is available without writing anything.",
                "effects": "read_only",
                "mutating": false,
                "cardinality": "single",
                "args": [
                    {"name": "name", "type": "string", "required": true, "description": "Crate/binary name to validate."},
                    {"name": "--into", "type": "path", "required": false, "default": ".", "description": "Parent directory that would receive the crate."}
                ],
                "output_fields": [
                    {"name": "name", "type": "string"},
                    {"name": "destination", "type": "string"},
                    {"name": "available", "type": "boolean"}
                ],
                "example": {"args": ["check", "clispec-probe-do-not-create", "--into", "."]}
            },
            {
                "name": "secrets",
                "description": "Bootstrap a repo's remaining release secrets: generate + register the Homebrew tap deploy key (rotating any prior key with the same title), and set PYPI_API_TOKEN from local sources. crates.io uses OIDC Trusted Publishing. Preflights `gh` auth and repo access; missing token sources are skipped, not invented.",
                "effects": "non_idempotent",
                "mutating": true,
                "cardinality": "bounded",
                "stability": "stable",
                "args": [
                    {"name": "repo", "type": "string", "required": true, "description": "Target repo as owner/name, or a bare name (combined with --owner)."},
                    {"name": "--owner", "type": "string", "required": false, "default": "rvben", "description": "GitHub owner, used when repo is a bare name."},
                    {"name": "--tap", "type": "string", "required": false, "description": "Homebrew tap repo to register the deploy key on (default: <owner>/homebrew-tap, matching the generated release workflow)."},
                    {"name": "--pypi-token-stdin", "type": "boolean", "required": false, "default": false, "description": "Read the PyPI token from stdin (otherwise $PYPI_API_TOKEN/$UV_PUBLISH_TOKEN, then the [pypi] token in ~/.pypirc)."},
                    {"name": "--dry-run", "type": "boolean", "required": false, "default": false, "description": "Report what would be set without executing anything."},
                    {"name": "--verify", "type": "boolean", "required": false, "default": false, "description": "Read-only: report which release secrets are already set on the repo (no changes). Outputs present/missing instead of set/skipped."}
                ],
                "output_fields": [
                    {"name": "repo", "type": "string", "description": "Resolved owner/name the secrets target."},
                    {"name": "dry_run", "type": "boolean"},
                    {"name": "set", "type": "array", "items": {"type": "string"}, "description": "Secret names set (or, in a dry run, that would be set)."},
                    {"name": "skipped", "type": "array", "items": {"type": "object"}, "description": "Secrets not set, each with `secret` and `reason`."},
                    {"name": "notes", "type": "array", "items": {"type": "string"}, "description": "Side notes worth surfacing, e.g. a rotated deploy key."},
                    {"name": "present", "type": "array", "items": {"type": "string"}, "description": "With --verify: release secrets already set on the repo."},
                    {"name": "missing", "type": "array", "items": {"type": "string"}, "description": "With --verify: release secrets not yet set."}
                ]
            },
            {
                "name": "audit",
                "description": "Audit a git repository (any language, scaffolded by clihatch or not) against the fleet standards, the fleetlint checks, reading only tracked files. Exits 0 when no error-severity finding remains, 1 (the `findings` outcome) otherwise; warnings never fail. Per-repo config lives in .fleetlint.toml at the repo root: `visibility = \"public\"|\"private\"`, `rust_toolchain = \"1.100.1\"`, `[[disable]] check, reason` to turn a check off, `[[allow]] check, path (glob), match (optional substring of the evidence), reason` to accept specific findings. Every reason is required; allowed findings are still listed under `suppressed`, and an allow entry matching nothing is a warning. Visibility comes from --public/--private, then the config, then GitHub with --detect-visibility (one `gh repo view` call), else it is assumed public (visibility_source = default).",
                "effects": "read_only",
                "mutating": false,
                "cardinality": "single",
                "stability": "experimental",
                "outcomes": ["findings"],
                "args": [
                    {"name": "path", "type": "path", "required": false, "default": ".", "description": "Root of the git repository to audit (must be the work tree's top level)."},
                    {"name": "--public", "type": "boolean", "required": false, "default": false, "description": "Treat the repo as public (overrides the config)."},
                    {"name": "--private", "type": "boolean", "required": false, "default": false, "description": "Treat the repo as private: private-ips is skipped, agent files are allowed, LICENSE and SECURITY.md are not required."},
                    {"name": "--detect-visibility", "type": "boolean", "required": false, "default": false, "description": "When neither a flag nor the config sets visibility, ask GitHub via `gh repo view <origin> --json isPrivate` (network)."},
                    {"name": "--rust-toolchain", "type": "string", "required": false, "description": "Expected rust-toolchain.toml channel, e.g. 1.100.1 (overrides `rust_toolchain` in the config)."},
                    {"name": "--check", "type": "string[]", "required": false, "enum": check_ids(), "description": "Run only this check; repeat for several."}
                ],
                "output_fields": [
                    {"name": "path", "type": "string"},
                    {"name": "visibility", "type": "string", "enum": ["public", "private"]},
                    {"name": "visibility_source", "type": "string", "enum": ["flag", "config", "github", "default"], "description": "default means nothing said and public was assumed."},
                    {"name": "languages", "type": "array", "items": {"type": "string"}, "description": "Ecosystems detected from root manifests: rust, go, python, javascript, typescript."},
                    {"name": "config", "type": "string", "description": "The config file read (null when absent)."},
                    {"name": "checks", "type": "array", "items": {"type": "object"}, "description": "One entry per check: id, status (pass, fail, warn, skipped, disabled), errors, warnings, reason (for skipped or disabled)."},
                    {"name": "findings", "type": "array", "items": {"type": "object"}, "description": "check, severity (error, warning), path, line (null for a whole or missing file), message, evidence (null when none), hint."},
                    {"name": "suppressed", "type": "array", "items": {"type": "object"}, "description": "Findings hidden by an [[allow]] entry, with the same fields plus its reason."},
                    {"name": "errors", "type": "integer"},
                    {"name": "warnings", "type": "integer"},
                    {"name": "passed", "type": "boolean", "description": "True when errors is 0."}
                ],
                "example": {"args": ["audit", ".", "--check", "public-agent-files"]},
                "x-checks": checks()
            },
            {
                "name": "schema",
                "description": "Print this clispec contract as JSON.",
                "effects": "read_only",
                "mutating": false,
                "cardinality": "single",
                "stability": "stable",
                "stdout_schema": {"$ref": "https://clispec.dev/schema/v0.3.json"}
            },
            {
                "name": "completions",
                "description": "Generate a shell completion script.",
                "effects": "read_only",
                "mutating": false,
                "output_kind": "opaque",
                "media_type": "text/plain",
                "stability": "stable",
                "args": [
                    {"name": "shell", "type": "string", "required": true, "enum": ["bash", "zsh", "fish", "powershell", "elvish"], "description": "Target shell."}
                ]
            }
        ],
        "errors": [
            {"kind": "usage", "exit_code": 3, "retryable": false, "description": "Invalid command-line arguments or crate name."},
            {"kind": "exists", "exit_code": 3, "retryable": false, "description": "The target directory already exists."},
            {"kind": "io", "exit_code": 2, "retryable": false, "description": "A filesystem operation failed."},
            {"kind": "config", "exit_code": 3, "retryable": false, "description": "The audited repo's .fleetlint.toml is malformed, names an unknown check, or lacks a required reason."},
            {"kind": "git", "exit_code": 2, "retryable": false, "description": "A git operation failed (the files were still written)."},
            {"kind": "backend", "exit_code": 2, "retryable": false, "description": "An external tool (gh, ssh-keygen) failed; check `gh auth status`."}
        ],
        "outcomes": [
            {"code": 1, "name": "findings", "description": "audit found at least one error-severity violation; the report is on stdout."}
        ]
    })
}

fn check_ids() -> Vec<&'static str> {
    CHECKS.iter().map(|c| c.id).collect()
}

fn checks() -> Value {
    Value::Array(
        CHECKS
            .iter()
            .map(|c| json!({"id": c.id, "description": c.summary}))
            .collect(),
    )
}

/// The contract as a pretty-printed JSON string.
pub fn contract_json() -> String {
    serde_json::to_string_pretty(&contract()).expect("contract serializes")
}
