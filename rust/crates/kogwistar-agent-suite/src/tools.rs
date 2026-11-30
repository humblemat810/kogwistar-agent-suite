use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

use crate::authorization::{
    require_acl, require_approval, require_capabilities, AclResolver, ApprovalResolver,
};
use crate::catalog::{CapabilityCatalog, CapabilityDescriptor, CapabilityKind};
use crate::errors::{SuiteError, SuiteResult};

pub type ToolImplementation<'a> = dyn Fn(&Value) -> SuiteResult<Value> + Send + Sync + 'a;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolDescriptor {
    pub tool_id: String,
    pub name: String,
    pub summary: String,
    pub required_capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_effect: Option<String>,
}

impl ToolDescriptor {
    pub fn descriptor(&self) -> CapabilityDescriptor {
        let side_effect = self
            .side_effect
            .clone()
            .unwrap_or_else(|| "unspecified".into());
        CapabilityDescriptor {
            capability_id: format!("tool:{}", self.tool_id),
            name: self.name.clone(),
            kind: CapabilityKind::Tool,
            summary: self.summary.clone(),
            required_capabilities: self.required_capabilities.clone(),
            tags: vec!["tool".into(), side_effect.clone()],
            provider_id: "kogwistar-agent-suite".into(),
            semantic_ready: false,
            metadata: [("side_effect".to_string(), side_effect)]
                .into_iter()
                .collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolCall {
    pub tool_id: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommandResult {
    pub returncode: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandResult {
    pub fn ok(&self) -> bool {
        self.returncode == 0
    }
}

#[derive(Default)]
pub struct ToolRegistry<'a> {
    tools: BTreeMap<String, (ToolDescriptor, Box<ToolImplementation<'a>>)>,
}

impl<'a> ToolRegistry<'a> {
    pub fn register(
        &mut self,
        descriptor: ToolDescriptor,
        implementation: impl Fn(&Value) -> SuiteResult<Value> + Send + Sync + 'a,
    ) -> SuiteResult<()> {
        let side_effect = descriptor.side_effect.as_deref().unwrap_or_default();
        if !matches!(side_effect, "read" | "write") {
            return Err(SuiteError::Invalid(
                "tool side_effect must be explicit: 'read' or 'write'".into(),
            ));
        }
        if side_effect == "write" && descriptor.required_capabilities.is_empty() {
            return Err(SuiteError::Invalid(
                "write tool requires an explicit capability".into(),
            ));
        }
        if self.tools.contains_key(&descriptor.tool_id) {
            return Err(SuiteError::Duplicate {
                kind: "tool",
                id: descriptor.tool_id.clone(),
            });
        }
        self.tools.insert(
            descriptor.tool_id.clone(),
            (descriptor, Box::new(implementation)),
        );
        Ok(())
    }

    pub fn descriptor_catalog(&self) -> SuiteResult<CapabilityCatalog> {
        CapabilityCatalog::from_items(self.tools.values().map(|(item, _)| item.descriptor()))
    }

    pub fn call(
        &self,
        call: &ToolCall,
        allowed_capabilities: &[String],
        acl: Option<&AclResolver<'_>>,
        approve: Option<&ApprovalResolver<'_>>,
    ) -> SuiteResult<Value> {
        let (descriptor, implementation) =
            self.tools
                .get(&call.tool_id)
                .ok_or_else(|| SuiteError::Unknown {
                    kind: "tool",
                    id: call.tool_id.clone(),
                })?;
        let request = serde_json::json!({
            "tool_id": call.tool_id,
            "arguments": call.arguments,
            "side_effect": descriptor.side_effect,
        });
        require_acl(&call.tool_id, &request, acl)?;
        require_capabilities(
            &descriptor.required_capabilities,
            allowed_capabilities,
            &call.tool_id,
        )?;
        if descriptor.side_effect.as_deref() == Some("write") {
            require_approval(&call.tool_id, &request, approve)?;
        }
        implementation(&call.arguments)
    }
}

#[derive(Debug, Clone)]
pub struct LocalWorkspaceTool {
    pub root: PathBuf,
}

fn normalize(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        path.canonicalize()
            .unwrap_or_else(|_| path.to_path_buf())
            .components()
            .map(|component| {
                component
                    .as_os_str()
                    .to_string_lossy()
                    .replace("\\\\?\\", "")
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }
}

impl LocalWorkspaceTool {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: normalize(Path::new(&root.into())),
        }
    }

    fn resolve(&self, relative_path: &str) -> SuiteResult<PathBuf> {
        let target = normalize(&self.root.join(relative_path));
        if target != self.root && !target.starts_with(&self.root) {
            return Err(SuiteError::Invalid(
                "workspace path escapes configured root".into(),
            ));
        }
        Ok(target)
    }

    pub fn list_files(&self, relative_path: &str, limit: usize) -> SuiteResult<Vec<String>> {
        if limit == 0 || limit > 1000 {
            return Err(SuiteError::Invalid(
                "limit must be between 1 and 1000".into(),
            ));
        }
        let target = self.resolve(relative_path)?;
        if !target.is_dir() {
            return Err(SuiteError::Io(std::io::Error::new(
                std::io::ErrorKind::NotADirectory,
                relative_path,
            )));
        }
        let mut files = Vec::new();
        for entry in walkdir_sorted(&target)? {
            if entry.is_file() {
                files.push(
                    entry
                        .strip_prefix(&self.root)
                        .unwrap_or(&entry)
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/"),
                );
            }
        }
        files.truncate(limit);
        Ok(files)
    }

    pub fn read_text(&self, relative_path: &str, max_bytes: usize) -> SuiteResult<String> {
        if max_bytes == 0 || max_bytes > 4_194_304 {
            return Err(SuiteError::Invalid(
                "max_bytes must be between 1 and 4194304".into(),
            ));
        }
        let target = self.resolve(relative_path)?;
        let metadata = std::fs::metadata(&target)?;
        if !metadata.is_file() {
            return Err(SuiteError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                relative_path,
            )));
        }
        let bytes = std::fs::read(&target)?;
        Ok(String::from_utf8_lossy(&bytes[..bytes.len().min(max_bytes)]).into_owned())
    }

    pub fn search_text(
        &self,
        query: &str,
        relative_path: &str,
        glob: &str,
        max_matches: usize,
        max_file_bytes: usize,
    ) -> SuiteResult<Vec<serde_json::Value>> {
        if query.trim().is_empty() {
            return Err(SuiteError::Invalid("query is required".into()));
        }
        if max_matches == 0
            || max_matches > 1000
            || max_file_bytes == 0
            || max_file_bytes > 4_194_304
        {
            return Err(SuiteError::Invalid(
                "max_matches must be 1..1000 and max_file_bytes 1..4194304".into(),
            ));
        }
        let query_folded = caseless::default_case_fold_str(query);
        let target = self.resolve(relative_path)?;
        if !target.is_dir() {
            return Err(SuiteError::Io(std::io::Error::new(
                std::io::ErrorKind::NotADirectory,
                relative_path,
            )));
        }
        let pattern = if glob.is_empty() {
            "*".to_string()
        } else {
            glob.to_string()
        };
        let pattern = if pattern.contains('/') {
            pattern
        } else {
            format!("**/{pattern}")
        };
        let matcher = regex::Regex::new(&glob_to_regex(&pattern))
            .map_err(|error| SuiteError::Invalid(format!("invalid workspace glob: {error}")))?;
        let mut results = Vec::new();
        for file in walkdir_sorted(&target)? {
            if !file.is_file() || results.len() >= max_matches {
                break;
            }
            let resolved = normalize(&file);
            if resolved != self.root && !resolved.starts_with(&self.root) {
                continue;
            }
            let relative = resolved
                .strip_prefix(&self.root)
                .unwrap_or(&resolved)
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            if !matcher.is_match(&relative) {
                continue;
            }
            let Ok(content) = std::fs::read(&file) else {
                continue;
            };
            if content.len() > max_file_bytes {
                continue;
            }
            if content[..content.len().min(4096)].contains(&0) {
                continue;
            }
            let text = String::from_utf8_lossy(&content);
            for (index, line) in text.lines().enumerate() {
                if caseless::default_case_fold_str(line).contains(&query_folded) {
                    results.push(serde_json::json!({
                        "path": resolved.strip_prefix(&self.root).unwrap_or(&resolved).to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"),
                        "line": index + 1,
                        "text": line,
                    }));
                    if results.len() == max_matches {
                        break;
                    }
                }
            }
        }
        Ok(results)
    }
}

fn walkdir_sorted(root: &Path) -> SuiteResult<Vec<PathBuf>> {
    let mut entries = Vec::new();
    let mut queue = vec![root.to_path_buf()];
    while let Some(directory) = queue.pop() {
        let mut children = std::fs::read_dir(&directory)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        children.sort();
        for child in children {
            if child.is_dir() {
                queue.push(child);
            } else {
                entries.push(child);
            }
        }
    }
    entries.sort();
    Ok(entries)
}

fn glob_to_regex(pattern: &str) -> String {
    let mut output = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    output.push_str(".*");
                } else {
                    output.push_str("[^/]*");
                }
            }
            '?' => output.push_str("[^/]"),
            other => output.push_str(&regex::escape(&other.to_string())),
        }
    }
    output.push('$');
    output
}

