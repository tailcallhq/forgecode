use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use anyhow::Context;
use bytes::Bytes;
use forge_app::domain::{
    ExecuteRule, Fetch, McpRule, Permission, PermissionOperation, Policy, PolicyConfig,
    PolicyEngine, ReadRule, Rule, WriteRule, is_safe_rule_token, parse_simple_command,
};
use forge_app::{
    DirectoryReaderInfra, EnvironmentInfra, FileInfoInfra, FileReaderInfra, FileWriterInfra,
    PolicyDecision, PolicyService, UserInfra,
};
use strum_macros::{Display, EnumIter};

/// User response for permission confirmation requests
#[derive(Debug, Clone, PartialEq, Eq, Display, EnumIter, strum_macros::EnumString)]
pub enum PolicyPermission {
    /// Accept the operation
    #[strum(to_string = "Accept")]
    Accept,
    /// Reject the operation
    #[strum(to_string = "Reject")]
    Reject,
    /// Accept the operation and remember this choice for similar operations
    #[strum(to_string = "Accept and Remember")]
    AcceptAndRemember,
}

#[derive(Clone)]
pub struct ForgePolicyService<I> {
    infra: Arc<I>,
}
/// Default policies loaded once at startup from the embedded YAML file
static DEFAULT_POLICIES: LazyLock<PolicyConfig> = LazyLock::new(|| {
    let yaml_content = include_str!("./permissions.default.yaml");
    serde_yml::from_str(yaml_content).expect(
        "Failed to parse default policies YAML. This should never happen as the YAML is embedded.",
    )
});

impl<I> ForgePolicyService<I>
where
    I: FileReaderInfra + FileWriterInfra + FileInfoInfra + EnvironmentInfra + DirectoryReaderInfra,
{
    pub fn new(infra: Arc<I>) -> Self {
        Self { infra }
    }

    fn permissions_path(&self) -> PathBuf {
        self.infra.get_environment().permissions_path()
    }

    /// Create a policies collection with sensible defaults
    /// Returns a clone of the preloaded default policies
    fn load_default_policies() -> PolicyConfig {
        DEFAULT_POLICIES.clone()
    }

    /// Add a policy for a specific operation type
    async fn add_policy_for_operation(
        &self,
        operation: &PermissionOperation,
    ) -> anyhow::Result<Option<PathBuf>>
    where
        I: UserInfra,
    {
        if let Some(new_policy) = create_policy_for_operation(operation, None) {
            // TODO: Can return a diff later
            self.modify_policy(new_policy).await?;
            Ok(Some(self.permissions_path()))
        } else {
            Ok(None)
        }
    }

    /// Load all policy definitions from the forge/policies directory
    async fn read_policies(&self) -> anyhow::Result<Option<PolicyConfig>> {
        let policies_path = self.permissions_path();
        if !self.infra.exists(&policies_path).await? {
            return Ok(None);
        }

        let content = self.infra.read_utf8(&policies_path).await?;
        let policies = serde_yml::from_str(&content)
            .with_context(|| format!("Failed to parse policy {}", policies_path.display()))?;

        Ok(Some(policies))
    }

    /// Add or modify a policy in the policies file
    async fn modify_policy(&self, policy: Policy) -> anyhow::Result<()> {
        let policies_path = self.permissions_path();
        let mut policies = self.read_policies().await?.unwrap_or_default();

        // Add the new policy to the collection
        policies = policies.add_policy(policy);

        // Serialize the updated policies to YAML
        let new_content = serde_yml::to_string(&policies)
            .with_context(|| "Failed to serialize policies to YAML")?;

        // Write the updated content
        self.infra
            .write(&policies_path, Bytes::from(new_content.to_owned()))
            .await?;

        Ok(())
    }

    /// Create a default policies file if it does not exist
    async fn init_policies(&self) -> anyhow::Result<()> {
        let policies_path = self.permissions_path();

        // Check if the file already exists
        if self.infra.exists(&policies_path).await? {
            return Ok(());
        }

        // Get the default policies content
        let default_policies = Self::load_default_policies();
        let content = serde_yml::to_string(&default_policies)
            .with_context(|| "Failed to serialize default policies to YAML")?;

        // Write the default policies to the file
        self.infra
            .write(&policies_path, Bytes::from(content))
            .await?;

        Ok(())
    }

    /// Get or create policies, prompting user if needed
    #[async_recursion::async_recursion]
    async fn get_or_create_policies(&self) -> anyhow::Result<(PolicyConfig, Option<PathBuf>)>
    where
        I: UserInfra,
    {
        if let Some(policies) = self.read_policies().await? {
            Ok((policies, None))
        } else {
            self.init_policies().await?;
            let (policies, _) = self.get_or_create_policies().await?;
            Ok((policies, Some(self.permissions_path())))
        }
    }
}

