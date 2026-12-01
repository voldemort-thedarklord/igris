use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::agent::tools::{AgentTool, ToolContext, ToolOutput, ToolRegistry};
use crate::error::{AppError, AppResult};
use crate::projects::commands::ProjectProcessManager;
use crate::projects::preview_server::StaticPreviewManager;
use crate::projects::sandbox::resolve_sandboxed;
use crate::projects::templates::{
    create_project_from_template, find_project, list_project_files, read_project_file,
    write_project_file, ProjectTemplate,
};

fn require_workspace(ctx: &ToolContext) -> AppResult<PathBuf> {
    ctx.workspace_dir
        .clone()
        .ok_or_else(|| AppError::validation("Projects workspace directory is not configured."))
}

pub fn register_project_tools(
    registry: &mut ToolRegistry,
    proc_mgr: Arc<ProjectProcessManager>,
    preview_mgr: Arc<StaticPreviewManager>,
) {
    registry.register(Arc::new(CreateProjectTool));
    registry.register(Arc::new(ListProjectFilesTool));
    registry.register(Arc::new(ReadProjectFileTool));
    registry.register(Arc::new(WriteProjectFileTool));
    registry.register(Arc::new(RunProjectCommandTool { proc_mgr }));
    registry.register(Arc::new(OpenPreviewTool { preview_mgr }));
}

struct CreateProjectTool;

#[async_trait]
impl AgentTool for CreateProjectTool {
    fn name(&self) -> &'static str {
        "create_project"
    }
    fn description(&self) -> &'static str {
        "Create a new project from an embedded multi-language template (html, react-vite, react-ts, nextjs, vue-vite, node-ts, python, python-fastapi, rust, go, java, cpp)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["name", "template"],
            "properties": {
                "name": { "type": "string" },
                "template": {
                    "type": "string",
                    "enum": ["html", "react-vite", "react-ts", "nextjs", "vue-vite", "node-ts", "python", "python-fastapi", "rust", "go", "java", "cpp"]
                }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let tmpl = args.get("template").and_then(|v| v.as_str()).unwrap_or("html");
        format!("Create {tmpl} project \"{name}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let ws = require_workspace(ctx)?;
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'name'"))?
            .to_string();
        let tmpl_raw = args
            .get("template")
            .and_then(|v| v.as_str())
            .unwrap_or("html");
        let template = ProjectTemplate::parse(tmpl_raw)?;
        let db = ctx.db.clone();
        let rec = tokio::task::spawn_blocking(move || {
            create_project_from_template(&db, &ws, &name, template)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&rec)?))
    }
}

struct ListProjectFilesTool;

#[async_trait]
impl AgentTool for ListProjectFilesTool {
    fn name(&self) -> &'static str {
        "list_files"
    }
    fn description(&self) -> &'static str {
        "List files inside a sandboxed Igris web project by project name or id."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["project"],
            "properties": {
                "project": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let ws = require_workspace(ctx)?;
        let proj_key = args
            .get("project")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'project'"))?
            .to_string();
        let db = ctx.db.clone();
        let files = tokio::task::spawn_blocking(move || {
            let proj = find_project(&db, &proj_key)?;
            list_project_files(&ws, &proj.rel_path)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&files)?))
    }
}

struct ReadProjectFileTool;

#[async_trait]
impl AgentTool for ReadProjectFileTool {
    fn name(&self) -> &'static str {
        "read_file"
    }
    fn description(&self) -> &'static str {
        "Read a file inside a sandboxed Igris web project."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["project", "path"],
            "properties": {
                "project": { "type": "string" },
                "path": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let ws = require_workspace(ctx)?;
        let proj_key = args
            .get("project")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'project'"))?
            .to_string();
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let db = ctx.db.clone();
        let content = tokio::task::spawn_blocking(move || {
            let proj = find_project(&db, &proj_key)?;
            read_project_file(&ws, &proj.rel_path, &path)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(content))
    }
}

struct WriteProjectFileTool;

#[async_trait]
impl AgentTool for WriteProjectFileTool {
    fn name(&self) -> &'static str {
        "write_file"
    }
    fn description(&self) -> &'static str {
        "Create or overwrite a file inside a sandboxed Igris web project."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["project", "path", "content"],
            "properties": {
                "project": { "type": "string" },
                "path": { "type": "string" },
                "content": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let proj = args.get("project").and_then(|v| v.as_str()).unwrap_or("");
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let bytes = args
            .get("content")
            .and_then(|v| v.as_str())
            .map(str::len)
            .unwrap_or(0);
        format!("Write {path} in project '{proj}' ({bytes} bytes)")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let ws = require_workspace(ctx)?;
        let proj_key = args
            .get("project")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'project'"))?
            .to_string();
        let path = args
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'path'"))?
            .to_string();
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'content'"))?
            .to_string();
        let db = ctx.db.clone();
        tokio::task::spawn_blocking(move || {
            let proj = find_project(&db, &proj_key)?;
            write_project_file(&ws, &proj.rel_path, &path, &content)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(json!({"written": true}).to_string()))
    }
}

