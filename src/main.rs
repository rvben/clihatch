//! clihatch CLI: scaffold a clispec-compliant Rust CLI.
//!
//! Follows The CLI Spec (clispec.dev): text on a TTY, JSON when piped,
//! structured error envelopes on the last line of stderr, a `schema`
//! subcommand. `new` and `secrets` are the `mutating: true` commands.

// A reader may stop early. Route stdout through the fallible writer.
#![deny(clippy::print_stdout)]

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::{Command as PCommand, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::error::ErrorKind as ClapErrorKind;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clihatch::audit::{AuditOptions, Visibility};
use clihatch::{
    ClihatchError, OutputFormat, RealSecretOps, Request, Sources, bootstrap,
    pypi_token_from_pypirc, render, render_audit, render_secrets, render_verify, run, schema,
};
use serde_json::json;

#[derive(Parser)]
#[command(
    name = "clihatch",
    version,
    about = "Scaffold a clispec-compliant, agent-facing Rust CLI in seconds.",
    long_about = "Scaffold a complete, clispec-compliant Rust CLI: source skeleton, schema + \
                  conformance test, and the GitHub-hosted dual-publish release pipeline.\n\n\
                  Run `clihatch schema` for the machine-readable contract (clispec.dev).",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Output format; auto = text on a TTY, JSON when piped.
    #[arg(long, short = 'o', value_enum, default_value = "auto", global = true)]
    output: CliOutput,
}

#[derive(Subcommand)]
enum Command {
    /// Scaffold a new clispec-compliant Rust CLI into ./<name>.
    New {
        /// Crate/binary name ([a-z][a-z0-9_-]*).
        name: String,
        /// One-line package description.
        #[arg(long)]
        description: Option<String>,
        /// GitHub owner for repo URLs.
        #[arg(long, default_value = "rvben")]
        owner: String,
        /// Cargo/LICENSE author (default: from git config).
        #[arg(long)]
        author: Option<String>,
        /// Directory to create the crate inside.
        #[arg(long, default_value = ".")]
        into: PathBuf,
        /// Skip git init + initial commit.
        #[arg(long)]
        no_git: bool,
        /// Also create the GitHub repo (owner/name) and push the initial commit.
        #[arg(long)]
        github: bool,
        /// Omit the PyPI/maturin pipeline; publish to crates.io + Homebrew only.
        #[arg(long)]
        no_pypi: bool,
    },
    /// Validate a crate name and report whether its destination is available.
    Check {
        /// Crate/binary name to validate.
        name: String,
        /// Parent directory that would receive the crate.
        #[arg(long, default_value = ".")]
        into: PathBuf,
    },
    /// Bootstrap a repo's release secrets (Homebrew deploy key and PyPI token).
    Secrets {
        /// Target repo as owner/name, or a bare name (combined with --owner).
        repo: String,
        /// GitHub owner, used when repo is a bare name.
        #[arg(long, default_value = "rvben")]
        owner: String,
        /// Homebrew tap repo to register the deploy key on (default: <owner>/homebrew-tap).
        #[arg(long)]
        tap: Option<String>,
        /// Read the PyPI token from stdin instead of $PYPI_API_TOKEN.
        #[arg(long)]
        pypi_token_stdin: bool,
        /// Report what would be set without executing anything.
        #[arg(long)]
        dry_run: bool,
        /// Read-only: report which release secrets are already set on the repo.
        #[arg(long, conflicts_with_all = ["dry_run", "pypi_token_stdin"])]
        verify: bool,
    },
    /// Audit a repository against the fleet standards (the fleetlint checks).
    Audit {
        /// Root of the git repository to audit.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Treat the repo as public (overrides .fleetlint.toml).
        #[arg(long, conflicts_with = "private")]
        public: bool,
        /// Treat the repo as private (overrides .fleetlint.toml).
        #[arg(long)]
        private: bool,
        /// Ask GitHub (`gh repo view`) for the visibility when neither a flag nor the config sets it.
        #[arg(long, conflicts_with_all = ["public", "private"])]
        detect_visibility: bool,
        /// Expected rust-toolchain.toml channel, e.g. 1.100.1 (overrides the config).
        #[arg(long, value_name = "CHANNEL")]
        rust_toolchain: Option<String>,
        /// Run only this check; repeat for several.
        #[arg(long = "check", value_name = "ID")]
        checks: Vec<String>,
    },
    /// Print the machine-readable contract (clispec.dev) as JSON.
    Schema,
    /// Generate a shell completion script.
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CliOutput {
    Auto,
    Json,
    Text,
}

impl CliOutput {
    fn resolve(self) -> OutputFormat {
        match self {
            CliOutput::Json => OutputFormat::Json,
            CliOutput::Text => OutputFormat::Text,
            CliOutput::Auto => {
                if std::io::stdout().is_terminal() {
                    OutputFormat::Text
                } else {
                    OutputFormat::Json
                }
            }
        }
    }
}

fn write_stdout(bytes: &[u8]) -> ExitCode {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(err) if err.kind() != std::io::ErrorKind::BrokenPipe => fail(&ClihatchError::Io {
            message: format!("could not write output: {err}"),
        }),
        _ => ExitCode::SUCCESS,
    }
}