#[async_trait::async_trait]
impl<I> PolicyService for ForgePolicyService<I>
where
    I: FileReaderInfra
        + FileWriterInfra
        + FileInfoInfra
        + EnvironmentInfra
        + DirectoryReaderInfra
        + UserInfra,
{
    /// Check if an operation is allowed based on policies and handle user
    /// confirmation
    async fn check_operation_permission(
        &self,
        operation: &PermissionOperation,
    ) -> anyhow::Result<PolicyDecision> {
        let (policies, path) = self.get_or_create_policies().await?;

        let engine = PolicyEngine::new(&policies);
        let permission = engine.can_perform(operation);

        match permission {
            Permission::Deny => Ok(PolicyDecision { allowed: false, path }),
            Permission::Allow => Ok(PolicyDecision { allowed: true, path }),
            Permission::Confirm => {
                // Request user confirmation using UserInfra
                let confirmation_msg = match operation {
                    PermissionOperation::Read { message, .. } => {
                        format!("{message}. How would you like to proceed?")
                    }
                    PermissionOperation::Write { message, .. } => {
                        format!("{message}. How would you like to proceed?")
                    }
                    PermissionOperation::Execute { .. } => {
                        "How would you like to proceed?".to_string()
                    }
                    PermissionOperation::Fetch { message, .. } => {
                        format!("{message}. How would you like to proceed?")
                    }
                    PermissionOperation::Mcp { message, .. } => {
                        format!("{message}. How would you like to proceed?")
                    }
                };

                match self
                    .infra
                    .select_one_enum::<PolicyPermission>(&confirmation_msg)
                    .await?
                {
                    Some(PolicyPermission::Accept) => Ok(PolicyDecision { allowed: true, path }),
                    Some(PolicyPermission::AcceptAndRemember) => {
                        let update_path = self.add_policy_for_operation(operation).await?;
                        Ok(PolicyDecision { allowed: true, path: update_path.or(path) })
                    }
                    Some(PolicyPermission::Reject) | None => {
                        Ok(PolicyDecision { allowed: false, path })
                    }
                }
            }
        }
    }
}

/// Returns `true` if `cmd` is a shell interpreter, wrapper, or evaluator that
/// can execute arbitrary subcommands or scripts and therefore must not be
/// persisted as an auto-allow wildcard rule.
fn is_shell_or_wrapper_command(cmd: &str) -> bool {
    let basename = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);
    let lower = basename.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower);

    matches!(
        stem,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "fish"
            | "ash"
            | "csh"
            | "tcsh"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "eval"
            | "exec"
            | "source"
            | "."
            | "env"
            | "sudo"
            | "doas"
            | "su"
            | "xargs"
            | "nohup"
            | "timeout"
            | "time"
            | "command"
            | "builtin"
    )
}

