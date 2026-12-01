use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use chrono::{DateTime, Local};
use serde_json::{json, Value};
use walkdir::WalkDir;

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::integrations::{load_integration_settings, OsFileEntry};

/// Strips matching surrounding quotes and expands leading `~` to the user's home directory.
pub fn expand_user_path(raw: &str) -> AppResult<PathBuf> {
    let mut trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed = &trimmed[1..trimmed.len() - 1];
    }
    if trimmed.is_empty() {
        return Err(AppError::validation("Path cannot be empty."));
    }
    if trimmed == "~" {
        return dirs::home_dir()
            .ok_or_else(|| AppError::not_found("Could not determine user home directory."));
    }
    if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        let home = dirs::home_dir()
            .ok_or_else(|| AppError::not_found("Could not determine user home directory."))?;
        let mut p = home;
        for part in rest.split(['/', '\\']).filter(|s| !s.is_empty()) {
            p.push(part);
        }
        return Ok(p);
    }
    Ok(PathBuf::from(trimmed))
}

fn ensure_os_fs_enabled(db: &Database) -> AppResult<()> {
    if !load_integration_settings(db).os_fs_access_enabled {
        return Err(AppError::validation(
            "OS file system access is disabled in Settings -> Integrations.",
        ));
    }
    Ok(())
}

fn format_modified(meta: &Metadata) -> Option<String> {
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    let dt = DateTime::from_timestamp(dur.as_secs() as i64, 0)?;
    Some(dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string())
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(comp),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
        }
    }
    out
}

/// Prevents deleting `/`, Windows drive roots (`C:\`), critical OS directories, or user home.
pub fn is_protected_root_or_home(path: &Path) -> bool {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| normalize_lexical(path));
    if resolved.parent().is_none() {
        return true;
    }
    let s = resolved.to_string_lossy();
    let trimmed = s.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return true;
    }
    // Windows drive root (e.g. "C:" or "\\?\C:")
    let drive_part = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    if drive_part.len() == 2 && drive_part.as_bytes()[1] == b':' {
        return true;
    }

    let lower_slash = drive_part.replace('\\', "/").to_ascii_lowercase();
    // Protect critical top-level Unix OS directories
    if matches!(
        lower_slash.as_str(),
        "/bin"
            | "/sbin"
            | "/usr"
            | "/etc"
            | "/lib"
            | "/lib64"
            | "/boot"
            | "/var"
            | "/dev"
            | "/proc"
            | "/sys"
            | "/system"
            | "/library"
            | "/users"
            | "/home"
    ) {
        return true;
    }

    // Protect critical Windows system directories regardless of drive letter (<X>:/windows, etc.)
    if lower_slash.len() >= 3 && lower_slash.as_bytes()[1] == b':' && lower_slash.as_bytes()[2] == b'/' {
        let after_drive = &lower_slash[2..];
        if matches!(
            after_drive,
            "/windows" | "/program files" | "/program files (x86)" | "/users" | "/programdata"
        ) {
            return true;
        }
    }

    if let Some(home) = dirs::home_dir() {
        let home_resolved = std::fs::canonicalize(&home).unwrap_or_else(|_| normalize_lexical(&home));
        if resolved == home_resolved {
            return true;
        }
    }
    false
}

/// Opens a file or folder with the OS default handler (file manager, editor, viewer).
pub fn open_os_path(path: &Path) -> AppResult<()> {
    if !path.exists() {
        return Err(AppError::not_found(format!(
            "Path does not exist: {}",
            path.display()
        )));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let escaped = path.to_string_lossy().replace('\'', "''");
        let mut cmd = Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-Command",
            &format!("Start-Process -FilePath '{escaped}'"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000);
        cmd.spawn()
            .map_err(|e| AppError::io(format!("Failed to open '{}': {e}", path.display())))?;
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        Command::new("open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| AppError::io(format!("Failed to open '{}': {e}", path.display())))?;
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        use std::process::{Command, Stdio};
        Command::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| AppError::io(format!("Failed to open '{}': {e}", path.display())))?;
    }

    Ok(())
}

