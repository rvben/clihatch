//! Reading rules and recipes out of a Makefile, keeping line numbers.

use super::shell;

/// One rule: its targets and recipe command lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Line of the `target: prerequisites` line.
    pub line: usize,
    pub targets: Vec<String>,
    /// Recipe commands as the shell sees them: continuations joined, the
    /// `@`/`-`/`+` prefixes removed and `$$` unescaped.
    pub commands: Vec<(usize, String)>,
}

/// Is this line a rule header (`a b: deps`), as opposed to an assignment?
fn rule_header(line: &str) -> Option<(Vec<String>, Option<&str>)> {
    if line.starts_with('\t') || line.trim_start().starts_with('#') {
        return None;
    }
    let colon = line.find(':')?;
    let head = &line[..colon];
    if head.contains('=') || head.trim().is_empty() {
        return None;
    }
    let rest = &line[colon + 1..];
    // `X := y`, `X ::= y` and `X :::= y` are assignments.
    if rest.starts_with('=') || rest.starts_with(":=") || rest.starts_with("::=") {
        return None;
    }
    let first = head.split_whitespace().next()?;
    if matches!(
        first,
        "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif" | "define" | "export"
    ) {
        return None;
    }
    let targets = head.split_whitespace().map(str::to_string).collect();
    let inline = rest.split_once(';').map(|(_, cmd)| cmd);
    Some((targets, inline))
}

fn clean_recipe(line: &str) -> String {
    line.trim_start()
        .trim_start_matches(['@', '-', '+'])
        .trim_start()
        .replace("$$", "$")
}

/// Parse every rule in a Makefile.
pub fn parse(text: &str) -> Vec<Rule> {
    let mut rules: Vec<Rule> = Vec::new();
    let mut raw: Vec<(usize, String)> = Vec::new();
    let mut in_define = false;
    let flush = |rules: &mut Vec<Rule>, raw: &mut Vec<(usize, String)>| {
        if let Some(rule) = rules.last_mut() {
            rule.commands.extend(
                shell::logical_lines(raw)
                    .into_iter()
                    .map(|(n, l)| (n, clean_recipe(&l)))
                    .filter(|(_, l)| !l.is_empty()),
            );
        }
        raw.clear();
    };
    for (idx, line) in text.lines().enumerate() {
        let number = idx + 1;
        let trimmed = line.trim_start();
        if in_define {
            if trimmed.starts_with("endef") {
                in_define = false;
            }
            continue;
        }
        if trimmed.starts_with("define ") {
            in_define = true;
            continue;
        }
        if line.starts_with('\t') {
            if !rules.is_empty() {
                raw.push((number, line.to_string()));
            }
            continue;
        }
        // A continuation of the previous recipe line.
        if raw.last().is_some_and(|(_, l)| l.ends_with('\\')) {
            raw.push((number, line.to_string()));
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        flush(&mut rules, &mut raw);
        if let Some((targets, inline)) = rule_header(line) {
            let mut rule = Rule {
                line: number,
                targets,
                commands: Vec::new(),
            };
            if let Some(cmd) = inline {
                let cmd = clean_recipe(cmd);
                if !cmd.is_empty() {
                    rule.commands.push((number, cmd));
                }
            }
            rules.push(rule);
        } else if !trimmed.starts_with("ifeq")
            && !trimmed.starts_with("ifneq")
            && !trimmed.starts_with("ifdef")
            && !trimmed.starts_with("ifndef")
            && !trimmed.starts_with("else")
            && !trimmed.starts_with("endif")
        {
            // An assignment or directive ends the current rule.
            rules.push(Rule {
                line: number,
                targets: Vec::new(),
                commands: Vec::new(),
            });
        }
    }
    flush(&mut rules, &mut raw);
    rules.retain(|r| !r.targets.is_empty());
    rules
}

/// Is `path` a Makefile the checks should read?
pub fn is_makefile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(name, "Makefile" | "makefile" | "GNUmakefile") || name.ends_with(".mk")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rules_commands_and_lines() {
        let text = "\
.PHONY: a release
VERSION := $(shell cat VERSION)

a: b
\t@cargo build \\
\t  --release
\t-echo $$HOME

release: ; git tag v1
X = 1
\techo orphan
";
        let rules = parse(text);
        let a = rules.iter().find(|r| r.targets == ["a"]).unwrap();
        assert_eq!(a.line, 4);
        assert_eq!(a.commands.len(), 2);
        assert_eq!(a.commands[0].0, 5);
        assert_eq!(
            shell::words(&a.commands[0].1),
            vec!["cargo", "build", "--release"]
        );
        assert_eq!(a.commands[1], (7, "echo $HOME".to_string()));
        let release = rules.iter().find(|r| r.targets == ["release"]).unwrap();
        assert_eq!(release.commands, vec![(9, "git tag v1".to_string())]);
        // A recipe line after an assignment does not attach to `release`.
        assert_eq!(release.commands.len(), 1);
        assert!(
            !rules
                .iter()
                .any(|r| r.targets.iter().any(|t| t == "VERSION"))
        );
    }
}
