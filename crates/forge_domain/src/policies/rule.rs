use std::fmt::{Display, Formatter};
use std::path::Path;

use glob::Pattern;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::command::{extract_command_segments, parse_simple_command};
use super::operation::PermissionOperation;

/// Rule for write operations with a glob pattern
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct WriteRule {
    pub write: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

/// Rule for read operations with a glob pattern
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct ReadRule {
    pub read: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

/// Rule for execute operations with a command pattern
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct ExecuteRule {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

/// Rule for network fetch operations with a URL pattern
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct Fetch {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

/// Rule for MCP tool operations with a tool name pattern
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct McpRule {
    pub mcp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

/// Rules that define what operations are covered by a policy
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Rule {
    /// Rule for write operations with a glob pattern
    Write(WriteRule),
    /// Rule for read operations with a glob pattern
    Read(ReadRule),
    /// Rule for execute operations with a command pattern
    Execute(ExecuteRule),
    /// Rule for network fetch operations with a URL pattern
    Fetch(Fetch),
    /// Rule for MCP tool operations with a tool name pattern
    Mcp(McpRule),
}

impl Rule {
    /// Check if this rule matches the given operation using fail-closed
    /// simple-command matching for execute rules.
    pub fn matches(&self, operation: &PermissionOperation) -> bool {
        self.matches_with_polarity(operation, false)
    }

    /// Check if this rule matches the given operation in restrictive mode
    /// (`Deny` / `Confirm`), where compound or metacharacter-containing shell
    /// commands are evaluated against both the raw command and extracted
    /// command segments so restrictive rules cannot be bypassed by chaining.
    ///
    /// # Arguments
    /// * `operation` - The operation to evaluate against this rule.
    pub fn matches_restrictive(&self, operation: &PermissionOperation) -> bool {
        self.matches_with_polarity(operation, true)
    }

    fn matches_with_polarity(&self, operation: &PermissionOperation, restrictive: bool) -> bool {
        match (self, operation) {
            (Rule::Write(rule), PermissionOperation::Write { path, cwd, message: _ }) => {
                let pattern_matches = match_pattern(&rule.write, path);
                let dir = match &rule.dir {
                    Some(wd_pattern) => match_pattern(wd_pattern, cwd),
                    None => true, /* If no working directory pattern is specified, it matches any
                                   * directory */
                };
                pattern_matches && dir
            }
            (Rule::Read(rule), PermissionOperation::Read { path, cwd, message: _ }) => {
                let pattern_matches = match_pattern(&rule.read, path);
                let dir_matches = match &rule.dir {
                    Some(wd_pattern) => match_pattern(wd_pattern, cwd),
                    None => true, /* If no working directory pattern is specified, it matches any
                                   * directory */
                };
                pattern_matches && dir_matches
            }

            (Rule::Execute(rule), PermissionOperation::Execute { command: cmd, cwd }) => {
                let command_matches = if restrictive {
                    match_execute_command_restrictive(&rule.command, cmd)
                } else {
                    match_execute_command(&rule.command, cmd)
                };
                let dir_matches = match &rule.dir {
                    Some(wd_pattern) => match_pattern(wd_pattern, cwd),
                    None => true, /* If no working directory pattern is specified, it matches any
                                   * directory */
                };
                command_matches && dir_matches
            }
            (Rule::Fetch(rule), PermissionOperation::Fetch { url, cwd, message: _ }) => {
                let url_matches = match_pattern(&rule.url, url);
                let dir_matches = match &rule.dir {
                    Some(wd_pattern) => match_pattern(wd_pattern, cwd),
                    None => true, /* If no working directory pattern is specified, it matches any
                                   * directory */
                };
                url_matches && dir_matches
            }
            (Rule::Mcp(rule), PermissionOperation::Mcp { tool, cwd, message: _ }) => {
                let tool_matches = match_pattern(&rule.mcp, tool);
                let dir_matches = match &rule.dir {
                    Some(wd_pattern) => match_pattern(wd_pattern, cwd),
                    None => true, /* If no working directory pattern is specified, it matches any
                                   * directory */
                };
                tool_matches && dir_matches
            }
            _ => false,
        }
    }
}

/// Matches parsed command tokens against a trimmed `ExecuteRule` pattern,
/// enforcing token boundaries for `"<prefix> *"` patterns.
fn match_tokens_against_pattern(pattern: &str, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }

    if let Some(prefix) = pattern.strip_suffix(" *")
        && !prefix.chars().any(|c| matches!(c, '*' | '?' | '[' | ']'))
    {
        let prefix_tokens: Vec<&str> = prefix.split_whitespace().collect();
        return !prefix_tokens.is_empty()
            && tokens.len() >= prefix_tokens.len()
            && tokens
                .iter()
                .zip(prefix_tokens.iter())
                .all(|(actual, expected)| actual == expected);
    }

    let normalized = tokens.join(" ");
    match_pattern(pattern, &normalized)
}

/// Matches a shell command against an `ExecuteRule` pattern in permissive
/// (fail-closed) mode.
///
/// Pure wildcard `"*"` matches any non-empty command. Specific command patterns
/// require the command to parse as a single simple command (no chaining,
/// redirections, substitutions, or control characters) and enforce
/// token-boundary matching for `"<prefix> *"` patterns.
fn match_execute_command(pattern: &str, command: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }

    if pattern == "*" {
        return !command.trim().is_empty();
    }

    let Some(tokens) = parse_simple_command(command) else {
        return false;
    };

    match_tokens_against_pattern(pattern, &tokens)
}

/// Matches a shell command against an `ExecuteRule` pattern in restrictive
/// (`Deny` / `Confirm`) mode.
///
/// Evaluates simple commands normally, and for compound or
/// metacharacter-containing commands evaluates both the raw command glob and
/// each extracted command segment so chaining or shell comments cannot bypass
/// restrictive policies.
fn match_execute_command_restrictive(pattern: &str, command: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }

    if pattern == "*" {
        return !command.trim().is_empty();
    }

    if let Some(tokens) = parse_simple_command(command)
        && match_tokens_against_pattern(pattern, &tokens)
    {
        return true;
    }

    if match_pattern(pattern, command.trim()) {
        return true;
    }

    extract_command_segments(command)
        .iter()
        .any(|tokens| match_tokens_against_pattern(pattern, tokens))
}

/// Helper function to match a glob pattern against a path or string
fn match_pattern<P: AsRef<Path>>(pattern: &str, target: P) -> bool {
    match Pattern::new(pattern) {
        Ok(glob_pattern) => {
            let target_str = target.as_ref().to_string_lossy();
            glob_pattern.matches(&target_str)
        }
        Err(_) => false, // Invalid pattern doesn't match anything
    }
}

impl Display for WriteRule {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if let Some(wd) = &self.dir {
            write!(f, "write '{}' in '{}'", self.write, wd)
        } else {
            write!(f, "write '{}'", self.write)
        }
    }
}

impl Display for ReadRule {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if let Some(wd) = &self.dir {
            write!(f, "read '{}' in '{}'", self.read, wd)
        } else {
            write!(f, "read '{}'", self.read)
        }
    }
}

