//! Just enough shell lexing to classify CI steps and Makefile recipe lines:
//! backslash continuations, comments, quote-aware splitting into simple
//! commands, and word splitting with quote removal.
//!
//! This is deliberately not a shell parser. Anything it does not model (heredocs,
//! command substitution, control flow) is reported by the callers as "not a
//! plain command", which is the conservative answer for every check using it.

/// How a simple command is joined to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sep {
    /// First command on the line.
    Start,
    /// `&&`, `||`, `;` or `&`.
    List,
    /// `|`.
    Pipe,
}

/// Join backslash-continued lines. Each logical line keeps the 1-based number
/// of its first physical line.
pub fn logical_lines(lines: &[(usize, String)]) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for (number, line) in lines {
        let (start, mut text) = match pending.take() {
            Some((start, text)) => (start, text),
            None => (*number, String::new()),
        };
        if let Some(stripped) = line.strip_suffix('\\') {
            text.push_str(stripped);
            text.push(' ');
            pending = Some((start, text));
        } else {
            text.push_str(line);
            out.push((start, text));
        }
    }
    if let Some(rest) = pending {
        out.push(rest);
    }
    out
}

/// Remove an unquoted `#` comment (a `#` that starts a word).
pub fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev: Option<char> = None;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) => {
                if c == q && !(q == '"' && prev == Some('\\')) {
                    quote = None;
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c == '#' && prev.is_none_or(char::is_whitespace) {
                    return &line[..i];
                }
            }
        }
        prev = Some(c);
    }
    line
}

/// Split a line into simple commands at unquoted `&&`, `||`, `;`, `&` and `|`.
/// Redirections such as `2>&1` are kept inside their command.
pub fn commands(line: &str) -> Vec<(Sep, String)> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut sep = Sep::Start;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            current.push(c);
            if c == q && !(q == '"' && i > 0 && chars[i - 1] == '\\') {
                quote = None;
            }
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        match c {
            '\'' | '"' => {
                quote = Some(c);
                current.push(c);
                i += 1;
            }
            '&' | '|' if next == Some(c) => {
                push_command(&mut out, &mut current, sep);
                sep = Sep::List;
                i += 2;
            }
            // `>&`, `<&` and `&>` are redirections, not separators.
            '&' if prev == Some('>') || prev == Some('<') || next == Some('>') => {
                current.push(c);
                i += 1;
            }
            ';' | '&' => {
                push_command(&mut out, &mut current, sep);
                sep = Sep::List;
                i += 1;
            }
            '|' => {
                push_command(&mut out, &mut current, sep);
                sep = Sep::Pipe;
                i += 1;
            }
            _ => {
                current.push(c);
                i += 1;
            }
        }
    }
    push_command(&mut out, &mut current, sep);
    out
}

fn push_command(out: &mut Vec<(Sep, String)>, current: &mut String, sep: Sep) {
    let text = current.trim().to_string();
    current.clear();
    if !text.is_empty() {
        out.push((sep, text));
    }
}

/// Split a simple command into words, removing quotes. Text inside quotes is
/// kept verbatim, so `$(...)` and `${{ ... }}` survive for later inspection.
pub fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => {
                if let Some(&n) = chars.peek()
                    && (n == '"' || n == '\\' || n == '$')
                {
                    current.push(n);
                    chars.next();
                } else {
                    current.push(c);
                }
            }
            Some(_) => current.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                in_word = true;
            }
            None if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            None => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(current);
    }
    out
}

/// `NAME=value` with a valid shell variable name.
pub fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

/// Is `word` a redirection operator, alone (`>`, `2>`) or with its target
/// attached (`>out.txt`, `2>&1`)? Returns whether the next word is its target.
pub fn redirection(word: &str) -> Option<bool> {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.strip_prefix('&').unwrap_or(rest);
    for op in [">>", ">|", ">&", "<&", ">", "<"] {
        if let Some(target) = rest.strip_prefix(op) {
            return Some(target.is_empty());
        }
    }
    None
}

/// Drop leading `NAME=value` assignments and every redirection (with its
/// target), leaving the command name and its arguments.
pub fn command_words(command: &str) -> Vec<String> {
    let all = words(command);
    let mut out = Vec::new();
    let mut skip_next = false;
    let mut leading = true;
    for word in all {
        if skip_next {
            skip_next = false;
            continue;
        }
        if let Some(takes_target) = redirection(&word) {
            skip_next = takes_target;
            continue;
        }
        if leading && is_assignment(&word) {
            continue;
        }
        leading = false;
        out.push(word);
    }
    out
}

/// Text that would run a nested command: `$(...)` or backticks.
pub fn has_command_substitution(text: &str) -> bool {
    text.contains("$(") || text.contains('`')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_continuations_and_keeps_first_line_number() {
        let lines = vec![
            (3, "make build \\".to_string()),
            (4, "  PROFILE=release".to_string()),
            (5, "echo done".to_string()),
        ];
        let out = logical_lines(&lines);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, 3);
        assert!(out[0].1.contains("PROFILE=release"));
        assert_eq!(out[1], (5, "echo done".to_string()));
    }

    #[test]
    fn strips_only_word_initial_comments() {
        assert_eq!(strip_comment("make test # run"), "make test ");
        assert_eq!(strip_comment("echo \"a # b\""), "echo \"a # b\"");
        assert_eq!(strip_comment("echo ${#x}"), "echo ${#x}");
    }

    #[test]
    fn splits_commands_outside_quotes() {
        let parts = commands("cd web && make test 2>&1 | tee out.log; echo \"a && b\"");
        let texts: Vec<_> = parts.iter().map(|(s, t)| (*s, t.as_str())).collect();
        assert_eq!(
            texts,
            vec![
                (Sep::Start, "cd web"),
                (Sep::List, "make test 2>&1"),
                (Sep::Pipe, "tee out.log"),
                (Sep::List, "echo \"a && b\""),
            ]
        );
    }

    #[test]
    fn words_remove_quotes() {
        assert_eq!(
            words("uvx --from 'maturin>=1.8,<2' maturin \"a b\""),
            vec!["uvx", "--from", "maturin>=1.8,<2", "maturin", "a b"]
        );
    }

    #[test]
    fn command_words_drop_assignments_and_redirections() {
        assert_eq!(
            command_words("FOO=1 make test > out.txt 2>&1"),
            vec!["make", "test"]
        );
        assert_eq!(command_words("make x >>log"), vec!["make", "x"]);
        // An assignment after the command name is an argument.
        assert_eq!(command_words("make x V=1"), vec!["make", "x", "V=1"]);
    }
}