const MAX_COPY_FILES: u64 = 20_000;
const MAX_COPY_DEPTH: usize = 64;

fn canonicalize_or_ancestor(path: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return c;
    }
    let norm = normalize_lexical(path);
    let mut probe = norm.clone();
    let mut tail = Vec::new();
    while !probe.exists() {
        let Some(name) = probe.file_name() else {
            return norm;
        };
        tail.push(name.to_os_string());
        if !probe.pop() {
            return norm;
        }
    }
    let Ok(mut base) = std::fs::canonicalize(&probe) else {
        return norm;
    };
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    base
}

fn copy_dir_recursive(
    src: &Path,
    dst: &Path,
    files_copied: &mut u64,
    depth: usize,
) -> AppResult<()> {
    if depth > MAX_COPY_DEPTH {
        return Err(AppError::validation(
            "Directory copy exceeded maximum nesting depth (64).",
        ));
    }
    std::fs::create_dir_all(dst).map_err(|e| {
        AppError::io(format!(
            "Failed to create destination directory '{}': {e}",
            dst.display()
        ))
    })?;
    for entry in std::fs::read_dir(src)
        .map_err(|e| AppError::io(format!("Failed to read '{}': {e}", src.display())))?
    {
        let entry = entry.map_err(|e| AppError::io(e.to_string()))?;
        let ftype = entry.file_type().map_err(|e| AppError::io(e.to_string()))?;
        // Never follow symlinks when copying trees to avoid infinite loops and exfiltration.
        if ftype.is_symlink() {
            continue;
        }
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        if ftype.is_dir() {
            copy_dir_recursive(&child_src, &child_dst, files_copied, depth + 1)?;
        } else {
            if *files_copied >= MAX_COPY_FILES {
                return Err(AppError::validation(format!(
                    "Directory copy exceeded file limit ({MAX_COPY_FILES})."
                )));
            }
            std::fs::copy(&child_src, &child_dst).map_err(|e| {
                AppError::io(format!(
                    "Failed to copy '{}' to '{}': {e}",
                    child_src.display(),
                    child_dst.display()
                ))
            })?;
            *files_copied += 1;
        }
    }
    Ok(())
}

pub fn register_fs_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(OsListDirTool));
    registry.register(Arc::new(OsSearchFilesTool));
    registry.register(Arc::new(OsReadFileTool));
    registry.register(Arc::new(OsFileInfoTool));
    registry.register(Arc::new(OsWriteFileTool));
    registry.register(Arc::new(OsCreateDirTool));
    registry.register(Arc::new(OsMovePathTool));
    registry.register(Arc::new(OsCopyPathTool));
    registry.register(Arc::new(OsDeletePathTool));
    registry.register(Arc::new(OsOpenPathTool));
}

struct OsListDirTool;