impl Display for ExecuteRule {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if let Some(wd) = &self.dir {
            write!(f, "execute '{}' in '{}'", self.command, wd)
        } else {
            write!(f, "execute '{}'", self.command)
        }
    }
}

impl Display for Fetch {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if let Some(wd) = &self.dir {
            write!(f, "fetch '{}' in '{}'", self.url, wd)
        } else {
            write!(f, "fetch '{}'", self.url)
        }
    }
}

impl Display for McpRule {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if let Some(wd) = &self.dir {
            write!(f, "mcp '{}' in '{}'", self.mcp, wd)
        } else {
            write!(f, "mcp '{}'", self.mcp)
        }
    }
}

impl Display for Rule {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Rule::Write(rule) => write!(f, "{rule}"),
            Rule::Read(rule) => write!(f, "{rule}"),
            Rule::Execute(rule) => write!(f, "{rule}"),
            Rule::Fetch(rule) => write!(f, "{rule}"),
            Rule::Mcp(rule) => write!(f, "{rule}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use pretty_assertions::assert_eq;

    use super::*;

    fn fixture_write_operation() -> PermissionOperation {
        PermissionOperation::Write {
            path: PathBuf::from("src/main.rs"),
            cwd: PathBuf::from("/home/user/project"),
            message: "Create/overwrite file: src/main.rs".to_string(),
        }
    }

    fn fixture_patch_operation() -> PermissionOperation {
        PermissionOperation::Write {
            path: PathBuf::from("src/main.rs"),
            cwd: PathBuf::from("/home/user/project"),
            message: "Modify file: src/main.rs".to_string(),
        }
    }

    fn fixture_read_operation() -> PermissionOperation {
        PermissionOperation::Read {
            path: PathBuf::from("config/dev.yml"),
            cwd: PathBuf::from("/home/user/project"),
            message: "Read file: config/dev.yml".to_string(),
        }
    }

    fn fixture_execute_operation() -> PermissionOperation {
        PermissionOperation::Execute {
            command: "cargo build".to_string(),
            cwd: PathBuf::from("/home/user/project"),
        }
    }

    fn fixture_net_fetch_operation() -> PermissionOperation {
        PermissionOperation::Fetch {
            url: "https://api.example.com/data".to_string(),
            cwd: PathBuf::from("/home/user/project"),
            message: "Fetch content from URL: https://api.example.com/data".to_string(),
        }
    }

    #[test]
    fn test_rule_matches_write_operation() {
        let fixture = Rule::Write(WriteRule { write: "src/**/*.rs".to_string(), dir: None });
        let operation = fixture_write_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_rule_matches_write_operation_with_patch_scenario() {
        let fixture = Rule::Write(WriteRule { write: "src/**/*.rs".to_string(), dir: None });
        let operation = fixture_patch_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_rule_does_not_match_different_operation() {
        let fixture = Rule::Read(ReadRule { read: "config/*.yml".to_string(), dir: None });
        let operation = fixture_write_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, false);
    }

    #[test]
    fn test_match_pattern_exact_match() {
        let actual = match_pattern("src/main.rs", "src/main.rs");

        assert_eq!(actual, true);
    }

    #[test]
    fn test_match_pattern_glob_wildcard() {
        let actual = match_pattern("src/**/*.rs", "src/lib/main.rs");

        assert_eq!(actual, true);
    }

    #[test]
    fn test_match_pattern_no_match() {
        let actual = match_pattern("src/**/*.rs", "docs/readme.md");

        assert_eq!(actual, false);
    }

    #[test]
    fn test_execute_command_pattern_match() {
        let fixture = Rule::Execute(ExecuteRule { command: "cargo *".to_string(), dir: None });
        let operation = fixture_execute_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_read_config_pattern_match() {
        let fixture = Rule::Read(ReadRule { read: "config/*.yml".to_string(), dir: None });
        let operation = fixture_read_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_net_fetch_url_pattern_match() {
        let fixture =
            Rule::Fetch(Fetch { url: "https://api.example.com/*".to_string(), dir: None });
        let operation = fixture_net_fetch_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_execute_working_directory_pattern_match() {
        let fixture = Rule::Execute(ExecuteRule {
            command: "cargo *".to_string(),
            dir: Some("/home/user/*".to_string()),
        });
        let operation = fixture_execute_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_execute_working_directory_pattern_no_match() {
        let fixture = Rule::Execute(ExecuteRule {
            command: "cargo *".to_string(),
            dir: Some("/different/path/*".to_string()),
        });
        let operation = fixture_execute_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, false);
    }

    #[test]
    fn test_execute_no_working_directory_pattern_matches_any() {
        let fixture = Rule::Execute(ExecuteRule { command: "cargo *".to_string(), dir: None });
        let operation = fixture_execute_operation();

        let actual = fixture.matches(&operation);

        assert_eq!(actual, true);
    }

    #[test]
    fn test_execute_rule_rejects_compound_and_metacharacter_commands() {
        let fixture = Rule::Execute(ExecuteRule { command: "git status*".to_string(), dir: None });
        let unsafe_commands = [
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
            "git status \"$(id)\"",
            "git status \"`id`\"",
            "git status '\"' \"& calc & echo \" '\"'",
            "git status ^\"& calc ^\"",
            "git status %VAR%",
            "git status \"%VAR%\"",
            "git status\x0bid",
            "git status\x1b[31m",
        ];

        for cmd in unsafe_commands {
            let operation = PermissionOperation::Execute {
                command: cmd.to_string(),
                cwd: PathBuf::from("/home/user/project"),
            };
            let actual = fixture.matches(&operation);
            assert_eq!(actual, false, "command should not match: {cmd:?}");
        }
    }

    #[test]
    fn test_execute_rule_restrictive_matches_compound_commands() {
        let rm_rule = Rule::Execute(ExecuteRule { command: "rm *".to_string(), dir: None });
        let cwd = PathBuf::from("/home/user/project");

        for cmd in [
            "rm -rf / && true",
            "rm -rf /;",
            "rm -rf / #",
            "echo ok && rm -rf /",
            "echo ok; rm -rf /",
            "echo $(rm -rf /)",
            "rm -rf / > /dev/null",
        ] {
            let operation =
                PermissionOperation::Execute { command: cmd.to_string(), cwd: cwd.clone() };
            assert_eq!(
                rm_rule.matches_restrictive(&operation),
                true,
                "restrictive rule should match: {cmd:?}"
            );
        }

        let benign =
            PermissionOperation::Execute { command: "echo ok && git status".to_string(), cwd };
        assert_eq!(rm_rule.matches_restrictive(&benign), false);
    }

    #[test]
    fn test_execute_rule_space_wildcard_enforces_token_boundary() {
        let fixture = Rule::Execute(ExecuteRule { command: "ls *".to_string(), dir: None });

        let actual_exact = fixture.matches(&PermissionOperation::Execute {
            command: "ls".to_string(),
            cwd: PathBuf::from("/home/user/project"),
        });
        let actual_with_args = fixture.matches(&PermissionOperation::Execute {
            command: "ls -la".to_string(),
            cwd: PathBuf::from("/home/user/project"),
        });
        let actual_different_cmd = fixture.matches(&PermissionOperation::Execute {
            command: "lsof".to_string(),
            cwd: PathBuf::from("/home/user/project"),
        });
        let actual_chained = fixture.matches(&PermissionOperation::Execute {
            command: "ls && id".to_string(),
            cwd: PathBuf::from("/home/user/project"),
        });

        assert_eq!(actual_exact, true);
        assert_eq!(actual_with_args, true);
        assert_eq!(actual_different_cmd, false);
        assert_eq!(actual_chained, false);
    }

    #[test]
    fn test_execute_rule_allows_safe_subcommands_and_flags() {
        let git_status =
            Rule::Execute(ExecuteRule { command: "git status *".to_string(), dir: None });
        let cargo_test =
            Rule::Execute(ExecuteRule { command: "cargo test *".to_string(), dir: None });
        let catch_all = Rule::Execute(ExecuteRule { command: "*".to_string(), dir: None });
        let cwd = PathBuf::from("/home/user/project");

        assert_eq!(
            git_status.matches(&PermissionOperation::Execute {
                command: "git status".to_string(),
                cwd: cwd.clone(),
            }),
            true
        );
        assert_eq!(
            git_status.matches(&PermissionOperation::Execute {
                command: "git status --short".to_string(),
                cwd: cwd.clone(),
            }),
            true
        );
        assert_eq!(
            git_status.matches(&PermissionOperation::Execute {
                command: "git statusbar".to_string(),
                cwd: cwd.clone(),
            }),
            false
        );
        assert_eq!(
            cargo_test.matches(&PermissionOperation::Execute {
                command: "cargo test foo".to_string(),
                cwd: cwd.clone(),
            }),
            true
        );
        assert_eq!(
            catch_all.matches(&PermissionOperation::Execute {
                command: "git status && id".to_string(),
                cwd,
            }),
            true
        );
    }

    #[test]
    fn test_mcp_rule_matches_tool_and_dir() {
        let fixture = Rule::Mcp(McpRule {
            mcp: "mcp_github_*".to_string(),
            dir: Some("/home/user/*".to_string()),
        });

        let matching = PermissionOperation::Mcp {
            tool: "mcp_github_tool_list_issues".to_string(),
            cwd: PathBuf::from("/home/user/project"),
            message: "Execute MCP tool: mcp_github_tool_list_issues".to_string(),
        };
        let wrong_tool = PermissionOperation::Mcp {
            tool: "mcp_slack_tool_post".to_string(),
            cwd: PathBuf::from("/home/user/project"),
            message: "Execute MCP tool: mcp_slack_tool_post".to_string(),
        };
        let wrong_dir = PermissionOperation::Mcp {
            tool: "mcp_github_tool_list_issues".to_string(),
            cwd: PathBuf::from("/other/project"),
            message: "Execute MCP tool: mcp_github_tool_list_issues".to_string(),
        };

        assert_eq!(fixture.matches(&matching), true);
        assert_eq!(fixture.matches(&wrong_tool), false);
        assert_eq!(fixture.matches(&wrong_dir), false);
    }
}
