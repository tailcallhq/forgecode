use super::operation::PermissionOperation;
use super::policy::Policy;
use crate::PolicyConfig;
use crate::policies::Permission;

/// High-level policy engine that provides convenient methods for checking
/// policies
///
/// This wrapper around Workflow provides easy-to-use methods for services to
/// check if operations are allowed without having to construct Operation enums
/// manually.
pub struct PolicyEngine<'a> {
    policies: &'a PolicyConfig,
}

impl<'a> PolicyEngine<'a> {
    /// Create a new PolicyEngine from a workflow
    pub fn new(policies: &'a PolicyConfig) -> Self {
        Self { policies }
    }

    /// Check if an operation is allowed
    /// Returns permission result
    pub fn can_perform(&self, operation: &PermissionOperation) -> Permission {
        self.evaluate_policies(operation)
    }

    /// Internal helper function to evaluate policies for a given operation
    /// Returns permission result, defaults to Confirm if no policies match
    fn evaluate_policies(&self, operation: &PermissionOperation) -> Permission {
        let has_policies = !self.policies.policies.is_empty();

        if !has_policies {
            return Permission::Confirm;
        }

        let mut last_allow: Option<Permission> = None;

        // Evaluate all policies in order: workflow policies first, then
        // extended policies

        if let Some(permission) = self.evaluate_policy_set(self.policies.policies.iter(), operation)
        {
            match permission {
                Permission::Deny | Permission::Confirm => {
                    // Return immediately for denials or confirmations
                    return permission;
                }
                Permission::Allow => {
                    // Keep track of the last allow
                    last_allow = Some(permission);
                }
            }
        }

        // Return last allow if found, otherwise default to Confirm
        last_allow.unwrap_or(Permission::Confirm)
    }

    /// Helper function to evaluate a set of policies
    /// Returns the first non-Allow result, or the last Allow result if all are
    /// Allow
    fn evaluate_policy_set<'p, I: IntoIterator<Item = &'p Policy>>(
        &self,
        policies: I,
        operation: &PermissionOperation,
    ) -> Option<Permission> {
        let mut last_allow: Option<Permission> = None;

        for policy in policies {
            if let Some(permission) = policy.eval(operation) {
                match permission {
                    Permission::Deny | Permission::Confirm => {
                        // Return immediately for denials or confirmations
                        return Some(permission);
                    }
                    Permission::Allow => {
                        // Keep track of the last allow
                        last_allow = Some(permission);
                    }
                }
            }
        }

        last_allow
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::{ExecuteRule, Fetch, Permission, Policy, PolicyConfig, ReadRule, Rule, WriteRule};

    fn fixture_workflow_with_read_policy() -> PolicyConfig {
        PolicyConfig::new().add_policy(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Read(ReadRule { read: "src/**/*.rs".to_string(), dir: None }),
        })
    }

    fn fixture_workflow_with_write_policy() -> PolicyConfig {
        PolicyConfig::new().add_policy(Policy::Simple {
            permission: Permission::Deny,
            rule: Rule::Write(WriteRule { write: "**/*.rs".to_string(), dir: None }),
        })
    }