fn read_bounded<R: Read>(reader: &mut R, limit: usize) -> Vec<u8> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let remaining = limit.saturating_sub(output.len());
                if remaining > 0 {
                    output.extend_from_slice(&buffer[..count.min(remaining)]);
                }
            }
        }
    }
    output
}

#[derive(Debug, Clone)]
pub struct GitReadTool {
    pub root: PathBuf,
    pub timeout_seconds: f64,
    pub max_output_bytes: usize,
}

impl GitReadTool {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            timeout_seconds: 10.0,
            max_output_bytes: 256 * 1024,
        }
    }

    pub fn with_limits(
        root: impl Into<PathBuf>,
        timeout_seconds: f64,
        max_output_bytes: usize,
    ) -> SuiteResult<Self> {
        if timeout_seconds <= 0.0 || timeout_seconds > 60.0 {
            return Err(SuiteError::Invalid(
                "timeout_seconds must be between 0 and 60".into(),
            ));
        }
        if max_output_bytes == 0 || max_output_bytes > 4_194_304 {
            return Err(SuiteError::Invalid(
                "max_output_bytes must be between 1 and 4194304".into(),
            ));
        }
        Ok(Self {
            root: root.into(),
            timeout_seconds,
            max_output_bytes,
        })
    }

    fn run(&self, args: &[&str]) -> SuiteResult<CommandResult> {
        let mut child = Command::new("git")
            .args(["--no-optional-locks", "-C"])
            .arg(&self.root)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout_reader = child.stdout.take();
        let stderr_reader = child.stderr.take();
        let max_output_bytes = self.max_output_bytes;
        let stdout_handle = std::thread::spawn(move || {
            stdout_reader
                .map(|mut reader| read_bounded(&mut reader, max_output_bytes))
                .unwrap_or_default()
        });
        let stderr_handle = std::thread::spawn(move || {
            stderr_reader
                .map(|mut reader| read_bounded(&mut reader, max_output_bytes))
                .unwrap_or_default()
        });
        let timeout = Duration::from_secs_f64(self.timeout_seconds);
        let status = child.wait_timeout(timeout)?;
        let timed_out = status.is_none();
        if timed_out {
            child.kill()?;
            child.wait()?;
        }
        let stdout = stdout_handle.join().unwrap_or_default();
        let stderr = stderr_handle.join().unwrap_or_default();
        if timed_out {
            return Ok(CommandResult {
                returncode: 124,
                stdout: String::from_utf8_lossy(&stdout[..stdout.len().min(self.max_output_bytes)])
                    .into_owned(),
                stderr: "git command timed out".into(),
            });
        }
        Ok(CommandResult {
            returncode: status
                .map(|status| status.code().unwrap_or(-1))
                .unwrap_or(-1),
            stdout: String::from_utf8_lossy(&stdout[..stdout.len().min(self.max_output_bytes)])
                .into_owned(),
            stderr: String::from_utf8_lossy(&stderr[..stderr.len().min(self.max_output_bytes)])
                .into_owned(),
        })
    }

    pub fn status(&self) -> SuiteResult<CommandResult> {
        self.run(&["status", "--short", "--branch"])
    }

    pub fn diff_stat(&self) -> SuiteResult<CommandResult> {
        self.run(&["diff", "--stat"])
    }

    pub fn log(&self, limit: usize) -> SuiteResult<CommandResult> {
        if limit == 0 || limit > 100 {
            return Err(SuiteError::Invalid(
                "limit must be between 1 and 100".into(),
            ));
        }
        self.run(&["log", &format!("-{limit}"), "--oneline", "--decorate"])
    }
}