#[async_trait]
impl AgentTool for OsListDirTool {
    fn name(&self) -> &'static str {
        "os_list_dir"
    }
    fn description(&self) -> &'static str {
        "List files and subdirectories in any directory on the OS file system (supports ~ home paths)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Directory path (defaults to ~ user home directory)" },
                "show_hidden": { "type": "boolean", "description": "Include dotfiles/hidden entries (default false)" },
                "limit": { "type": "integer", "description": "Max entries to return (default 100, max 500)" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("~")
            .to_string();
        let show_hidden = args
            .get("show_hidden")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(100)
            .clamp(1, 500) as usize;

        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let dir = expand_user_path(&raw_path)?;
            if !dir.is_dir() {
                return Err(AppError::not_found(format!(
                    "Directory does not exist: {}",
                    dir.display()
                )));
            }
            let mut entries = Vec::new();
            let rd = std::fs::read_dir(&dir)
                .map_err(|e| AppError::io(format!("Failed to read '{}': {e}", dir.display())))?;
            for entry_res in rd {
                let Ok(entry) = entry_res else { continue };
                let name = entry.file_name().to_string_lossy().to_string();
                if !show_hidden && name.starts_with('.') {
                    continue;
                }
                let p = entry.path();
                let meta = entry.metadata().ok();
                let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or_else(|| p.is_dir());
                let size_bytes = if is_dir {
                    0
                } else {
                    meta.as_ref().map(|m| m.len()).unwrap_or(0)
                };
                let modified_at = meta.as_ref().and_then(format_modified);
                entries.push(OsFileEntry {
                    name,
                    path: p.to_string_lossy().to_string(),
                    is_dir,
                    size_bytes,
                    modified_at,
                });
            }
            entries.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
            let total = entries.len();
            entries.truncate(limit);
            Ok::<_, AppError>(json!({
                "directory": dir.to_string_lossy(),
                "total_entries": total,
                "truncated": total > entries.len(),
                "entries": entries,
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsSearchFilesTool;

#[async_trait]
impl AgentTool for OsSearchFilesTool {
    fn name(&self) -> &'static str {
        "os_search_files"
    }
    fn description(&self) -> &'static str {
        "Search files and folders anywhere on the OS file system by filename substring and/or file extension."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["query"],
            "properties": {
                "query": { "type": "string", "description": "Case-insensitive filename substring (empty string matches all)" },
                "root": { "type": "string", "description": "Starting directory (default ~ home directory)" },
                "extension": { "type": "string", "description": "Optional file extension filter without dot, e.g. 'pdf' or 'rs'" },
                "max_depth": { "type": "integer", "description": "Max folder depth (default 5, max 10)" },
                "limit": { "type": "integer", "description": "Max matches to return (default 50, max 200)" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let root_raw = args
            .get("root")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("~")
            .to_string();
        let ext_filter = args
            .get("extension")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().trim_start_matches('.').to_lowercase())
            .filter(|s| !s.is_empty());
        let max_depth = args
            .get("max_depth")
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
            .clamp(1, 10) as usize;
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(50)
            .clamp(1, 200) as usize;

        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let root = expand_user_path(&root_raw)?;
            if !root.exists() {
                return Err(AppError::not_found(format!(
                    "Search root does not exist: {}",
                    root.display()
                )));
            }
            let root_str = root.to_string_lossy().to_string();
            let mut matches = Vec::new();
            let walker = WalkDir::new(&root)
                .max_depth(max_depth)
                .follow_links(false)
                .into_iter()
                .filter_entry(|e| {
                    if e.depth() == 0 {
                        return true;
                    }
                    let name = e.file_name().to_string_lossy();
                    if e.file_type().is_dir() {
                        if matches!(
                            name.as_ref(),
                            "node_modules" | ".git" | "target" | ".cache" | ".cargo" | "__pycache__"
                        ) && !root_str.contains(name.as_ref())
                        {
                            return false;
                        }
                        let p = e.path().to_string_lossy();
                        if p.starts_with("/proc") || p.starts_with("/sys") || p.starts_with("/dev") {
                            return false;
                        }
                    }
                    true
                });

            for entry in walker.flatten() {
                if entry.depth() == 0 {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let is_dir = entry.file_type().is_dir();
                if let Some(ref ext) = ext_filter {
                    let matches_ext = entry
                        .path()
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(ext));
                    if is_dir || !matches_ext {
                        continue;
                    }
                }
                if !query.is_empty() && !name.to_lowercase().contains(&query) {
                    continue;
                }
                let meta = entry.metadata().ok();
                let size_bytes = if is_dir {
                    0
                } else {
                    meta.as_ref().map(|m| m.len()).unwrap_or(0)
                };
                matches.push(OsFileEntry {
                    name,
                    path: entry.path().to_string_lossy().to_string(),
                    is_dir,
                    size_bytes,
                    modified_at: meta.as_ref().and_then(format_modified),
                });
                if matches.len() >= limit {
                    break;
                }
            }

            Ok::<_, AppError>(json!({
                "root": root_str,
                "count": matches.len(),
                "matches": matches,
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsReadFileTool;

#[async_trait]
impl AgentTool for OsReadFileTool {
    fn name(&self) -> &'static str {
        "os_read_file"
    }
    fn description(&self) -> &'static str {
        "Read text contents from any file on the OS file system, optionally sliced by 1-based line numbers."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string" },
                "start_line": { "type": "integer", "description": "Optional 1-based start line" },
                "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line" },
                "max_bytes": { "type": "integer", "description": "Max output bytes (default 65536, max 262144)" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let start_line = args
            .get("start_line")
            .and_then(|v| v.as_u64())
            .map(|n| n.max(1) as usize);
        let end_line = args
            .get("end_line")
            .and_then(|v| v.as_u64())
            .map(|n| n.max(1) as usize);
        let max_bytes = args
            .get("max_bytes")
            .and_then(|v| v.as_u64())
            .unwrap_or(65_536)
            .clamp(512, 262_144) as usize;

        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            use std::io::Read;
            ensure_os_fs_enabled(&db)?;
            let path = expand_user_path(&raw_path)?;
            if !path.is_file() {
                return Err(AppError::not_found(format!(
                    "File does not exist: {}",
                    path.display()
                )));
            }
            const MAX_RAW_READ_BYTES: usize = 2 * 1024 * 1024;
            let file = std::fs::File::open(&path)
                .map_err(|e| AppError::io(format!("Failed to open '{}': {e}", path.display())))?;
            let actual_size = file.metadata().map(|m| m.len()).unwrap_or(0);
            let mut raw = Vec::new();
            file.take((MAX_RAW_READ_BYTES + 1) as u64)
                .read_to_end(&mut raw)
                .map_err(|e| AppError::io(format!("Failed to read '{}': {e}", path.display())))?;
            let read_capped = raw.len() > MAX_RAW_READ_BYTES;
            if read_capped {
                raw.truncate(MAX_RAW_READ_BYTES);
            }
            let probe = &raw[..raw.len().min(4096)];
            if probe.contains(&0u8) {
                return Ok::<_, AppError>(json!({
                    "path": path.to_string_lossy(),
                    "binary": true,
                    "size_bytes": actual_size,
                    "message": "Binary file detected; text preview omitted."
                }));
            }
            let full_text = String::from_utf8_lossy(&raw);
            let lines: Vec<&str> = full_text.lines().collect();
            let total_lines = lines.len();
            let from_idx = start_line.map(|s| s.saturating_sub(1).min(total_lines)).unwrap_or(0);
            let to_idx = end_line.map(|e| e.min(total_lines)).unwrap_or(total_lines);
            let mut sliced = if from_idx < to_idx {
                lines[from_idx..to_idx].join("\n")
            } else {
                String::new()
            };
            let mut truncated = read_capped;
            if sliced.len() > max_bytes {
                let mut end = max_bytes;
                while !sliced.is_char_boundary(end) {
                    end -= 1;
                }
                sliced.truncate(end);
                truncated = true;
            }
            Ok(json!({
                "path": path.to_string_lossy(),
                "binary": false,
                "size_bytes": actual_size,
                "total_lines": total_lines,
                "start_line": from_idx + 1,
                "end_line": to_idx,
                "truncated": truncated,
                "content": sliced,
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsFileInfoTool;

#[async_trait]
impl AgentTool for OsFileInfoTool {
    fn name(&self) -> &'static str {
        "os_file_info"
    }
    fn description(&self) -> &'static str {
        "Get detailed metadata (existence, type, size, permissions, modified time, canonical path) for any OS path."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let path = expand_user_path(&raw_path)?;
            let exists = path.exists();
            if !exists {
                return Ok::<_, AppError>(json!({
                    "path": path.to_string_lossy(),
                    "exists": false
                }));
            }
            let sym_meta = std::fs::symlink_metadata(&path).ok();
            let meta = std::fs::metadata(&path)
                .map_err(|e| AppError::io(format!("Failed to stat '{}': {e}", path.display())))?;
            let canonical = std::fs::canonicalize(&path)
                .map(|p| p.to_string_lossy().to_string())
                .ok();
            Ok(json!({
                "path": path.to_string_lossy(),
                "canonical_path": canonical,
                "exists": true,
                "is_file": meta.is_file(),
                "is_dir": meta.is_dir(),
                "is_symlink": sym_meta.map(|m| m.file_type().is_symlink()).unwrap_or(false),
                "size_bytes": meta.len(),
                "readonly": meta.permissions().readonly(),
                "modified_at": format_modified(&meta),
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsWriteFileTool;

#[async_trait]
impl AgentTool for OsWriteFileTool {
    fn name(&self) -> &'static str {
        "os_write_file"
    }
    fn description(&self) -> &'static str {
        "Create, overwrite, or append text to any file on the OS file system."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path", "content"],
            "properties": {
                "path": { "type": "string" },
                "content": { "type": "string" },
                "append": { "type": "boolean", "description": "Append instead of overwriting (default false)" },
                "create_dirs": { "type": "boolean", "description": "Create missing parent directories (default true)" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let append = args.get("append").and_then(|v| v.as_bool()).unwrap_or(false);
        let bytes = args
            .get("content")
            .and_then(|v| v.as_str())
            .map(|s| s.len())
            .unwrap_or(0);
        if append {
            format!("Append {bytes} bytes to \"{path}\"")
        } else {
            format!("Write {bytes} bytes to \"{path}\"")
        }
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'content'"))?
            .to_string();
        let append = args.get("append").and_then(|v| v.as_bool()).unwrap_or(false);
        let create_dirs = args
            .get("create_dirs")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            ensure_os_fs_enabled(&db)?;
            let path = expand_user_path(&raw_path)?;
            if create_dirs {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        AppError::io(format!(
                            "Failed to create parent directory '{}': {e}",
                            parent.display()
                        ))
                    })?;
                }
            }
            if append {
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|e| {
                        AppError::io(format!("Failed to open '{}' for append: {e}", path.display()))
                    })?;
                f.write_all(content.as_bytes()).map_err(|e| {
                    AppError::io(format!("Failed to append to '{}': {e}", path.display()))
                })?;
            } else {
                std::fs::write(&path, content.as_bytes()).map_err(|e| {
                    AppError::io(format!("Failed to write '{}': {e}", path.display()))
                })?;
            }
            Ok::<_, AppError>(json!({
                "ok": true,
                "path": path.to_string_lossy(),
                "bytes_written": content.len(),
                "append": append,
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsCreateDirTool;

#[async_trait]
impl AgentTool for OsCreateDirTool {
    fn name(&self) -> &'static str {
        "os_create_dir"
    }
    fn description(&self) -> &'static str {
        "Create a directory (and missing parents) anywhere on the OS file system."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        format!("Create directory \"{path}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let path = expand_user_path(&raw_path)?;
            std::fs::create_dir_all(&path).map_err(|e| {
                AppError::io(format!("Failed to create directory '{}': {e}", path.display()))
            })?;
            Ok::<_, AppError>(json!({
                "ok": true,
                "path": path.to_string_lossy(),
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsMovePathTool;

#[async_trait]
impl AgentTool for OsMovePathTool {
    fn name(&self) -> &'static str {
        "os_move_path"
    }
    fn description(&self) -> &'static str {
        "Move or rename any file or folder on the OS file system."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["source", "destination"],
            "properties": {
                "source": { "type": "string" },
                "destination": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let src = args.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let dst = args.get("destination").and_then(|v| v.as_str()).unwrap_or("");
        format!("Move \"{src}\" -> \"{dst}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let src_raw = args
            .get("source")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'source'"))?
            .to_string();
        let dst_raw = args
            .get("destination")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'destination'"))?
            .to_string();
        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let src = expand_user_path(&src_raw)?;
            let dst = expand_user_path(&dst_raw)?;
            if !src.exists() {
                return Err(AppError::not_found(format!(
                    "Source path does not exist: {}",
                    src.display()
                )));
            }
            if is_protected_root_or_home(&src) {
                return Err(AppError::validation(
                    "Refusing to move filesystem root or home directory.",
                ));
            }
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    AppError::io(format!(
                        "Failed to create parent directory '{}': {e}",
                        parent.display()
                    ))
                })?;
            }
            std::fs::rename(&src, &dst).map_err(|e| {
                AppError::io(format!(
                    "Failed to move '{}' to '{}': {e}",
                    src.display(),
                    dst.display()
                ))
            })?;
            Ok::<_, AppError>(json!({
                "ok": true,
                "source": src.to_string_lossy(),
                "destination": dst.to_string_lossy(),
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsCopyPathTool;

#[async_trait]
impl AgentTool for OsCopyPathTool {
    fn name(&self) -> &'static str {
        "os_copy_path"
    }
    fn description(&self) -> &'static str {
        "Copy a file or recursively copy a folder on the OS file system."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["source", "destination"],
            "properties": {
                "source": { "type": "string" },
                "destination": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let src = args.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let dst = args.get("destination").and_then(|v| v.as_str()).unwrap_or("");
        format!("Copy \"{src}\" -> \"{dst}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let src_raw = args
            .get("source")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'source'"))?
            .to_string();
        let dst_raw = args
            .get("destination")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'destination'"))?
            .to_string();
        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let src = expand_user_path(&src_raw)?;
            let dst = expand_user_path(&dst_raw)?;
            if !src.exists() {
                return Err(AppError::not_found(format!(
                    "Source path does not exist: {}",
                    src.display()
                )));
            }
            if src.is_dir() {
                let canon_src = std::fs::canonicalize(&src).unwrap_or_else(|_| normalize_lexical(&src));
                let canon_dst = canonicalize_or_ancestor(&dst);
                if canon_dst.starts_with(&canon_src) {
                    return Err(AppError::validation(
                        "Cannot copy a directory into itself or a subdirectory.",
                    ));
                }
                let mut count = 0u64;
                copy_dir_recursive(&src, &dst, &mut count, 0)?;
                Ok::<_, AppError>(json!({
                    "ok": true,
                    "source": src.to_string_lossy(),
                    "destination": dst.to_string_lossy(),
                    "files_copied": count,
                }))
            } else {
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        AppError::io(format!(
                            "Failed to create parent directory '{}': {e}",
                            parent.display()
                        ))
                    })?;
                }
                let bytes = std::fs::copy(&src, &dst).map_err(|e| {
                    AppError::io(format!(
                        "Failed to copy '{}' to '{}': {e}",
                        src.display(),
                        dst.display()
                    ))
                })?;
                Ok(json!({
                    "ok": true,
                    "source": src.to_string_lossy(),
                    "destination": dst.to_string_lossy(),
                    "bytes_copied": bytes,
                }))
            }
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsDeletePathTool;

#[async_trait]
impl AgentTool for OsDeletePathTool {
    fn name(&self) -> &'static str {
        "os_delete_path"
    }
    fn description(&self) -> &'static str {
        "Delete a file or directory on the OS file system (always requires user approval)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string" },
                "recursive": { "type": "boolean", "description": "Required true to delete non-empty folders (default false)" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let recursive = args
            .get("recursive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if recursive {
            format!("Recursively delete \"{path}\"")
        } else {
            format!("Delete \"{path}\"")
        }
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let recursive = args
            .get("recursive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let path = expand_user_path(&raw_path)?;
            let sym_meta = std::fs::symlink_metadata(&path).map_err(|_| {
                AppError::not_found(format!("Path does not exist: {}", path.display()))
            })?;
            if is_protected_root_or_home(&path) {
                return Err(AppError::validation(
                    "Refusing to delete filesystem root, critical system directory, or home directory.",
                ));
            }
            if sym_meta.file_type().is_symlink() {
                // Remove only the symlink itself; never follow symlinks to wipe external targets.
                #[cfg(windows)]
                {
                    if path.is_dir() {
                        std::fs::remove_dir(&path).map_err(|e| {
                            AppError::io(format!(
                                "Failed to remove symlink '{}': {e}",
                                path.display()
                            ))
                        })?;
                    } else {
                        std::fs::remove_file(&path).map_err(|e| {
                            AppError::io(format!(
                                "Failed to remove symlink '{}': {e}",
                                path.display()
                            ))
                        })?;
                    }
                }
                #[cfg(not(windows))]
                {
                    std::fs::remove_file(&path).map_err(|e| {
                        AppError::io(format!(
                            "Failed to remove symlink '{}': {e}",
                            path.display()
                        ))
                    })?;
                }
            } else if sym_meta.is_dir() {
                if recursive {
                    std::fs::remove_dir_all(&path).map_err(|e| {
                        AppError::io(format!(
                            "Failed to delete directory '{}': {e}",
                            path.display()
                        ))
                    })?;
                } else {
                    std::fs::remove_dir(&path).map_err(|e| {
                        AppError::io(format!(
                            "Failed to remove directory '{}': {e} (pass recursive: true for non-empty directories)",
                            path.display()
                        ))
                    })?;
                }
            } else {
                std::fs::remove_file(&path).map_err(|e| {
                    AppError::io(format!("Failed to delete file '{}': {e}", path.display()))
                })?;
            }
            Ok::<_, AppError>(json!({
                "ok": true,
                "deleted": path.to_string_lossy(),
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct OsOpenPathTool;

#[async_trait]
impl AgentTool for OsOpenPathTool {
    fn name(&self) -> &'static str {
        "os_open_path"
    }
    fn description(&self) -> &'static str {
        "Open any file or folder using the OS default application or file manager."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        format!("Open \"{path}\" in default app")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let raw_path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let db = ctx.db.clone();
        let payload = tokio::task::spawn_blocking(move || {
            ensure_os_fs_enabled(&db)?;
            let path = expand_user_path(&raw_path)?;
            open_os_path(&path)?;
            Ok::<_, AppError>(json!({
                "ok": true,
                "opened": path.to_string_lossy(),
            }))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::integrations::{save_integration_settings, IntegrationSettings};
    use crate::secrets::InMemorySecretStore;
    use std::sync::Arc;

    fn test_ctx() -> (ToolContext, PathBuf) {
        let dir = std::env::temp_dir().join(format!("igris_osfs_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(&dir.join("test.db"), &InMemorySecretStore::new()).unwrap();
        let ctx = ToolContext {
            db,
            secrets: Arc::new(InMemorySecretStore::new()),
            workspace_dir: None,
        };
        (ctx, dir)
    }

    #[test]
    fn expand_user_path_expands_home() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_user_path("~").unwrap(), home);
        assert_eq!(
            expand_user_path("\"~/Documents/notes.txt\"").unwrap(),
            home.join("Documents").join("notes.txt")
        );
    }

    #[test]
    fn protects_root_and_home_from_deletion() {
        assert!(is_protected_root_or_home(Path::new("/")));
        assert!(is_protected_root_or_home(Path::new("/etc")));
        assert!(is_protected_root_or_home(Path::new("/usr")));
        if let Some(home) = dirs::home_dir() {
            assert!(is_protected_root_or_home(&home));
        }
        assert!(!is_protected_root_or_home(&std::env::temp_dir().join("safe_subdir")));
    }

    #[tokio::test]
    async fn blocks_copy_into_self_caps_large_reads_and_removes_symlinks_safely() {
        let (ctx, dir) = test_ctx();

        // 1. Copy directory into itself must be blocked
        let src_dir = dir.join("src_tree");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("a.txt"), "hello").unwrap();
        let self_err = OsCopyPathTool
            .execute(
                &ctx,
                json!({
                    "source": src_dir.to_string_lossy(),
                    "destination": src_dir.join("nested_copy").to_string_lossy()
                }),
            )
            .await
            .expect_err("copy into self must fail");
        assert!(self_err.message.contains("itself"));

        // 2. Reading a >2MB file is capped and marks truncated = true
        let big_file = dir.join("big.log");
        let chunk = "A".repeat(256 * 1024);
        let mut big = String::with_capacity(3 * 1024 * 1024);
        for _ in 0..10 {
            big.push_str(&chunk);
            big.push('\n');
        }
        std::fs::write(&big_file, &big).unwrap();
        let read_big = OsReadFileTool
            .execute(&ctx, json!({ "path": big_file.to_string_lossy() }))
            .await
            .expect("big read succeeds safely");
        let v: Value = serde_json::from_str(&read_big.content).unwrap();
        assert_eq!(v.get("truncated").and_then(|b| b.as_bool()), Some(true));
        assert!(v.get("size_bytes").and_then(|n| n.as_u64()).unwrap() > 2 * 1024 * 1024);

        // 3. Deleting a directory symlink removes only the symlink, preserving target contents
        #[cfg(unix)]
        {
            let victim_dir = dir.join("important_dir");
            std::fs::create_dir_all(&victim_dir).unwrap();
            let victim_file = victim_dir.join("keep.txt");
            std::fs::write(&victim_file, "important").unwrap();
            let link_path = dir.join("link_to_dir");
            std::os::unix::fs::symlink(&victim_dir, &link_path).unwrap();

            OsDeletePathTool
                .execute(&ctx, json!({ "path": link_path.to_string_lossy(), "recursive": true }))
                .await
                .expect("symlink delete");
            assert!(victim_file.is_file(), "target file must not be deleted");
            assert!(std::fs::symlink_metadata(&link_path).is_err());
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn os_fs_roundtrip_and_disabled_guard() {
        let (ctx, dir) = test_ctx();
        let file_path = dir.join("nested").join("hello.txt");
        let moved_path = dir.join("nested").join("renamed.txt");
        let copied_dir = dir.join("copied_nested");

        OsWriteFileTool
            .execute(
                &ctx,
                json!({ "path": file_path.to_string_lossy(), "content": "line1\nline2\n" }),
            )
            .await
            .expect("write");

        OsWriteFileTool
            .execute(
                &ctx,
                json!({ "path": file_path.to_string_lossy(), "content": "line3\n", "append": true }),
            )
            .await
            .expect("append");

        let read_out = OsReadFileTool
            .execute(
                &ctx,
                json!({ "path": file_path.to_string_lossy(), "start_line": 2, "end_line": 3 }),
            )
            .await
            .expect("read");
        assert!(read_out.content.contains("line2\\nline3"));

        let list_out = OsListDirTool
            .execute(&ctx, json!({ "path": dir.join("nested").to_string_lossy() }))
            .await
            .expect("list");
        assert!(list_out.content.contains("hello.txt"));

        let search_out = OsSearchFilesTool
            .execute(&ctx, json!({ "query": "hello", "root": dir.to_string_lossy() }))
            .await
            .expect("search");
        assert!(search_out.content.contains("hello.txt"));

        OsCopyPathTool
            .execute(
                &ctx,
                json!({
                    "source": dir.join("nested").to_string_lossy(),
                    "destination": copied_dir.to_string_lossy()
                }),
            )
            .await
            .expect("copy dir");
        assert!(copied_dir.join("hello.txt").is_file());

        OsMovePathTool
            .execute(
                &ctx,
                json!({
                    "source": file_path.to_string_lossy(),
                    "destination": moved_path.to_string_lossy()
                }),
            )
            .await
            .expect("move");
        assert!(moved_path.is_file());

        OsDeletePathTool
            .execute(&ctx, json!({ "path": copied_dir.to_string_lossy(), "recursive": true }))
            .await
            .expect("delete copied dir");
        assert!(!copied_dir.exists());

        // Disabling OS file system access in settings must block tools
        save_integration_settings(
            &ctx.db,
            &IntegrationSettings {
                os_fs_access_enabled: false,
                ..Default::default()
            },
        )
        .unwrap();
        let err = OsListDirTool
            .execute(&ctx, json!({ "path": dir.to_string_lossy() }))
            .await
            .expect_err("disabled must fail");
        assert!(err.message.contains("disabled"));

        let _ = std::fs::remove_dir_all(dir);
    }
}