    fn fixture_workflow_with_execute_policy() -> PolicyConfig {
        PolicyConfig::new().add_policy(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Execute(ExecuteRule { command: "cargo *".to_string(), dir: None }),
        })
    }

    fn fixture_workflow_with_write_policy_confirm() -> PolicyConfig {
        PolicyConfig::new().add_policy(Policy::Simple {
            permission: Permission::Confirm,
            rule: Rule::Write(WriteRule { write: "src/**/*.rs".to_string(), dir: None }),
        })
    }

    fn fixture_workflow_with_net_fetch_policy() -> PolicyConfig {
        PolicyConfig::new().add_policy(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Fetch(Fetch { url: "https://api.example.com/*".to_string(), dir: None }),
        })
    }

    #[test]
    fn test_policy_engine_can_perform_read() {
        let fixture_workflow = fixture_workflow_with_read_policy();
        let fixture = PolicyEngine::new(&fixture_workflow);
        let operation = PermissionOperation::Read {
            path: std::path::PathBuf::from("src/main.rs"),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Read file: src/main.rs".to_string(),
        };

        let actual = fixture.can_perform(&operation);

        assert_eq!(actual, Permission::Allow);
    }

    #[test]
    fn test_policy_engine_can_perform_write() {
        let fixture_workflow = fixture_workflow_with_write_policy();
        let fixture = PolicyEngine::new(&fixture_workflow);
        let operation = PermissionOperation::Write {
            path: std::path::PathBuf::from("src/main.rs"),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Create/overwrite file: src/main.rs".to_string(),
        };

        let actual = fixture.can_perform(&operation);

        assert_eq!(actual, Permission::Deny);
    }

    #[test]
    fn test_policy_engine_can_perform_write_with_confirm() {
        let fixture_workflow = fixture_workflow_with_write_policy_confirm();
        let fixture = PolicyEngine::new(&fixture_workflow);
        let operation = PermissionOperation::Write {
            path: std::path::PathBuf::from("src/main.rs"),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Create/overwrite file: src/main.rs".to_string(),
        };

        let actual = fixture.can_perform(&operation);

        assert_eq!(actual, Permission::Confirm);
    }

    #[test]
    fn test_policy_engine_can_perform_execute() {
        let fixture_workflow = fixture_workflow_with_execute_policy();
        let fixture = PolicyEngine::new(&fixture_workflow);
        let operation = PermissionOperation::Execute {
            command: "cargo build".to_string(),
            cwd: std::path::PathBuf::from("/test/cwd"),
        };

        let actual = fixture.can_perform(&operation);

        assert_eq!(actual, Permission::Allow);
    }

    #[test]
    fn test_policy_engine_can_perform_net_fetch() {
        let fixture_workflow = fixture_workflow_with_net_fetch_policy();
        let fixture = PolicyEngine::new(&fixture_workflow);
        let operation = PermissionOperation::Fetch {
            url: "https://api.example.com/data".to_string(),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Fetch content from URL: https://api.example.com/data".to_string(),
        };

        let actual = fixture.can_perform(&operation);

        assert_eq!(actual, Permission::Allow);
    }

    #[test]
    fn test_policy_engine_mcp_fails_closed_without_mcp_rule() {
        let fixture_workflow = PolicyConfig::new()
            .add_policy(Policy::Simple {
                permission: Permission::Allow,
                rule: Rule::Read(ReadRule { read: "**/*".to_string(), dir: None }),
            })
            .add_policy(Policy::Simple {
                permission: Permission::Allow,
                rule: Rule::Execute(ExecuteRule { command: "*".to_string(), dir: None }),
            });
        let fixture = PolicyEngine::new(&fixture_workflow);
        let operation = PermissionOperation::Mcp {
            tool: "mcp_github_tool_create_issue".to_string(),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Execute MCP tool: mcp_github_tool_create_issue".to_string(),
        };

        let actual = fixture.can_perform(&operation);

        assert_eq!(actual, Permission::Confirm);
    }

    #[test]
    fn test_policy_engine_mcp_honors_allow_and_deny_rules() {
        use crate::McpRule;

        let fixture_workflow = PolicyConfig::new()
            .add_policy(Policy::Simple {
                permission: Permission::Allow,
                rule: Rule::Mcp(McpRule { mcp: "mcp_github_*".to_string(), dir: None }),
            })
            .add_policy(Policy::Simple {
                permission: Permission::Deny,
                rule: Rule::Mcp(McpRule { mcp: "mcp_github_tool_delete_*".to_string(), dir: None }),
            });
        let fixture = PolicyEngine::new(&fixture_workflow);

        let allowed_op = PermissionOperation::Mcp {
            tool: "mcp_github_tool_list_issues".to_string(),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Execute MCP tool: mcp_github_tool_list_issues".to_string(),
        };
        let denied_op = PermissionOperation::Mcp {
            tool: "mcp_github_tool_delete_repo".to_string(),
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Execute MCP tool: mcp_github_tool_delete_repo".to_string(),
        };

        assert_eq!(fixture.can_perform(&allowed_op), Permission::Allow);
        assert_eq!(fixture.can_perform(&denied_op), Permission::Deny);
    }

    #[test]
    fn test_policy_engine_execute_rule_blocks_chaining_and_wrong_dir() {
        let fixture_workflow = PolicyConfig::new().add_policy(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Execute(ExecuteRule {
                command: "git status *".to_string(),
                dir: Some("/workspace/project".to_string()),
            }),
        });
        let fixture = PolicyEngine::new(&fixture_workflow);

        let safe_op = PermissionOperation::Execute {
            command: "git status --short".to_string(),
            cwd: std::path::PathBuf::from("/workspace/project"),
        };
        let chained_op = PermissionOperation::Execute {
            command: "git status && id".to_string(),
            cwd: std::path::PathBuf::from("/workspace/project"),
        };
        let wrong_dir_op = PermissionOperation::Execute {
            command: "git status --short".to_string(),
            cwd: std::path::PathBuf::from("/other/dir"),
        };

        assert_eq!(fixture.can_perform(&safe_op), Permission::Allow);
        assert_eq!(fixture.can_perform(&chained_op), Permission::Confirm);
        assert_eq!(fixture.can_perform(&wrong_dir_op), Permission::Confirm);
    }

    #[test]
    fn test_policy_engine_deny_and_confirm_not_bypassed_by_wildcard_allow_on_compound_commands() {
        let fixture_workflow = PolicyConfig::new()
            .add_policy(Policy::Simple {
                permission: Permission::Allow,
                rule: Rule::Execute(ExecuteRule { command: "*".to_string(), dir: None }),
            })
            .add_policy(Policy::Simple {
                permission: Permission::Deny,
                rule: Rule::Execute(ExecuteRule { command: "rm *".to_string(), dir: None }),
            })
            .add_policy(Policy::Simple {
                permission: Permission::Confirm,
                rule: Rule::Execute(ExecuteRule { command: "git push *".to_string(), dir: None }),
            });
        let fixture = PolicyEngine::new(&fixture_workflow);
        let cwd = std::path::PathBuf::from("/workspace/project");

        for cmd in [
            "rm -rf / && true",
            "rm -rf /;",
            "rm -rf / #",
            "echo ok && rm -rf /",
        ] {
            let op = PermissionOperation::Execute { command: cmd.to_string(), cwd: cwd.clone() };
            assert_eq!(
                fixture.can_perform(&op),
                Permission::Deny,
                "deny rule should block compound command: {cmd:?}"
            );
        }

        for cmd in [
            "git push origin main && true",
            "git push origin main;",
            "git push origin main #",
            "echo ok && git push origin main",
        ] {
            let op = PermissionOperation::Execute { command: cmd.to_string(), cwd: cwd.clone() };
            assert_eq!(
                fixture.can_perform(&op),
                Permission::Confirm,
                "confirm rule should prompt on compound command: {cmd:?}"
            );
        }

        let safe_op =
            PermissionOperation::Execute { command: "echo ok && git status".to_string(), cwd };
        assert_eq!(fixture.can_perform(&safe_op), Permission::Allow);
    }

    #[test]
    fn test_policy_engine_negated_deny_stays_fail_closed_on_compound_command() {
        let fixture_workflow = PolicyConfig::new().add_policy(Policy::Not {
            not: Box::new(Policy::Simple {
                permission: Permission::Deny,
                rule: Rule::Execute(ExecuteRule { command: "git status *".to_string(), dir: None }),
            }),
        });
        let fixture = PolicyEngine::new(&fixture_workflow);
        let cwd = std::path::PathBuf::from("/workspace/project");

        let safe_op = PermissionOperation::Execute {
            command: "git status --short".to_string(),
            cwd: cwd.clone(),
        };
        let chained_op =
            PermissionOperation::Execute { command: "git status && id".to_string(), cwd };

        assert_eq!(fixture.can_perform(&safe_op), Permission::Allow);
        assert_eq!(fixture.can_perform(&chained_op), Permission::Confirm);
    }
}
