//! The per-repo `.fleetlint.toml`: visibility, the expected Rust toolchain,
//! disabled checks and allowlisted findings. Every disable and allow entry
//! carries a required reason, which the report repeats next to what it hid.

use serde::Deserialize;

use super::{CHECKS, Visibility};
use crate::error::ClihatchError;

/// The config file name, at the repository root.
pub const CONFIG_FILE: &str = ".fleetlint.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    visibility: Option<String>,
    rust_toolchain: Option<String>,
    #[serde(default)]
    disable: Vec<RawDisable>,
    #[serde(default)]
    allow: Vec<RawAllow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDisable {
    check: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAllow {
    check: String,
    path: String,
    #[serde(rename = "match")]
    matches: Option<String>,
    reason: Option<String>,
}

/// A check turned off for this repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disable {
    pub check: String,
    pub reason: String,
}

/// Findings of `check` in files matching `path` (a glob: `*` within a path
/// segment, `**` across segments), optionally only those whose evidence
/// contains `matches`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allow {
    pub check: String,
    pub path: String,
    pub matches: Option<String>,
    pub reason: String,
}

impl Allow {
    /// A short description for reports.
    pub fn describe(&self) -> String {
        match &self.matches {
            Some(m) => format!("{} {} match {:?}", self.check, self.path, m),
            None => format!("{} {}", self.check, self.path),
        }
    }
}

/// The parsed, validated config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub visibility: Option<Visibility>,
    pub rust_toolchain: Option<String>,
    pub disable: Vec<Disable>,
    pub allow: Vec<Allow>,
}

fn invalid(message: String) -> ClihatchError {
    ClihatchError::Config { message }
}

fn known_check(id: &str, what: &str) -> Result<(), ClihatchError> {
    if CHECKS.iter().any(|c| c.id == id) {
        Ok(())
    } else {
        let ids: Vec<&str> = CHECKS.iter().map(|c| c.id).collect();
        Err(invalid(format!(
            "{CONFIG_FILE}: {what} names unknown check {id:?} (known: {})",
            ids.join(", ")
        )))
    }
}

fn required_reason(reason: Option<String>, what: &str) -> Result<String, ClihatchError> {
    match reason.map(|r| r.trim().to_string()) {
        Some(r) if !r.is_empty() => Ok(r),
        _ => Err(invalid(format!(
            "{CONFIG_FILE}: {what} needs a non-empty `reason`"
        ))),
    }
}

/// Parse and validate the config text.
pub fn parse(text: &str) -> Result<Config, ClihatchError> {
    let raw: RawConfig =
        toml::from_str(text).map_err(|e| invalid(format!("{CONFIG_FILE}: {}", e.message())))?;
    let visibility = match raw.visibility.as_deref() {
        None => None,
        Some("public") => Some(Visibility::Public),
        Some("private") => Some(Visibility::Private),
        Some(other) => {
            return Err(invalid(format!(
                "{CONFIG_FILE}: visibility must be \"public\" or \"private\", not {other:?}"
            )));
        }
    };
    let mut disable = Vec::new();
    for entry in raw.disable {
        let what = format!("[[disable]] check {:?}", entry.check);
        known_check(&entry.check, &what)?;
        let reason = required_reason(entry.reason, &what)?;
        disable.push(Disable {
            check: entry.check,
            reason,
        });
    }
    let mut allow = Vec::new();
    for entry in raw.allow {
        let what = format!("[[allow]] {} {:?}", entry.check, entry.path);
        known_check(&entry.check, &what)?;
        if entry.path.trim().is_empty() {
            return Err(invalid(format!("{CONFIG_FILE}: {what} needs a `path`")));
        }
        if entry.matches.as_deref().is_some_and(|m| m.is_empty()) {
            return Err(invalid(format!(
                "{CONFIG_FILE}: {what} has an empty `match`; omit it to allow the whole path"
            )));
        }
        let reason = required_reason(entry.reason, &what)?;
        allow.push(Allow {
            check: entry.check,
            path: entry.path,
            matches: entry.matches,
            reason,
        });
    }
    Ok(Config {
        visibility,
        rust_toolchain: raw.rust_toolchain,
        disable,
        allow,
    })
}

/// Glob match on `/`-separated paths: `*` and `?` stay within a segment,
/// a `**` segment matches any number of segments.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat: Vec<&str> = pattern.split('/').collect();
    let segs: Vec<&str> = path.split('/').collect();
    match_segments(&pat, &segs)
}

fn match_segments(pat: &[&str], segs: &[&str]) -> bool {
    match pat.split_first() {
        None => segs.is_empty(),
        Some((&"**", rest)) => (0..=segs.len()).any(|i| match_segments(rest, &segs[i..])),
        Some((p, rest)) => match segs.split_first() {
            Some((s, srest)) => {
                match_segment(p.as_bytes(), s.as_bytes()) && match_segments(rest, srest)
            }
            None => false,
        },
    }
}

fn match_segment(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| match_segment(rest, &s[i..])),
        Some((b'?', rest)) => !s.is_empty() && match_segment(rest, &s[1..]),
        Some((c, rest)) => s.first() == Some(c) && match_segment(rest, &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_full_config() {
        let cfg = parse(
            r#"
visibility = "public"
rust_toolchain = "1.100.1"

[[disable]]
check = "repo-docs"
reason = "docs live elsewhere"

[[allow]]
check = "private-ips"
path = "crates/net/src/*.rs"
match = "10.123.45.67"
reason = "resolver tests need a private upstream"
"#,
        )
        .unwrap();
        assert_eq!(cfg.visibility, Some(Visibility::Public));
        assert_eq!(cfg.rust_toolchain.as_deref(), Some("1.100.1"));
        assert_eq!(cfg.disable[0].check, "repo-docs");
        assert_eq!(cfg.allow[0].matches.as_deref(), Some("10.123.45.67"));
    }

    #[test]
    fn reason_is_required_for_disable_and_allow() {
        let err = parse("[[disable]]\ncheck = \"repo-docs\"\n").unwrap_err();
        assert_eq!(err.kind(), "config");
        assert!(err.to_string().contains("reason"), "{err}");
        let err = parse("[[allow]]\ncheck = \"private-ips\"\npath = \"a\"\nreason = \"  \"\n")
            .unwrap_err();
        assert!(err.to_string().contains("reason"), "{err}");
    }

    #[test]
    fn unknown_check_ids_and_keys_are_rejected() {
        let err = parse("[[disable]]\ncheck = \"nope\"\nreason = \"x\"\n").unwrap_err();
        assert!(err.to_string().contains("unknown check"), "{err}");
        let err = parse("visiblity = \"public\"\n").unwrap_err();
        assert_eq!(err.kind(), "config");
        let err = parse("visibility = \"internal\"\n").unwrap_err();
        assert!(err.to_string().contains("visibility"), "{err}");
    }

    #[test]
    fn globs_match_within_and_across_segments() {
        assert!(glob_match("src/*.rs", "src/main.rs"));
        assert!(!glob_match("src/*.rs", "src/net/main.rs"));
        assert!(glob_match("crates/**/tests/*.rs", "crates/a/b/tests/x.rs"));
        assert!(glob_match("**/fixtures/**", "tests/fixtures/a/b.txt"));
        assert!(glob_match("README.md", "README.md"));
        assert!(!glob_match("README.md", "docs/README.md"));
    }
}
