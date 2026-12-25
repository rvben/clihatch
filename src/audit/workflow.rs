//! Line-oriented reading of GitHub Actions workflow and composite-action YAML:
//! `run:` scripts, `uses:` references and `taiki-e/install-action` tool lists,
//! each with the 1-based line it came from. A full YAML parser would lose the
//! line numbers the findings need; workflow files only use the handful of
//! scalar forms handled here.

/// A `run:` script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunStep {
    /// Line of the `run:` key.
    pub line: usize,
    /// Script lines with their line numbers, common indentation removed.
    pub body: Vec<(usize, String)>,
}

/// A `uses:` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uses {
    pub line: usize,
    pub value: String,
}

/// One `tool:` entry of a `taiki-e/install-action` step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallActionTool {
    pub line: usize,
    pub tool: String,
}

/// Everything the checks read from one workflow file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub runs: Vec<RunStep>,
    pub uses: Vec<Uses>,
    pub install_action_tools: Vec<InstallActionTool>,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The key and value of a `key: value` line, after any `- ` list markers. The
/// returned column is where the key starts.
fn key_value(line: &str) -> Option<(usize, &str, &str)> {
    let mut col = indent_of(line);
    let mut rest = &line[col..];
    while let Some(after) = rest.strip_prefix("- ") {
        let trimmed = after.trim_start_matches(' ');
        col += rest.len() - trimmed.len();
        rest = trimmed;
    }
    let (key, value) = rest.split_once(':')?;
    let key = key.trim_matches(['"', '\'']);
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    if !(value.is_empty() || value.starts_with(' ')) {
        return None;
    }
    Some((col, key, value.trim()))
}

/// Strip a YAML plain-scalar trailing comment and surrounding quotes.
fn scalar(value: &str) -> String {
    let value = value.trim();
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.split_once('"')) {
        return inner.0.to_string();
    }
    if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.split_once('\'')) {
        return inner.0.to_string();
    }
    match value.find(" #") {
        Some(i) => value[..i].trim_end().to_string(),
        None => value.to_string(),
    }
}

/// Read the parts of a workflow the checks need.
pub fn parse(text: &str) -> Workflow {
    let lines: Vec<&str> = text.lines().collect();
    let mut wf = Workflow::default();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let Some((col, key, value)) = key_value(line) else {
            i += 1;
            continue;
        };
        match key {
            "run" => {
                let (step, next) = read_run(&lines, i, col, value);
                if let Some(step) = step {
                    wf.runs.push(step);
                }
                i = next;
                continue;
            }
            "uses" if !value.is_empty() => {
                let value = scalar(value);
                if value.starts_with("taiki-e/install-action@") {
                    wf.install_action_tools
                        .extend(install_action_tools(&lines, i, col));
                }
                wf.uses.push(Uses { line: i + 1, value });
            }
            _ => {}
        }
        i += 1;
    }
    wf
}

/// Read a `run:` value starting at line index `i`. Returns the step (None for
/// a `defaults: run:` mapping) and the index of the next unread line.
fn read_run(lines: &[&str], i: usize, col: usize, value: &str) -> (Option<RunStep>, usize) {
    let is_block = value.starts_with('|') || value.starts_with('>');
    if !is_block && !value.is_empty() {
        let step = RunStep {
            line: i + 1,
            body: vec![(i + 1, scalar(value))],
        };
        return (Some(step), i + 1);
    }
    // Block scalar (or an empty value): every following line indented deeper
    // than the key belongs to it; blank lines are kept.
    let mut j = i + 1;
    let mut body: Vec<(usize, &str)> = Vec::new();
    while j < lines.len() {
        let l = lines[j];
        if l.trim().is_empty() {
            body.push((j + 1, ""));
            j += 1;
            continue;
        }
        if indent_of(l) <= col {
            break;
        }
        body.push((j + 1, l));
        j += 1;
    }
    while body.last().is_some_and(|(_, l)| l.is_empty()) {
        body.pop();
    }
    if !is_block {
        // `defaults: run: shell: bash` is a mapping, not a script.
        if body
            .first()
            .and_then(|(_, l)| key_value(l))
            .is_some_and(|(_, k, _)| k == "shell" || k == "working-directory")
        {
            return (None, j);
        }
    }
    let common = body
        .iter()
        .filter(|(_, l)| !l.is_empty())
        .map(|(_, l)| indent_of(l))
        .min()
        .unwrap_or(0);
    let body = body
        .into_iter()
        .map(|(n, l)| (n, l.get(common..).unwrap_or("").to_string()))
        .collect();
    (Some(RunStep { line: i + 1, body }), j)
}

/// The `with: tool:` entries of the install-action step whose `uses:` key is
/// on line index `i` at column `col`.
fn install_action_tools(lines: &[&str], i: usize, col: usize) -> Vec<InstallActionTool> {
    let mut out = Vec::new();
    for (j, l) in lines.iter().enumerate().skip(i + 1) {
        if l.trim().is_empty() || l.trim_start().starts_with('#') {
            continue;
        }
        let indent = indent_of(l);
        if indent < col || (indent == col && l[indent..].starts_with("- ")) {
            break;
        }
        if let Some((_, "tool", value)) = key_value(l) {
            for tool in scalar(value).split(',') {
                let tool = tool.trim();
                if !tool.is_empty() {
                    out.push(InstallActionTool {
                        line: j + 1,
                        tool: tool.to_string(),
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

    const WF: &str = "\
name: CI
defaults:
  run:
    shell: bash
jobs:
  test:
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
      - name: Inline
        run: make test # comment
      - run: |
          set -euo pipefail
          cargo test

          echo done
      - uses: taiki-e/install-action@062d82859d20a0f57c83c675991076a8024f2d02 # v2
        with:
          tool: nextest,cargo-hack@0.6.0
      - name: Quoted
        run: \"make lint\"
";

    #[test]
    fn reads_runs_with_line_numbers() {
        let wf = parse(WF);
        assert_eq!(
            wf.runs.len(),
            3,
            "defaults: run: is not a step: {:?}",
            wf.runs
        );
        assert_eq!(wf.runs[0].line, 10);
        assert_eq!(wf.runs[0].body, vec![(10, "make test".to_string())]);
        assert_eq!(wf.runs[1].line, 11);
        assert_eq!(
            wf.runs[1].body,
            vec![
                (12, "set -euo pipefail".to_string()),
                (13, "cargo test".to_string()),
                (14, String::new()),
                (15, "echo done".to_string()),
            ]
        );
        assert_eq!(wf.runs[2].body, vec![(20, "make lint".to_string())]);
    }

    #[test]
    fn reads_uses_and_install_action_tools() {
        let wf = parse(WF);
        assert_eq!(wf.uses.len(), 2);
        assert_eq!(wf.uses[0].line, 8);
        assert_eq!(
            wf.uses[0].value,
            "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
        );
        let tools: Vec<_> = wf
            .install_action_tools
            .iter()
            .map(|t| (t.line, t.tool.as_str()))
            .collect();
        assert_eq!(tools, vec![(18, "nextest"), (18, "cargo-hack@0.6.0")]);
    }
}
