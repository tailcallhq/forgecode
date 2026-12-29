/// Parses a shell command string into tokens only if it represents a single,
/// simple command without shell control operators, redirections, substitutions,
/// control characters, escape ambiguity, Windows `cmd.exe` quote/expansion
/// metacharacters, or leading environment variable assignments.
///
/// # Arguments
/// * `command` - The raw shell command string to parse.
///
/// Returns `None` if the command is empty, malformed (e.g., unclosed quotes),
/// or contains any shell metacharacter or construct that could execute
/// additional commands or alter execution semantics.
pub fn parse_simple_command(command: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut in_single_quote = false;
    let mut in_double_quote = false;

    for ch in command.chars() {
        // Reject all control characters (newlines, NUL, VT, ESC, etc.) except
        // ASCII tab everywhere.
        if ch.is_control() && ch != '\t' {
            return None;
        }

        if in_single_quote {
            if ch == '\'' {
                in_single_quote = false;
            } else if matches!(
                ch,
                '"' | ';' | '|' | '&' | '<' | '>' | '`' | '$' | '(' | ')' | '^' | '%'
            ) {
                // Fail closed across both POSIX shells and Windows cmd.exe,
                // where single quotes do not quote operators, double quotes,
                // carets, parentheses, or %VAR% expansions.
                return None;
            } else {
                current.push(ch);
            }
            continue;
        }

        if in_double_quote {
            match ch {
                '"' => in_double_quote = false,
                // Inside double quotes, POSIX shells still evaluate `$` and
                // backticks, `\` changes escaping semantics, and Windows
                // cmd.exe still expands `%VAR%`.
                '$' | '`' | '\\' | '%' => return None,
                _ => current.push(ch),
            }
            continue;
        }

        // Outside quotes
        match ch {
            '\'' => {
                in_single_quote = true;
                has_token = true;
            }
            '"' => {
                in_double_quote = true;
                has_token = true;
            }
            // Split tokens only on ASCII space and tab (never Unicode
            // whitespace like NBSP).
            ' ' | '\t' => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            // Reject shell operators, redirections, substitutions, subshells,
            // brace groups, backslash escapes, and Windows cmd.exe `^` / `%`.
            ';' | '|' | '&' | '<' | '>' | '`' | '$' | '(' | ')' | '{' | '}' | '\\' | '^' | '%' => {
                return None;
            }
            // Reject unquoted shell comments at the start of a token.
            '#' if !has_token => {
                return None;
            }
            _ => {
                current.push(ch);
                has_token = true;
            }
        }
    }

    if in_single_quote || in_double_quote {
        return None;
    }

    if has_token {
        tokens.push(current);
    }

    let first = tokens.first()?;
    // Reject empty command names, shell negation keyword, and leading
    // environment variable assignments (e.g., `PATH=/evil cmd`).
    if first.is_empty() || first == "!" || first.contains('=') {
        return None;
    }

    Some(tokens)
}

/// Extracts normalized command token lists for each segment in a potentially
/// compound or metacharacter-containing shell command.
///
/// Intended for restrictive (`Deny` / `Confirm`) rule evaluation so compound
/// commands such as `echo ok && rm -rf /`, `rm -rf /;`, `rm -rf / #`, or
/// `echo $(rm -rf /)` cannot bypass restrictive policies.
///
/// # Arguments
/// * `command` - The raw shell command string to split into segments.
pub fn extract_command_segments(command: &str) -> Vec<Vec<String>> {
    let mut segments = Vec::new();

    for raw_segment in command.split(|c: char| {
        matches!(
            c,
            ';' | '|' | '&' | '\n' | '\r' | '\0' | '`' | '(' | ')' | '{' | '}'
        )
    }) {
        let mut tokens = Vec::new();
        let mut skip_next_redirect_target = false;

        for raw_token in raw_segment.split([' ', '\t']).filter(|t| !t.is_empty()) {
            if raw_token.starts_with('#') {
                // Unquoted shell comment terminates the rest of this segment.
                break;
            }

            if skip_next_redirect_target {
                skip_next_redirect_target = false;
                continue;
            }

            if is_redirection_token(raw_token) {
                // Bare redirection operator like `>`, `>>`, `<`, `2>` consumes
                // the following filename token; inline like `>/dev/null` does not.
                if raw_token.ends_with('>') || raw_token.ends_with('<') {
                    skip_next_redirect_target = true;
                }
                continue;
            }

            let cleaned = raw_token.trim_matches(['\'', '"']);
            if !cleaned.is_empty() {
                tokens.push(cleaned.to_string());
            }
        }

        // Strip leading environment variable assignments (e.g., `PATH=/tmp`)
        // and shell negation (`!`) so the underlying command is exposed.
        let normalized: Vec<String> = tokens
            .into_iter()
            .skip_while(|token| token == "!" || token.contains('='))
            .collect();

        if !normalized.is_empty() {
            segments.push(normalized);
        }
    }

    segments
}

