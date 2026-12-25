//! `private-ips`: a public repo carries no private-network addresses.
//!
//! Scans every tracked text file for dotted quads in 10.0.0.0/8,
//! 172.16.0.0/12, 192.168.0.0/16 and 100.64.0.0/10 (CGNAT, used by
//! Tailscale). A quad that is part of a longer dotted run (`1.10.0.0.1`), or
//! glued to letters (`v10.0.0.1`), is a version string and is ignored. The
//! boundary addresses of each block (`10.0.0.0`, `172.31.255.255`, ...) are
//! how range tables spell the blocks and are not flagged. Anything else that
//! must stay (a test that needs a private upstream) goes in an `[[allow]]`
//! entry with its reason.

use crate::audit::config::CONFIG_FILE;
use crate::audit::{Ctx, Finding, Severity, Visibility};

pub const ID: &str = "private-ips";

pub fn skip(ctx: &Ctx) -> Option<String> {
    (ctx.visibility == Visibility::Private)
        .then(|| "private repo: real addresses are allowed".to_string())
}

/// The private-range dotted quads in `line`.
pub fn find(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            i += 1;
        }
        let mut end = i;
        // A sentence-ending dot is not part of the address.
        while end > start && bytes[end - 1] == b'.' {
            end -= 1;
        }
        let before = start.checked_sub(1).map(|j| bytes[j]);
        let after = bytes.get(end).copied();
        let glued = |b: Option<u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
        // `end < i` means the run continued with dots only (trailing).
        if glued(before) || before == Some(b'.') || (end == i && glued(after)) {
            continue;
        }
        let run = &line[start..end];
        if let Some(octets) = quad(run)
            && is_private(octets)
            && !is_block_boundary(octets)
        {
            out.push(run.to_string());
        }
    }
    out
}

fn quad(text: &str) -> Option<[u8; 4]> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (o, p) in octets.iter_mut().zip(&parts) {
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        *o = p.parse().ok()?;
    }
    Some(octets)
}

fn is_private([a, b, _, _]: [u8; 4]) -> bool {
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
}

fn is_block_boundary(o: [u8; 4]) -> bool {
    matches!(
        o,
        [10, 0, 0, 0]
            | [10, 255, 255, 255]
            | [172, 16, 0, 0]
            | [172, 31, 255, 255]
            | [192, 168, 0, 0]
            | [192, 168, 255, 255]
            | [100, 64, 0, 0]
            | [100, 127, 255, 255]
    )
}

pub fn run(ctx: &Ctx) -> Vec<Finding> {
    let mut out = Vec::new();
    for path in ctx.repo.files() {
        if path == CONFIG_FILE {
            continue;
        }
        let Some(text) = ctx.repo.text(path) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            for address in find(line) {
                out.push(Finding {
                    check: ID,
                    severity: Severity::Error,
                    path: path.clone(),
                    line: Some(i + 1),
                    message: format!("private-network address {address} in a public repo"),
                    evidence: Some(address),
                    hint: format!(
                        "use a documentation address (192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24), or add an [[allow]] entry with a reason to {CONFIG_FILE}"
                    ),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::checks::testing::{ctx, private_ctx};

    #[test]
    fn finds_each_private_block() {
        for (line, want) in [
            ("url = \"https://192.168.250.25:8006\"", "192.168.250.25"),
            ("ipcam discover --subnet 10.123.20.0/24", "10.123.20.0"),
            ("dns 172.20.0.1, done.", "172.20.0.1"),
            ("for host in [\"kiosk\", \"100.88.77.66\"]", "100.88.77.66"),
            ("host 10.0.0.5.", "10.0.0.5"),
        ] {
            assert_eq!(find(line), vec![want.to_string()], "{line}");
        }
    }

    #[test]
    fn ignores_public_versions_and_range_boundaries() {
        for line in [
            "8.8.8.8 and 192.0.2.10 and 203.0.113.5",
            "172.15.0.1 and 172.32.0.1 and 100.63.0.1 and 100.128.0.1",
            "splunk 1.10.6.1.1 build",
            "version v10.0.0.1",
            "10.0.0.1a",
            "PRIVATE = [\"10.0.0.0/8\", \"172.16.0.0/12\", \"192.168.0.0/16\", \"100.64.0.0/10\"]",
            "rust 1.100.1 and 10.2.3",
            "256.1.1.1 and 10.1.1.1000",
        ] {
            assert_eq!(find(line), Vec::<String>::new(), "{line}");
        }
    }

    #[test]
    fn reports_every_tracked_file_with_line_and_skips_private_repos() {
        let files = [
            ("src/main.rs", "fn main() {}\nlet x = \"10.123.45.67\";\n"),
            ("README.md", "see http://192.168.250.180:5050\n"),
            (CONFIG_FILE, "match = \"10.123.45.67\"\n"),
        ];
        let f = run(&ctx(&files));
        let at: Vec<_> = f.iter().map(|f| (f.path.as_str(), f.line)).collect();
        assert_eq!(at, vec![("README.md", Some(1)), ("src/main.rs", Some(2))]);
        assert!(skip(&private_ctx(&files)).is_some());
        assert!(skip(&ctx(&files)).is_none());
    }
}
