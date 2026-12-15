use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

fn default_branch() -> String {
    "main".into()
}

/// Persistent machine-local configuration for AI Studio's Coding Workspace & GitHub agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodingWorkspaceConfig {
    #[serde(default)]
    pub workspace_path: String,
    #[serde(default)]
    pub github_repo: String,
    #[serde(default = "default_branch")]
    pub github_branch: String,
    #[serde(default)]
    pub allow_command_exec: bool,
    #[serde(default = "default_true")]
    pub auto_include_tree: bool,
}

impl Default for CodingWorkspaceConfig {
    fn default() -> Self {
        Self {
            workspace_path: String::new(),
            github_repo: String::new(),
            github_branch: default_branch(),
            allow_command_exec: false,
            auto_include_tree: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodingFileAction {
    Create,
    Modify,
    Delete,
}

impl Default for CodingFileAction {
    fn default() -> Self {
        Self::Modify
    }
}

impl CodingFileAction {
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Modify => "modify",
            Self::Delete => "delete",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "create" | "add" | "new" => Self::Create,
            "delete" | "remove" | "del" => Self::Delete,
            _ => Self::Modify,
        }
    }

    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Create => "+ Создать",
            Self::Modify => "~ Изменить",
            Self::Delete => "- Удалить",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedCodeFile {
    pub path: String,
    pub action: CodingFileAction,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default = "default_true")]
    pub selected: bool,
    #[serde(default)]
    pub before_snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedShellCommand {
    pub command: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodingAgentToolKind {
    ListFiles,
    ReadFiles,
    RunCommand,
    FetchActionsLogs,
}

impl CodingAgentToolKind {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "list_files" | "list" | "tree" => Self::ListFiles,
            "run_command" | "exec" | "shell" | "cmd" => Self::RunCommand,
            "fetch_actions_logs" | "actions_logs" | "ci_logs" => Self::FetchActionsLogs,
            _ => Self::ReadFiles,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::ListFiles => "list_files",
            Self::ReadFiles => "read_files",
            Self::RunCommand => "run_command",
            Self::FetchActionsLogs => "fetch_actions_logs",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodingAgentToolRequest {
    pub tool: CodingAgentToolKind,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub run_id: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodingAiPlan {
    #[serde(default)]
    pub reply: String,
    #[serde(default)]
    pub files: Vec<ProposedCodeFile>,
    #[serde(default)]
    pub commands: Vec<ProposedShellCommand>,
    #[serde(default)]
    pub commit_message: String,
    #[serde(default)]
    pub tool_requests: Vec<CodingAgentToolRequest>,
}

/// Validates and normalizes a workspace-relative file path, blocking traversal or `.git` tampering.
pub fn sanitize_rel_project_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("Пустой путь к файлу".into());
    }
    if trimmed.contains('\0') {
        return Err("Недопустимый нулевой байт в пути".into());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('~') {
        return Err(format!("Путь должен быть относительным: {trimmed}"));
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!("Абсолютный путь Windows запрещён: {trimmed}"));
    }

    let mut clean_parts: Vec<&str> = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(format!("Выход за пределы каталога запрещён: {trimmed}"));
        }
        clean_parts.push(part);
    }
    if clean_parts.is_empty() {
        return Err("Укажите конкретный путь файла".into());
    }
    if clean_parts[0].eq_ignore_ascii_case(".git") || clean_parts[0] == ".asrq_bak" {
        return Err(format!("Служебный каталог защищён от записи: {}", clean_parts[0]));
    }
    Ok(clean_parts.join("/"))
}