struct RunProjectCommandTool {
    proc_mgr: Arc<ProjectProcessManager>,
}

#[async_trait]
impl AgentTool for RunProjectCommandTool {
    fn name(&self) -> &'static str {
        "run_command"
    }
    fn description(&self) -> &'static str {
        "Run an allow-listed command inside a sandboxed Igris project (npm install/run, node, python3, pip, pytest, uvicorn, cargo, go, javac/java, g++, ./app)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["project", "command"],
            "properties": {
                "project": { "type": "string" },
                "command": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::HighSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let proj = args.get("project").and_then(|v| v.as_str()).unwrap_or("");
        let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
        format!("Run `{cmd}` in project '{proj}'")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let ws = require_workspace(ctx)?;
        let proj_key = args
            .get("project")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'project'"))?
            .to_string();
        let command = args
            .get("command")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'command'"))?
            .to_string();
        let db = ctx.db.clone();
        let (proj, proj_dir) = tokio::task::spawn_blocking(move || {
            let proj = find_project(&db, &proj_key)?;
            let dir = resolve_sandboxed(&ws, &proj.rel_path)?;
            Ok::<_, AppError>((proj, dir))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let lines_c = lines.clone();
        let code = self
            .proc_mgr
            .run_allowlisted(&proj.id, &proj_dir, &command, move |ev| {
                if let Ok(mut g) = lines_c.lock() {
                    if g.len() < 80 {
                        g.push(ev.line);
                    }
                }
            })
            .await?;

        let output = lines.lock().map(|g| g.join("\n")).unwrap_or_default();
        Ok(ToolOutput::clean(
            json!({ "exit_code": code, "output": output }).to_string(),
        ))
    }
}

struct OpenPreviewTool {
    preview_mgr: Arc<StaticPreviewManager>,
}

#[async_trait]
impl AgentTool for OpenPreviewTool {
    fn name(&self) -> &'static str {
        "open_preview"
    }
    fn description(&self) -> &'static str {
        "Start or return the local preview URL for a static HTML project."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["project"],
            "properties": {
                "project": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let proj = args.get("project").and_then(|v| v.as_str()).unwrap_or("");
        format!("Open live preview for '{proj}'")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let ws = require_workspace(ctx)?;
        let proj_key = args
            .get("project")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'project'"))?
            .to_string();
        let db = ctx.db.clone();
        let (proj, proj_dir) = tokio::task::spawn_blocking(move || {
            let proj = find_project(&db, &proj_key)?;
            let dir = resolve_sandboxed(&ws, &proj.rel_path)?;
            Ok::<_, AppError>((proj, dir))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        let url = self.preview_mgr.start_or_get(&proj.id, proj_dir)?;
        Ok(ToolOutput::clean(json!({ "preview_url": url }).to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::approval::AlwaysApproveGate;
    use crate::agent::run_agent_turn;
    use crate::agent::tools::register_core_tools;
    use crate::chat_store::create_conversation;
    use crate::db::Database;
    use crate::ollama::client::OllamaClient;
    use crate::secrets::InMemorySecretStore;
    use tokio::sync::watch;

    #[tokio::test]
    #[ignore = "requires local Ollama with qwen2.5:3b or IGRIS_LIVE_MODEL"]
    async fn live_agent_creates_html_project() {
        let mut db_path = std::env::temp_dir();
        db_path.push(format!("igris_proj_live_{}.db", uuid::Uuid::new_v4()));
        let ws = std::env::temp_dir().join(format!("igris_ws_live_{}", uuid::Uuid::new_v4()));
        let secrets = Arc::new(InMemorySecretStore::new());
        let db = Database::open(&db_path, secrets.as_ref()).unwrap();
        let conv = create_conversation(&db, None).unwrap();

        let ctx = ToolContext {
            db: db.clone(),
            secrets,
            workspace_dir: Some(ws.clone()),
        };
        let mut reg = ToolRegistry::new();
        register_core_tools(&mut reg);
        let proc_mgr = Arc::new(ProjectProcessManager::new());
        let preview_mgr = Arc::new(StaticPreviewManager::new());
        register_project_tools(&mut reg, proc_mgr, preview_mgr);

        let model_name = std::env::var("IGRIS_LIVE_MODEL").unwrap_or_else(|_| "qwen2.5:3b".to_string());
        let client = OllamaClient::new(None);
        let gate = AlwaysApproveGate;
        let (_tx, rx) = watch::channel(false);

        run_agent_turn(
            &client,
            &model_name,
            &ctx,
            &reg,
            &gate,
            &conv.id,
            "Create an html project called hello using the create_project tool.",
            rx,
            |_| {},
        )
        .await
        .unwrap();

        let index_path = ws.join("hello").join("index.html");
        assert!(index_path.exists(), "expected {:?} to exist", index_path);

        let _ = std::fs::remove_dir_all(ws);
        let _ = std::fs::remove_file(db_path);
    }
}