/// Create a policy for an operation based on its type
fn create_policy_for_operation(
    operation: &PermissionOperation,
    dir: Option<String>,
) -> Option<Policy> {
    fn create_file_policy(
        path: &std::path::Path,
        rule_constructor: fn(String) -> Rule,
    ) -> Option<Policy> {
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|extension| Policy::Simple {
                permission: Permission::Allow,
                rule: rule_constructor(format!("*.{extension}")),
            })
    }

    match operation {
        PermissionOperation::Read { path, cwd: _, message: _ } => {
            create_file_policy(path, |pattern| {
                Rule::Read(ReadRule { read: pattern, dir: None })
            })
        }
        PermissionOperation::Write { path, cwd: _, message: _ } => {
            create_file_policy(path, |pattern| {
                Rule::Write(WriteRule { write: pattern, dir: None })
            })
        }

        PermissionOperation::Fetch { url, cwd: _, message: _ } => {
            if let Ok(parsed_url) = url::Url::parse(url) {
                parsed_url.host_str().map(|host| Policy::Simple {
                    permission: Permission::Allow,
                    rule: Rule::Fetch(Fetch { url: format!("{host}*"), dir: None }),
                })
            } else {
                Some(Policy::Simple {
                    permission: Permission::Allow,
                    rule: Rule::Fetch(Fetch { url: url.to_string(), dir: None }),
                })
            }
        }
        PermissionOperation::Execute { command, cwd: _ } => {
            let parts = parse_simple_command(command)?;
            match parts.as_slice() {
                [] => None,
                [cmd] => {
                    (is_safe_rule_token(cmd) && !is_shell_or_wrapper_command(cmd)).then(|| {
                        Policy::Simple {
                            permission: Permission::Allow,
                            rule: Rule::Execute(ExecuteRule { command: format!("{cmd} *"), dir }),
                        }
                    })
                }
                [cmd, subcmd, ..] => (is_safe_rule_token(cmd)
                    && !is_shell_or_wrapper_command(cmd)
                    && is_safe_rule_token(subcmd)
                    && !subcmd.starts_with('-')
                    && !subcmd.starts_with('/'))
                .then(|| Policy::Simple {
                    permission: Permission::Allow,
                    rule: Rule::Execute(ExecuteRule { command: format!("{cmd} {subcmd} *"), dir }),
                }),
            }
        }
        PermissionOperation::Mcp { tool, cwd: _, message: _ } => {
            (!tool.trim().is_empty()).then(|| Policy::Simple {
                permission: Permission::Allow,
                rule: Rule::Mcp(McpRule { mcp: glob::Pattern::escape(tool), dir }),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn test_create_policy_for_read_operation() {
        let path = PathBuf::from("/path/to/file.rs");
        let operation = PermissionOperation::Read {
            path,
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Read file: /path/to/file.rs".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Read(ReadRule { read: "*.rs".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_write_operation() {
        let path = PathBuf::from("/path/to/file.json");
        let operation = PermissionOperation::Write {
            path,
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Create/overwrite file: /path/to/file.json".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Write(WriteRule { write: "*.json".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_write_patch_operation() {
        let path = PathBuf::from("/path/to/file.toml");
        let operation = PermissionOperation::Write {
            path,
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Modify file: /path/to/file.toml".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Write(WriteRule { write: "*.toml".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_net_fetch_operation() {
        let url = "https://example.com/api/data".to_string();
        let operation = PermissionOperation::Fetch {
            url,
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Fetch content from URL: https://example.com/api/data".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Fetch(Fetch { url: "example.com*".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_execute_operation_with_subcommand() {
        let command = "git push origin main".to_string();
        let operation =
            PermissionOperation::Execute { command, cwd: std::path::PathBuf::from("/test/cwd") };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Execute(ExecuteRule { command: "git push *".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_execute_operation_single_command() {
        let command = "ls".to_string();
        let operation =
            PermissionOperation::Execute { command, cwd: std::path::PathBuf::from("/test/cwd") };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Execute(ExecuteRule { command: "ls *".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_file_without_extension() {
        let path = PathBuf::from("/path/to/file");
        let operation = PermissionOperation::Read {
            path,
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Read file: /path/to/file".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);

        let expected = None;

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_invalid_url() {
        let url = "not-a-valid-url".to_string();
        let operation = PermissionOperation::Fetch {
            url,
            cwd: std::path::PathBuf::from("/test/cwd"),
            message: "Fetch content from URL: not-a-valid-url".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Fetch(Fetch { url: "not-a-valid-url".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_empty_execute_command() {
        let command = "".to_string();
        let operation =
            PermissionOperation::Execute { command, cwd: std::path::PathBuf::from("/test/cwd") };

        let actual = create_policy_for_operation(&operation, None);

        let expected = None;

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_execute_operation_with_working_directory() {
        let command = "ls".to_string();
        let operation =
            PermissionOperation::Execute { command, cwd: std::path::PathBuf::from("/test/cwd") };
        let working_directory = Some("/home/user/project".to_string());

        let actual = create_policy_for_operation(&operation, working_directory.clone());

        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Execute(ExecuteRule {
                command: "ls *".to_string(),
                dir: working_directory,
            }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_rejects_compound_and_unsafe_execute_commands() {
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
            "git status 'unclosed",
            "PATH=/evil git status",
            "ls *",
            "git [a-z]",
            "bash -c \"echo hi\"",
            "/bin/bash -c \"echo hi\"",
            "sh -c \"ls\"",
            "eval \"echo hi\"",
            "sudo ls",
            "env ls",
            "cmd /C dir",
            "CMD.EXE /c dir",
            "powershell -Command ls",
            "python3 -c \"print(1)\"",
            "node -e \"console.log(1)\"",
            "git -C /repo status",
            "ls -la",
        ];

        for cmd in unsafe_commands {
            let fixture = PermissionOperation::Execute {
                command: cmd.to_string(),
                cwd: PathBuf::from("/test/cwd"),
            };
            let actual = create_policy_for_operation(&fixture, None);
            assert_eq!(
                actual, None,
                "unsafe command should not be remembered: {cmd:?}"
            );
        }
    }

    #[test]
    fn test_create_policy_for_mcp_operation() {
        let operation = PermissionOperation::Mcp {
            tool: "mcp_github_tool_list_issues".to_string(),
            cwd: PathBuf::from("/test/cwd"),
            message: "Execute MCP tool: mcp_github_tool_list_issues".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);
        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Mcp(McpRule { mcp: "mcp_github_tool_list_issues".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_create_policy_for_mcp_operation_escapes_glob_chars() {
        let operation = PermissionOperation::Mcp {
            tool: "mcp_*_tool".to_string(),
            cwd: PathBuf::from("/test/cwd"),
            message: "Execute MCP tool: mcp_*_tool".to_string(),
        };

        let actual = create_policy_for_operation(&operation, None);
        let expected = Some(Policy::Simple {
            permission: Permission::Allow,
            rule: Rule::Mcp(McpRule { mcp: "mcp_[*]_tool".to_string(), dir: None }),
        });

        assert_eq!(actual, expected);
    }

    mod service_tests {
        use std::collections::{BTreeMap, HashMap, VecDeque};
        use std::path::Path;

        use fake::{Fake, Faker};
        use forge_app::domain::{ConfigOperation, Environment, FileInfo};
        use pretty_assertions::assert_eq;
        use tokio::sync::Mutex;

        use super::*;

        struct MockPolicyInfra {
            env: Environment,
            files: Mutex<HashMap<PathBuf, Vec<u8>>>,
            responses: Mutex<VecDeque<Option<PolicyPermission>>>,
            prompt_count: std::sync::atomic::AtomicUsize,
        }

        impl MockPolicyInfra {
            fn new(
                initial_policy_yaml: Option<&str>,
                responses: Vec<Option<PolicyPermission>>,
            ) -> Self {
                let mut env: Environment = Faker.fake();
                env.cwd = PathBuf::from("/workspace/project");
                env.base_path = PathBuf::from("/workspace/.forge");

                let mut files = HashMap::new();
                if let Some(yaml) = initial_policy_yaml {
                    files.insert(env.permissions_path(), yaml.as_bytes().to_vec());
                }

                Self {
                    env,
                    files: Mutex::new(files),
                    responses: Mutex::new(VecDeque::from(responses)),
                    prompt_count: std::sync::atomic::AtomicUsize::new(0),
                }
            }

            async fn read_permissions_yaml(&self) -> Option<String> {
                let files = self.files.lock().await;
                files
                    .get(&self.env.permissions_path())
                    .map(|b| String::from_utf8(b.clone()).expect("valid utf8"))
            }
        }

        impl EnvironmentInfra for MockPolicyInfra {
            type Config = forge_config::ForgeConfig;

            fn get_environment(&self) -> Environment {
                self.env.clone()
            }

            fn get_config(&self) -> anyhow::Result<Self::Config> {
                Ok(forge_config::ForgeConfig::default())
            }

            async fn update_environment(&self, _ops: Vec<ConfigOperation>) -> anyhow::Result<()> {
                unimplemented!()
            }

            fn get_env_var(&self, _key: &str) -> Option<String> {
                None
            }

            fn get_env_vars(&self) -> BTreeMap<String, String> {
                BTreeMap::new()
            }
        }

        #[async_trait::async_trait]
        impl FileReaderInfra for MockPolicyInfra {
            async fn read_utf8(&self, path: &Path) -> anyhow::Result<String> {
                let files = self.files.lock().await;
                let bytes = files
                    .get(path)
                    .ok_or_else(|| anyhow::anyhow!("file not found: {}", path.display()))?;
                Ok(String::from_utf8(bytes.clone())?)
            }

            fn read_batch_utf8(
                &self,
                _batch_size: usize,
                _paths: Vec<PathBuf>,
            ) -> impl futures::Stream<Item = (PathBuf, anyhow::Result<String>)> + Send {
                futures::stream::empty()
            }

            async fn read(&self, path: &Path) -> anyhow::Result<Vec<u8>> {
                let files = self.files.lock().await;
                files
                    .get(path)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("file not found: {}", path.display()))
            }

            async fn range_read_utf8(
                &self,
                _path: &Path,
                _start_line: u64,
                _end_line: u64,
            ) -> anyhow::Result<(String, FileInfo)> {
                unimplemented!()
            }
        }

        #[async_trait::async_trait]
        impl FileWriterInfra for MockPolicyInfra {
            async fn write(&self, path: &Path, contents: Bytes) -> anyhow::Result<()> {
                self.files
                    .lock()
                    .await
                    .insert(path.to_path_buf(), contents.to_vec());
                Ok(())
            }

            async fn append(&self, _path: &Path, _contents: Bytes) -> anyhow::Result<()> {
                unimplemented!()
            }

            async fn write_temp(
                &self,
                _prefix: &str,
                _ext: &str,
                _content: &str,
            ) -> anyhow::Result<PathBuf> {
                unimplemented!()
            }
        }

        #[async_trait::async_trait]
        impl FileInfoInfra for MockPolicyInfra {
            async fn is_binary(&self, _path: &Path) -> anyhow::Result<bool> {
                Ok(false)
            }

            async fn is_file(&self, path: &Path) -> anyhow::Result<bool> {
                Ok(self.files.lock().await.contains_key(path))
            }

            async fn exists(&self, path: &Path) -> anyhow::Result<bool> {
                Ok(self.files.lock().await.contains_key(path))
            }

            async fn file_size(&self, _path: &Path) -> anyhow::Result<u64> {
                Ok(0)
            }
        }

        #[async_trait::async_trait]
        impl DirectoryReaderInfra for MockPolicyInfra {
            async fn list_directory_entries(
                &self,
                _directory: &Path,
            ) -> anyhow::Result<Vec<(PathBuf, bool)>> {
                Ok(Vec::new())
            }

            async fn read_directory_files(
                &self,
                _directory: &Path,
                _pattern: Option<&str>,
            ) -> anyhow::Result<Vec<(PathBuf, String)>> {
                Ok(Vec::new())
            }
        }

        #[async_trait::async_trait]
        impl UserInfra for MockPolicyInfra {
            async fn prompt_question(&self, _question: &str) -> anyhow::Result<Option<String>> {
                unimplemented!()
            }

            async fn select_one<T: Clone + std::fmt::Display + Send + 'static>(
                &self,
                _message: &str,
                options: Vec<T>,
            ) -> anyhow::Result<Option<T>> {
                self.prompt_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let next = self.responses.lock().await.pop_front().flatten();
                Ok(next.and_then(|choice| {
                    let choice_str = choice.to_string();
                    options
                        .into_iter()
                        .find(|opt| opt.to_string() == choice_str)
                }))
            }

            async fn select_many<T: std::fmt::Display + Clone + Send + 'static>(
                &self,
                _message: &str,
                _options: Vec<T>,
            ) -> anyhow::Result<Option<Vec<T>>> {
                unimplemented!()
            }
        }

        #[tokio::test]
        async fn test_accept_and_remember_allows_safe_subcommand_but_blocks_chaining() {
            // Start with empty policies so first execute triggers confirmation
            let infra = Arc::new(MockPolicyInfra::new(
                Some("policies: []\n"),
                vec![
                    Some(PolicyPermission::AcceptAndRemember),
                    Some(PolicyPermission::Reject),
                ],
            ));
            let fixture = ForgePolicyService::new(infra.clone());
            let cwd = PathBuf::from("/workspace/project");

            // 1. Accept and remember `git status`
            let first = fixture
                .check_operation_permission(&PermissionOperation::Execute {
                    command: "git status".to_string(),
                    cwd: cwd.clone(),
                })
                .await
                .unwrap();
            assert_eq!(first.allowed, true);
            assert!(first.path.is_some());

            // 2. Subsequent safe `git status --short` is auto-allowed without prompting
            let second = fixture
                .check_operation_permission(&PermissionOperation::Execute {
                    command: "git status --short".to_string(),
                    cwd: cwd.clone(),
                })
                .await
                .unwrap();
            assert_eq!(second.allowed, true);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                1
            );

            // 3. Compound command `git status && id` must NOT be auto-allowed
            let chained = fixture
                .check_operation_permission(&PermissionOperation::Execute {
                    command: "git status && id".to_string(),
                    cwd,
                })
                .await
                .unwrap();
            assert_eq!(chained.allowed, false);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                2
            );
        }

        #[tokio::test]
        async fn test_accept_and_remember_unsafe_command_does_not_persist_rule() {
            let infra = Arc::new(MockPolicyInfra::new(
                Some("policies: []\n"),
                vec![Some(PolicyPermission::AcceptAndRemember)],
            ));
            let fixture = ForgePolicyService::new(infra.clone());

            let actual = fixture
                .check_operation_permission(&PermissionOperation::Execute {
                    command: "git status && id".to_string(),
                    cwd: PathBuf::from("/workspace/project"),
                })
                .await
                .unwrap();

            assert_eq!(actual.allowed, true);
            assert_eq!(actual.path, None);
            assert_eq!(
                infra.read_permissions_yaml().await.as_deref(),
                Some("policies: []\n")
            );
        }

        #[tokio::test]
        async fn test_mcp_operation_fails_closed_with_default_policies() {
            let infra = Arc::new(MockPolicyInfra::new(
                None,
                vec![Some(PolicyPermission::Reject)],
            ));
            let fixture = ForgePolicyService::new(infra.clone());

            let actual = fixture
                .check_operation_permission(&PermissionOperation::Mcp {
                    tool: "mcp_github_tool_create_issue".to_string(),
                    cwd: PathBuf::from("/workspace/project"),
                    message: "Execute MCP tool: mcp_github_tool_create_issue".to_string(),
                })
                .await
                .unwrap();

            assert_eq!(actual.allowed, false);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                1
            );
        }

        #[tokio::test]
        async fn test_accept_and_remember_mcp_tool_persists_yaml_and_scopes_to_exact_tool() {
            let infra = Arc::new(MockPolicyInfra::new(
                Some("policies: []\n"),
                vec![
                    Some(PolicyPermission::AcceptAndRemember),
                    Some(PolicyPermission::Reject),
                ],
            ));
            let fixture = ForgePolicyService::new(infra.clone());
            let cwd = PathBuf::from("/workspace/project");

            let target_op = PermissionOperation::Mcp {
                tool: "mcp_github_tool_list_issues".to_string(),
                cwd: cwd.clone(),
                message: "Execute MCP tool: mcp_github_tool_list_issues".to_string(),
            };
            let sibling_op = PermissionOperation::Mcp {
                tool: "mcp_github_tool_delete_repo".to_string(),
                cwd,
                message: "Execute MCP tool: mcp_github_tool_delete_repo".to_string(),
            };

            // 1. Accept and remember exact MCP tool
            let first = fixture
                .check_operation_permission(&target_op)
                .await
                .unwrap();
            assert_eq!(first.allowed, true);
            assert!(first.path.is_some());

            // Persisted YAML deserializes cleanly and contains the exact McpRule
            let persisted_yaml = infra
                .read_permissions_yaml()
                .await
                .expect("permissions YAML should be persisted");
            let parsed: PolicyConfig =
                serde_yml::from_str(&persisted_yaml).expect("persisted YAML should parse");
            let expected_config = PolicyConfig::new().add_policy(Policy::Simple {
                permission: Permission::Allow,
                rule: Rule::Mcp(McpRule {
                    mcp: "mcp_github_tool_list_issues".to_string(),
                    dir: None,
                }),
            });
            assert_eq!(parsed, expected_config);

            // 2. Subsequent invocation of the same MCP tool is auto-allowed without prompting
            let second = fixture
                .check_operation_permission(&target_op)
                .await
                .unwrap();
            assert_eq!(second.allowed, true);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                1
            );

            // 3. Sibling MCP tool still prompts and fails closed on reject
            let sibling = fixture
                .check_operation_permission(&sibling_op)
                .await
                .unwrap();
            assert_eq!(sibling.allowed, false);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                2
            );
        }

        #[tokio::test]
        async fn test_accept_and_remember_mcp_tool_with_glob_chars_escapes_and_blocks_siblings() {
            let infra = Arc::new(MockPolicyInfra::new(
                Some("policies: []\n"),
                vec![
                    Some(PolicyPermission::AcceptAndRemember),
                    Some(PolicyPermission::Reject),
                ],
            ));
            let fixture = ForgePolicyService::new(infra.clone());
            let cwd = PathBuf::from("/workspace/project");

            let glob_named_op = PermissionOperation::Mcp {
                tool: "mcp_srv_tool_a*b".to_string(),
                cwd: cwd.clone(),
                message: "Execute MCP tool: mcp_srv_tool_a*b".to_string(),
            };
            let wildcard_sibling_op = PermissionOperation::Mcp {
                tool: "mcp_srv_tool_axxxb".to_string(),
                cwd,
                message: "Execute MCP tool: mcp_srv_tool_axxxb".to_string(),
            };

            let first = fixture
                .check_operation_permission(&glob_named_op)
                .await
                .unwrap();
            assert_eq!(first.allowed, true);
            assert!(first.path.is_some());

            // Exact literal tool name reloads and auto-allows
            let second = fixture
                .check_operation_permission(&glob_named_op)
                .await
                .unwrap();
            assert_eq!(second.allowed, true);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                1
            );

            // Sibling that would match unescaped `a*b` still prompts and rejects
            let sibling = fixture
                .check_operation_permission(&wildcard_sibling_op)
                .await
                .unwrap();
            assert_eq!(sibling.allowed, false);
            assert_eq!(
                infra.prompt_count.load(std::sync::atomic::Ordering::SeqCst),
                2
            );
        }
    }
}
