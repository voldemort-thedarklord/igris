use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Local;
use serde_json::{json, Value};

use crate::agent::approval::ToolRisk;
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::memory::{save_memory, search_relevant_memories};
use crate::notes::{search_notes, write_note};
use crate::ollama::types::{OllamaToolDefinition, OllamaToolSchema};
use crate::secrets::SecretStore;

#[derive(Clone)]
pub struct ToolContext {
    pub db: Database,
    pub secrets: Arc<dyn SecretStore>,
    pub workspace_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub taints_turn: bool,
}

impl ToolOutput {
    pub fn clean(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            taints_turn: false,
        }
    }

    pub fn tainted(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            taints_turn: true,
        }
    }
}

#[async_trait]
pub trait AgentTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn parameters_schema(&self) -> Value;
    fn risk(&self) -> ToolRisk;

    fn summarize(&self, args: &Value) -> String {
        format!("Run {} with {}", self.name(), args)
    }

    /// Resolves or normalizes tool arguments before user approval (e.g. resolving contact names).
    async fn prepare_args(&self, _ctx: &ToolContext, args: Value) -> AppResult<Value> {
        Ok(args)
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput>;
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn AgentTool>>,
    order: Vec<String>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Arc<dyn AgentTool>) {
        let name = tool.name().to_string();
        if !self.tools.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.tools.insert(name, tool);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn AgentTool>> {
        self.tools.get(name).cloned()
    }

    pub fn known_tool_names(&self) -> HashSet<String> {
        self.tools.keys().cloned().collect()
    }

    pub fn definitions(&self) -> Vec<OllamaToolDefinition> {
        self.order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .map(|t| OllamaToolDefinition {
                kind: "function".to_string(),
                function: OllamaToolSchema {
                    name: t.name().to_string(),
                    description: t.description().to_string(),
                    parameters: t.parameters_schema(),
                },
            })
            .collect()
    }
}

pub fn register_core_tools(registry: &mut ToolRegistry) {
    registry.register(Arc::new(GetDateTimeTool));
    registry.register(Arc::new(SearchNotesTool));
    registry.register(Arc::new(WriteNoteTool));
    registry.register(Arc::new(SaveMemoryTool));
    registry.register(Arc::new(SearchMemoryTool));
}

struct GetDateTimeTool;

#[async_trait]
impl AgentTool for GetDateTimeTool {
    fn name(&self) -> &'static str {
        "get_datetime"
    }
    fn description(&self) -> &'static str {
        "Returns the current local date, time, weekday, and timezone offset."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }
    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> AppResult<ToolOutput> {
        let now = Local::now();
        let payload = json!({
            "local_iso": now.format("%Y-%m-%dT%H:%M:%S").to_string(),
            "date": now.format("%Y-%m-%d").to_string(),
            "time": now.format("%H:%M").to_string(),
            "weekday": now.format("%A").to_string(),
            "utc_offset": now.format("%:z").to_string(),
        });
        Ok(ToolOutput::clean(payload.to_string()))
    }
}

struct SearchNotesTool;

#[async_trait]
impl AgentTool for SearchNotesTool {
    fn name(&self) -> &'static str {
        "search_notes"
    }
    fn description(&self) -> &'static str {
        "Search or list saved user notes by keyword (empty query lists recent notes)."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Optional search keyword" }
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
            .to_string();
        let db = ctx.db.clone();
        let notes = tokio::task::spawn_blocking(move || search_notes(&db, &query))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&notes)?))
    }
}

struct WriteNoteTool;

#[async_trait]
impl AgentTool for WriteNoteTool {
    fn name(&self) -> &'static str {
        "write_note"
    }
    fn description(&self) -> &'static str {
        "Create or update a local note with a title and markdown/text body."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["title", "body"],
            "properties": {
                "title": { "type": "string" },
                "body": { "type": "string" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("(untitled)");
        format!("Save note \"{title}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'title' string"))?
            .to_string();
        let body = args
            .get("body")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'body' string"))?
            .to_string();
        let db = ctx.db.clone();
        let note = tokio::task::spawn_blocking(move || write_note(&db, &title, &body))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&note)?))
    }
}

struct SaveMemoryTool;

#[async_trait]
impl AgentTool for SaveMemoryTool {
    fn name(&self) -> &'static str {
        "save_memory"
    }
    fn description(&self) -> &'static str {
        "Save a durable fact or preference about the user to long-term memory."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["content"],
            "properties": {
                "content": { "type": "string", "description": "Concise user fact or preference" },
                "category": { "type": "string", "description": "Category such as preference, bio, work, project" }
            }
        })
    }
    fn risk(&self) -> ToolRisk {
        ToolRisk::LowSideEffect
    }
    fn summarize(&self, args: &Value) -> String {
        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
        format!("Remember: \"{content}\"")
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::validation("Missing 'content' string"))?
            .to_string();
        let category = args
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("general")
            .to_string();
        let db = ctx.db.clone();
        let mem = tokio::task::spawn_blocking(move || save_memory(&db, &content, &category))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&mem)?))
    }
}

struct SearchMemoryTool;

#[async_trait]
impl AgentTool for SearchMemoryTool {
    fn name(&self) -> &'static str {
        "search_memory"
    }
    fn description(&self) -> &'static str {
        "Search long-term user memories by keyword."
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["query"],
            "properties": {
                "query": { "type": "string" }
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
            .to_string();
        let db = ctx.db.clone();
        let hits = tokio::task::spawn_blocking(move || search_relevant_memories(&db, &query, 8))
            .await
            .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(ToolOutput::clean(serde_json::to_string(&hits)?))
    }
}