fn write_line(mut line: String) -> ExitCode {
    line.push('\n');
    write_stdout(line.as_bytes())
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => return handle_clap_error(e),
    };
    let format = cli.output.resolve();

    match cli.command {
        Some(Command::Schema) => write_line(schema::contract_json()),
        Some(Command::Audit {
            path,
            public,
            private,
            detect_visibility,
            rust_toolchain,
            checks,
        }) => {
            let opts = AuditOptions {
                path,
                visibility: if public {
                    Some(Visibility::Public)
                } else if private {
                    Some(Visibility::Private)
                } else {
                    None
                },
                detect_visibility,
                rust_toolchain,
                only: checks,
            };
            match clihatch::audit::audit(&opts) {
                Ok(report) => {
                    let status = write_line(render_audit(&report, format));
                    if status != ExitCode::SUCCESS || report.passed {
                        status
                    } else {
                        // The `findings` outcome: the report is on stdout.
                        ExitCode::from(1)
                    }
                }
                Err(err) => fail(&err),
            }
        }
        Some(Command::Completions { shell }) => {
            let mut cmd = Cli::command();
            let name = cmd.get_name().to_string();
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut cmd, name, &mut script);
            write_stdout(&script)
        }
        Some(Command::New {
            name,
            description,
            owner,
            author,
            into,
            no_git,
            github,
            no_pypi,
        }) => {
            let request = Request {
                description: description
                    .unwrap_or_else(|| format!("A clispec-compliant CLI ({name}).")),
                author: author.unwrap_or_else(default_author),
                year: current_year(),
                name,
                owner,
                into,
                git: !no_git,
                github,
                pypi: !no_pypi,
            };
            match run(&request) {
                Ok(outcome) => write_line(render(&outcome, format)),
                Err(err) => fail(&err),
            }
        }
        Some(Command::Check { name, into }) => {
            if let Err(err) = clihatch::validate_name(&name) {
                return fail(&err);
            }
            let destination = into.join(&name);
            let available = !destination.exists();
            let value = json!({
                "name": name,
                "destination": destination,
                "available": available
            });
            write_line(match format {
                OutputFormat::Json => value.to_string(),
                OutputFormat::Text => format!(
                    "{}: {}",
                    destination.display(),
                    if available {
                        "available"
                    } else {
                        "already exists"
                    }
                ),
            })
        }
        Some(Command::Secrets {
            repo,
            owner,
            tap,
            pypi_token_stdin,
            dry_run,
            verify,
        }) => {
            let full_repo = if repo.contains('/') {
                repo.clone()
            } else {
                format!("{owner}/{repo}")
            };
            if verify {
                return match clihatch::verify(&RealSecretOps::new(), &full_repo) {
                    Ok(report) => write_line(render_verify(&report, format)),
                    Err(err) => fail(&err),
                };
            }
            let crate_name = full_repo
                .rsplit('/')
                .next()
                .unwrap_or(&full_repo)
                .to_string();
            // Default the tap to the repo owner's tap, matching what the
            // generated release workflow clones (`<owner>/homebrew-tap`).
            let tap = tap.unwrap_or_else(|| clihatch::default_tap(&full_repo));
            let pypi_token = match read_pypi_token(pypi_token_stdin) {
                Ok(token) => token,
                Err(err) => return fail(&err),
            };
            let sources = Sources {
                crate_name,
                tap,
                pypi_token,
            };
            match bootstrap(&RealSecretOps::new(), &full_repo, &sources, dry_run) {
                Ok(report) => write_line(render_secrets(&report, format)),
                Err(err) => fail(&err),
            }
        }
        None => {
            let err = ClihatchError::Usage {
                message: "no command given (try `clihatch new <name>`)".into(),
            };
            fail(&err)
        }
    }
}

