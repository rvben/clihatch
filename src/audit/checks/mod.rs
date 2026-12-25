//! The individual checks. Each exposes `run(&Ctx) -> Vec<Finding>` and, when
//! it only applies to some repositories, `skip(&Ctx) -> Option<reason>`.

pub mod ci_make_only;
pub mod private_ips;
pub mod public_agent_files;
pub mod release_pins;
pub mod release_via_vership;
pub mod repo_docs;
pub mod rust_consistency;

use super::Ctx;

/// For checks that apply to every repository.
pub fn never_skip(_: &Ctx) -> Option<String> {
    None
}

/// Shorten long evidence so one finding stays one readable line.
pub fn clip(text: &str) -> String {
    const MAX: usize = 160;
    let text = text.trim();
    if text.chars().count() <= MAX {
        text.to_string()
    } else {
        let cut: String = text.chars().take(MAX).collect();
        format!("{cut}...")
    }
}

#[cfg(test)]
pub mod testing {
    use crate::audit::{Ctx, Repo, Visibility};

    pub fn ctx(files: &[(&str, &str)]) -> Ctx {
        Ctx {
            repo: Repo::from_files(files),
            visibility: Visibility::Public,
            rust_toolchain: None,
        }
    }

    pub fn private_ctx(files: &[(&str, &str)]) -> Ctx {
        Ctx {
            visibility: Visibility::Private,
            ..ctx(files)
        }
    }
}