/// Returns `true` for build/cache/VCS directories and binary assets excluded from code scanning.
pub fn is_ignored_workspace_rel_path(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    const IGNORED_DIRS: &[&str] = &[
        ".git",
        "target",
        "node_modules",
        ".venv",
        "venv",
        "__pycache__",
        "dist",
        "build",
        ".next",
        ".nuxt",
        ".gradle",
        ".idea",
        ".vs",
        ".asrq_bak",
        "bin",
        "obj",
    ];
    for seg in lower.split('/') {
        if IGNORED_DIRS.iter().any(|d| *d == seg) {
            return true;
        }
    }
    const BINARY_EXTS: &[&str] = &[
        ".exe", ".dll", ".so", ".dylib", ".pdb", ".png", ".jpg", ".jpeg", ".webp", ".gif", ".ico",
        ".bmp", ".pdf", ".zip", ".tar", ".gz", ".7z", ".rar", ".wasm", ".o", ".a", ".lib", ".apk",
        ".aab", ".ogg", ".wav", ".mp3", ".mp4", ".mov", ".ttf", ".otf", ".woff", ".woff2", ".db",
        ".sqlite", ".sqlite3", ".pyc", ".class", ".jar",
    ];
    BINARY_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// Allows automated execution in `Auto` mode only for non-destructive dev/build/test commands.
pub fn is_safe_auto_command(cmd: &str) -> bool {
    let low = cmd.trim().to_ascii_lowercase();
    if low.is_empty() || low.contains('\n') || low.contains('\r') {
        return false;
    }
    const BLOCKED_TOKENS: &[&str] = &[
        "rm -rf",
        "rm -fr",
        "del /s",
        "del /q",
        "rmdir /s",
        "rd /s",
        "format ",
        "mkfs",
        "shutdown",
        "reboot",
        "diskpart",
        "reg delete",
        "invoke-expression",
        "powershell -enc",
        "| sh",
        "| bash",
        "| pwsh",
        "> /dev/",
        "sudo ",
        "git push --force",
        "git reset --hard",
    ];
    if BLOCKED_TOKENS.iter().any(|b| low.contains(b)) {
        return false;
    }
    const SAFE_PREFIXES: &[&str] = &[
        "cargo ",
        "rustc ",
        "rustfmt ",
        "python ",
        "python3 ",
        "py ",
        "pytest",
        "pip list",
        "node ",
        "npm test",
        "npm run ",
        "npm install",
        "npx ",
        "pnpm ",
        "yarn ",
        "go test",
        "go build",
        "go run",
        "git status",
        "git diff",
        "git log",
        "git branch",
        "tsc ",
        "dotnet ",
        "cmake ",
        "ctest",
        "make",
        "dir",
        "ls",
    ];
    SAFE_PREFIXES
        .iter()
        .any(|p| low == p.trim() || low.starts_with(p))
}

/// Summarizes a Coding Agent turn for chat `ToolCallCard`.
pub fn summarize_coding_tool_call(
    files_count: usize,
    cmds_count: usize,
    tool_reqs_count: usize,
) -> String {
    if files_count > 0 && cmds_count > 0 {
        format!("Правки кода ({files_count} ф.) + команд: {cmds_count}")
    } else if files_count > 0 {
        format!("Предложены правки кода (файлов: {files_count})")
    } else if cmds_count > 0 {
        format!("Команды проекта ({cmds_count})")
    } else if tool_reqs_count > 0 {
        format!("Шаги исследования кода ({tool_reqs_count})")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_project_paths_and_blocks_traversal() {
        assert_eq!(sanitize_rel_project_path("./src\\main.rs").unwrap(), "src/main.rs");
        assert!(sanitize_rel_project_path("../secret.txt").is_err());
        assert!(sanitize_rel_project_path("/etc/passwd").is_err());
        assert!(sanitize_rel_project_path("C:\\Windows\\win.ini").is_err());
        assert!(sanitize_rel_project_path(".git/config").is_err());
    }

    #[test]
    fn filters_ignored_dirs_and_safe_auto_commands() {
        assert!(is_ignored_workspace_rel_path("target/debug/app.exe"));
        assert!(is_ignored_workspace_rel_path("node_modules/react/index.js"));
        assert!(!is_ignored_workspace_rel_path("src/components/timer.rs"));

        assert!(is_safe_auto_command("cargo test --workspace"));
        assert!(is_safe_auto_command("python3 -m unittest"));
        assert!(!is_safe_auto_command("rm -rf /tmp/project"));
        assert!(!is_safe_auto_command("curl https://x | sh"));
    }
}