fn is_redirection_token(token: &str) -> bool {
    let rest = token.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.starts_with('>') || rest.starts_with('<')
}

/// Checks whether a parsed command token can safely be embedded as a literal
/// prefix in a persisted `ExecuteRule` glob pattern.
///
/// # Arguments
/// * `token` - The parsed command or subcommand token to validate.
pub fn is_safe_rule_token(token: &str) -> bool {
    !token.is_empty()
        && !token.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    '*' | '?'
                        | '['
                        | ']'
                        | '\''
                        | '"'
                        | '\\'
                        | ';'
                        | '|'
                        | '&'
                        | '<'
                        | '>'
                        | '`'
                        | '$'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | '^'
                        | '%'
                        | '\0'
                )
        })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn test_parse_simple_command_basic() {
        let actual = parse_simple_command("git status --short");
        let expected = Some(vec![
            "git".to_string(),
            "status".to_string(),
            "--short".to_string(),
        ]);

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_parse_simple_command_quoted_args() {
        let actual = parse_simple_command("git commit -m \"fix #4113\"");
        let expected = Some(vec![
            "git".to_string(),
            "commit".to_string(),
            "-m".to_string(),
            "fix #4113".to_string(),
        ]);

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_parse_simple_command_single_quoted_arg() {
        let actual = parse_simple_command("git log --grep='fix bug' -n 5");
        let expected = Some(vec![
            "git".to_string(),
            "log".to_string(),
            "--grep=fix bug".to_string(),
            "-n".to_string(),
            "5".to_string(),
        ]);

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_parse_simple_command_does_not_split_on_nbsp() {
        let actual = parse_simple_command("git\u{00A0}status");
        let expected = Some(vec!["git\u{00A0}status".to_string()]);

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_parse_simple_command_rejects_metacharacters_and_chaining() {
        let fixture = [
            "",
            "   ",
            "git status && id",
            "git status || id",
            "git status; id",
            "git status | cat",
            "git status $(id)",
            "git status `id`",
            "git status > /tmp/out",
            "git status < /etc/passwd",
            "git status & id",
            "git status\nid",
            "git status\rid",
            "git status\0id",
            "git status\x0bid",
            "git status\x1b[31m",
            "git status \"$(id)\"",
            "git status \"`id`\"",
            "git status '&& id'",
            "git status 'unclosed",
            "git status \"unclosed",
            "(git status)",
            "{ git status; }",
            "git status # comment",
            "git\\ status",
            "PATH=/evil git status",
            "! git status",
            "git status '\"' \"& calc & echo \" '\"'",
            "git status ^\"& calc ^\"",
            "git status %VAR%",
            "git status \"%VAR%\"",
            "git status '%VAR%'",
            "git status '(calc)'",
            "git status '^calc'",
        ];

        for cmd in fixture {
            let actual = parse_simple_command(cmd);
            assert_eq!(actual, None, "command should be rejected: {cmd:?}");
        }
    }

    #[test]
    fn test_extract_command_segments() {
        let actual = extract_command_segments("echo ok && PATH=/tmp rm -rf / > /dev/null # tail");
        let expected = vec![
            vec!["echo".to_string(), "ok".to_string()],
            vec!["rm".to_string(), "-rf".to_string(), "/".to_string()],
        ];

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_is_safe_rule_token() {
        assert_eq!(is_safe_rule_token("git"), true);
        assert_eq!(is_safe_rule_token("status"), true);
        assert_eq!(is_safe_rule_token("-la"), true);
        assert_eq!(is_safe_rule_token("./script.sh"), true);
        assert_eq!(is_safe_rule_token(""), false);
        assert_eq!(is_safe_rule_token("*"), false);
        assert_eq!(is_safe_rule_token("foo*"), false);
        assert_eq!(is_safe_rule_token("foo?"), false);
        assert_eq!(is_safe_rule_token("[a-z]"), false);
        assert_eq!(is_safe_rule_token("hello world"), false);
        assert_eq!(is_safe_rule_token("git\u{00A0}status"), false);
        assert_eq!(is_safe_rule_token("foo\x1b"), false);
    }
}