/// Resolve the PyPI token: stdin when requested, else `$PYPI_API_TOKEN` /
/// `$UV_PUBLISH_TOKEN`. Absent is fine - the secret is skipped, not invented.
fn read_pypi_token(from_stdin: bool) -> Result<Option<String>, ClihatchError> {
    if from_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| ClihatchError::Io {
                message: e.to_string(),
            })?;
        let buf = buf.trim().to_string();
        return Ok((!buf.is_empty()).then_some(buf));
    }
    for key in ["PYPI_API_TOKEN", "UV_PUBLISH_TOKEN"] {
        if let Ok(token) = std::env::var(key) {
            let token = token.trim();
            if !token.is_empty() {
                return Ok(Some(token.to_string()));
            }
        }
    }
    // Fall back to the standard PyPI credentials file, ~/.pypirc.
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".pypirc");
        if let Ok(contents) = std::fs::read_to_string(path)
            && let Some(token) = pypi_token_from_pypirc(&contents)
        {
            return Ok(Some(token));
        }
    }
    Ok(None)
}

/// Author string from `git config`, falling back to a placeholder.
fn default_author() -> String {
    let get = |key: &str| {
        PCommand::new("git")
            .args(["config", key])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    match (get("user.name"), get("user.email")) {
        (Some(name), Some(email)) => format!("{name} <{email}>"),
        (Some(name), None) => name,
        _ => "Your Name <you@example.com>".to_string(),
    }
}

/// Current year (UTC, good enough for a copyright line) without a date crate.
fn current_year() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Average Gregorian year length accounts for leap years.
    (1970 + secs / 31_556_952).to_string()
}

fn fail(err: &ClihatchError) -> ExitCode {
    emit_error(err);
    ExitCode::from(err.exit_code() as u8)
}

/// Help and version print normally and exit 0; every other clap failure becomes
/// a structured `usage` error envelope.
fn handle_clap_error(e: clap::Error) -> ExitCode {
    match e.kind() {
        ClapErrorKind::DisplayHelp
        | ClapErrorKind::DisplayVersion
        | ClapErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            let _ = e.print();
            ExitCode::SUCCESS
        }
        _ => fail(&ClihatchError::Usage {
            message: e.to_string().trim().to_string(),
        }),
    }
}

#[derive(serde::Serialize)]
struct ErrorEnvelope {
    error: ErrorDetail,
}

#[derive(serde::Serialize)]
struct ErrorDetail {
    exit_code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'static str>,
    kind: &'static str,
    message: String,
}

/// Write the clispec error envelope as the last line of stderr.
fn emit_error(err: &ClihatchError) {
    let envelope = ErrorEnvelope {
        error: ErrorDetail {
            exit_code: err.exit_code(),
            hint: err.hint(),
            kind: err.kind(),
            message: err.to_string(),
        },
    };
    let json = serde_json::to_string(&envelope).expect("error fields are strings and an integer");
    eprintln!("{json}");
}
