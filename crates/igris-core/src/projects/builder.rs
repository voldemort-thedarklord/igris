use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use ts_rs::TS;

use crate::agent::r#loop::ChatModel;
use crate::db::Database;
use crate::error::{AppError, AppResult, ErrorKind};
use crate::ollama::types::{OllamaChatMessage, OllamaChatRequest, OllamaOptions};
use crate::projects::preview_server::StaticPreviewManager;
use crate::projects::templates::{
    create_project_from_template, list_project_files, read_project_file, write_project_file,
    ProjectRecord, ProjectTemplate,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildIntent {
    pub prompt: String,
    pub project_name: String,
    pub template: ProjectTemplate,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BuildProjectResult {
    pub project: ProjectRecord,
    pub written_files: Vec<String>,
    pub summary: String,
    pub next_command: Option<String>,
    pub preview_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectBuildProgressEvent {
    pub stage: String,
    pub message: String,
    pub project_id: Option<String>,
    pub file_path: Option<String>,
}

fn has_word(haystack_lower: &str, word: &str) -> bool {
    haystack_lower
        .split(|c: char| !c.is_alphanumeric() && c != '+' && c != '.')
        .any(|tok| tok == word)
}

/// Detects the best project template from a natural-language build prompt.
pub fn detect_template_from_prompt(prompt: &str) -> ProjectTemplate {
    let lower = prompt.to_ascii_lowercase();

    if lower.contains("nextjs") || lower.contains("next.js") || lower.contains("next js") {
        return ProjectTemplate::Nextjs;
    }

    let has_react = has_word(&lower, "react") || has_word(&lower, "jsx");
    let has_ts = has_word(&lower, "typescript") || has_word(&lower, "ts") || has_word(&lower, "tsx");
    if has_react && has_ts {
        return ProjectTemplate::ReactTs;
    }
    if has_react || has_word(&lower, "vite") {
        return ProjectTemplate::ReactVite;
    }
    if has_word(&lower, "vue") || has_word(&lower, "vuejs") || has_word(&lower, "vue.js") {
        return ProjectTemplate::VueVite;
    }
    if has_word(&lower, "fastapi") || has_word(&lower, "flask") {
        return ProjectTemplate::PythonFastapi;
    }

    let has_python = has_word(&lower, "python") || has_word(&lower, "py");
    let has_api_hint = has_word(&lower, "api")
        || has_word(&lower, "web")
        || has_word(&lower, "server")
        || has_word(&lower, "backend")
        || has_word(&lower, "rest");
    if has_python && has_api_hint {
        return ProjectTemplate::PythonFastapi;
    }
    if has_python {
        return ProjectTemplate::Python;
    }
    if has_word(&lower, "rust") || has_word(&lower, "cargo") {
        return ProjectTemplate::Rust;
    }
    if has_word(&lower, "golang")
        || lower.contains("in go")
        || lower.contains("with go")
        || lower.contains("using go")
        || lower.contains("go cli")
        || lower.contains("go api")
        || lower.contains("go server")
    {
        return ProjectTemplate::Go;
    }
    if has_word(&lower, "java") && !lower.contains("javascript") {
        return ProjectTemplate::Java;
    }
    if lower.contains("c++") || has_word(&lower, "cpp") {
        return ProjectTemplate::Cpp;
    }
    if has_word(&lower, "node")
        || has_word(&lower, "nodejs")
        || has_word(&lower, "node.js")
        || has_word(&lower, "express")
        || has_ts
    {
        return ProjectTemplate::NodeTs;
    }

    ProjectTemplate::Html
}

fn title_case_word(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
        None => String::new(),
    }
}

pub fn derive_project_name(prompt: &str) -> String {
    let filler: HashSet<&str> = [
        "me", "a", "an", "the", "new", "simple", "modern", "clean", "app", "application",
        "project", "website", "site", "web", "program", "script", "please", "in", "with", "using",
        "for", "on", "of", "and", "to", "react", "nextjs", "next.js", "vue", "vuejs", "vite",
        "node", "nodejs", "typescript", "javascript", "python", "fastapi", "flask", "rust",
        "cargo", "go", "golang", "java", "cpp", "c++", "html", "css", "js", "ts", "tsx", "jsx",
    ]
    .into_iter()
    .collect();

    let mut words = Vec::new();
    for raw_tok in prompt.split_whitespace() {
        let cleaned = raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
        if cleaned.is_empty() {
            continue;
        }
        let lower = cleaned.to_ascii_lowercase();
        if filler.contains(lower.as_str()) {
            continue;
        }
        words.push(title_case_word(cleaned));
        if words.len() >= 4 {
            break;
        }
    }

    if words.is_empty() {
        "Igris Project".to_string()
    } else {
        words.join(" ")
    }
}

/// Parses user prompts/commands starting with `build ` or `/build `.
pub fn parse_build_command(raw: &str) -> Option<BuildIntent> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("/build") {
        let after = &trimmed["/build".len()..];
        if !after.chars().next().is_some_and(|c| c.is_whitespace()) {
            return None;
        }
        after.trim()
    } else if lower.starts_with("build") {
        let after = &trimmed["build".len()..];
        if !after.chars().next().is_some_and(|c| c.is_whitespace()) {
            return None;
        }
        after.trim()
    } else {
        return None;
    };

    if rest.is_empty() {
        return None;
    }

    let template = detect_template_from_prompt(rest);
    let project_name = derive_project_name(rest);
    Some(BuildIntent {
        prompt: rest.to_string(),
        project_name,
        template,
    })
}

fn sanitize_rel_file_path(raw: &str) -> Option<String> {
    let mut s = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '*' | ':'))
        .replace('\\', "/");
    while let Some(stripped) = s.strip_prefix("./") {
        s = stripped.to_string();
    }
    let s = s.trim_start_matches('/').trim().to_string();
    if s.is_empty()
        || s.contains("..")
        || s.contains(':')
        || s.contains('\0')
        || s.ends_with('/')
    {
        return None;
    }
    let first_seg = s.split('/').next().unwrap_or("");
    if matches!(
        first_seg,
        "node_modules" | ".git" | "target" | ".next" | "__pycache__" | ".venv" | "venv"
    ) {
        return None;
    }
    if !s.contains('.') && !matches!(s.as_str(), "Makefile" | "Dockerfile") {
        return None;
    }
    Some(s)
}

fn strip_outer_markdown_fence(body: &str) -> String {
    let trimmed = body.trim();
    if !trimmed.starts_with("```") {
        return body.trim_matches('\r').trim_start_matches('\n').to_string();
    }
    let mut lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() >= 2 && lines[0].trim_start().starts_with("```") {
        lines.remove(0);
        if lines
            .last()
            .is_some_and(|last| last.trim() == "```")
        {
            lines.pop();
        }
        return lines.join("\n");
    }
    body.to_string()
}

fn extract_filename_hint(line: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() || t.starts_with("```") {
        return None;
    }
    let cleaned = t
        .trim_start_matches('#')
        .trim()
        .trim_start_matches("//")
        .trim_start_matches("--")
        .trim();
    let without_label = cleaned
        .strip_prefix("File:")
        .or_else(|| cleaned.strip_prefix("file:"))
        .or_else(|| cleaned.strip_prefix("FILE:"))
        .unwrap_or(cleaned)
        .trim();

    if without_label.split_whitespace().count() == 1 {
        return sanitize_rel_file_path(without_label);
    }
    // Check backticked path like `### `src/App.tsx``
    if let Some(bt_start) = without_label.find('`') {
        if let Some(bt_rel_end) = without_label[bt_start + 1..].find('`') {
            let candidate = &without_label[bt_start + 1..bt_start + 1 + bt_rel_end];
            if let Some(valid) = sanitize_rel_file_path(candidate) {
                return Some(valid);
            }
        }
    }
    None
}

fn extract_fence_path_attr(fence_line: &str) -> Option<String> {
    let rest = fence_line.trim().trim_start_matches('`').trim();
    for tok in rest.split_whitespace() {
        for prefix in ["path=", "file=", "filename="] {
            if let Some(val) = tok.strip_prefix(prefix) {
                if let Some(valid) = sanitize_rel_file_path(val) {
                    return Some(valid);
                }
            }
        }
        if (tok.contains('/') || tok.contains('.')) && !tok.contains('=') {
            if let Some(valid) = sanitize_rel_file_path(tok) {
                return Some(valid);
            }
        }
    }
    None
}

fn insert_parsed_file(
    results: &mut Vec<(String, String)>,
    index_by_path: &mut HashMap<String, usize>,
    path: String,
    content: String,
) {
    if let Some(&idx) = index_by_path.get(&path) {
        results[idx].1 = content;
    } else {
        index_by_path.insert(path.clone(), results.len());
        results.push((path, content));
    }
}

/// Extracts generated `(relative_path, content)` file pairs from LLM output.
pub fn parse_generated_files(raw_output: &str) -> Vec<(String, String)> {
    let normalized = raw_output.replace("\r\n", "\n");
    let mut results: Vec<(String, String)> = Vec::new();
    let mut index_by_path: HashMap<String, usize> = HashMap::new();

    // 1. Primary strict marker format: ===FILE: path=== ... ===END_FILE===
    let mut current_path: Option<String> = None;
    let mut current_buf: Vec<&str> = Vec::new();
    let mut found_marker = false;

    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("===FILE:") && trimmed.ends_with("===") {
            if let Some(prev_path) = current_path.take() {
                let body = strip_outer_markdown_fence(&current_buf.join("\n"));
                insert_parsed_file(&mut results, &mut index_by_path, prev_path, body);
            }
            current_buf.clear();
            let raw_p = trimmed
                .trim_start_matches("===FILE:")
                .trim_end_matches("===")
                .trim();
            current_path = sanitize_rel_file_path(raw_p);
            found_marker = true;
            continue;
        }
        if trimmed == "===END_FILE===" {
            if let Some(prev_path) = current_path.take() {
                let body = strip_outer_markdown_fence(&current_buf.join("\n"));
                insert_parsed_file(&mut results, &mut index_by_path, prev_path, body);
            }
            current_buf.clear();
            continue;
        }
        if current_path.is_some() {
            current_buf.push(line);
        }
    }
    if let Some(prev_path) = current_path.take() {
        let body = strip_outer_markdown_fence(&current_buf.join("\n"));
        insert_parsed_file(&mut results, &mut index_by_path, prev_path, body);
    }

    if found_marker && !results.is_empty() {
        return results;
    }

    // 2. Fallback: Markdown fenced blocks with filename headings or fence metadata
    let lines: Vec<&str> = normalized.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("```") {
            let mut path_opt = extract_fence_path_attr(trimmed);
            if path_opt.is_none() && i > 0 {
                path_opt = extract_filename_hint(lines[i - 1]);
            }
            if path_opt.is_none() && i > 1 && lines[i - 1].trim().is_empty() {
                path_opt = extract_filename_hint(lines[i - 2]);
            }

            let mut end = i + 1;
            let mut body_lines = Vec::new();
            while end < lines.len() && lines[end].trim() != "```" {
                body_lines.push(lines[end]);
                end += 1;
            }
            if let Some(valid_path) = path_opt {
                insert_parsed_file(
                    &mut results,
                    &mut index_by_path,
                    valid_path,
                    body_lines.join("\n"),
                );
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }

    results
}

/// Scaffolds a project from the selected template, asks the active LLM to generate full source files
/// in one deterministic pass, writes them safely inside the project sandbox, and prepares preview/summary.
pub async fn run_build_project_pipeline<F>(
    model: &dyn ChatModel,
    model_name: &str,
    db: &Database,
    workspace_dir: &Path,
    intent: &BuildIntent,
    preview_mgr: Option<&StaticPreviewManager>,
    cancel: watch::Receiver<bool>,
    mut on_progress: F,
) -> AppResult<BuildProjectResult>
where
    F: FnMut(ProjectBuildProgressEvent),
{
    if *cancel.borrow() {
        return Err(AppError::new(ErrorKind::Cancelled, "Project build cancelled."));
    }

    let info = intent.template.info();
    on_progress(ProjectBuildProgressEvent {
        stage: "scaffolding".into(),
        message: format!(
            "Scaffolding {} project \"{}\"...",
            info.label, intent.project_name
        ),
        project_id: None,
        file_path: None,
    });

    let db_c = db.clone();
    let ws_c = workspace_dir.to_path_buf();
    let name_c = intent.project_name.clone();
    let tmpl = intent.template;
    let project = tokio::task::spawn_blocking(move || {
        create_project_from_template(&db_c, &ws_c, &name_c, tmpl)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    // Collect existing starter file tree + key file snippets so the LLM keeps dependencies & entrypoints consistent.
    let ws_c2 = workspace_dir.to_path_buf();
    let rel_c = project.rel_path.clone();
    let (file_list_str, context_snippets) = tokio::task::spawn_blocking(move || {
        let entries = list_project_files(&ws_c2, &rel_c)?;
        let files: Vec<String> = entries
            .into_iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.path)
            .collect();
        let mut snippets = String::new();
        let mut budget = 6000usize;
        for f in &files {
            if budget == 0 {
                break;
            }
            if let Ok(contents) = read_project_file(&ws_c2, &rel_c, f) {
                let take = contents.len().min(budget);
                snippets.push_str(&format!("\n--- {} ---\n{}\n", f, &contents[..take]));
                budget = budget.saturating_sub(take);
            }
        }
        Ok::<_, AppError>((files.join(", "), snippets))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    if *cancel.borrow() {
        return Err(AppError::new(ErrorKind::Cancelled, "Project build cancelled."));
    }

    on_progress(ProjectBuildProgressEvent {
        stage: "generating".into(),
        message: format!("Generating {} application code...", info.label),
        project_id: Some(project.id.clone()),
        file_path: None,
    });

    let sys_prompt = format!(
        "You are Igris Code Builder, an expert software engineer.\n\
         Target stack: {} ({})\n\
         Project name: {}\n\
         Existing scaffold files: {}\n\
         Primary entry file: {}\n\n\
         Existing starter files:\n{}\n\n\
         Instructions:\n\
         - Build a complete, polished, self-contained, runnable project matching the user's request.\n\
         - Keep compatible with the starter build configuration unless adding clean dependencies.\n\
         - Output ONLY file blocks using this exact format (no commentary before or after, no markdown fences inside file blocks):\n\
         ===FILE: relative/path.ext===\n\
         <complete file contents>\n\
         ===END_FILE===",
        info.label, info.language, project.name, file_list_str, info.entry_file, context_snippets
    );

    let req = OllamaChatRequest {
        model: model_name.to_string(),
        messages: vec![
            OllamaChatMessage {
                role: "system".into(),
                content: sys_prompt,
                tool_calls: None,
                tool_name: None,
            },
            OllamaChatMessage {
                role: "user".into(),
                content: format!("Build: {}", intent.prompt),
                tool_calls: None,
                tool_name: None,
            },
        ],
        tools: Vec::new(),
        stream: true,
        options: OllamaOptions { num_ctx: 8192 },
    };

    let mut noop_tok = |_tok: String| {};
    let turn = model
        .chat_stream(&req, &mut noop_tok, Some(cancel.clone()))
        .await?;

    on_progress(ProjectBuildProgressEvent {
        stage: "writing".into(),
        message: "Writing generated files into project workspace...".into(),
        project_id: Some(project.id.clone()),
        file_path: None,
    });

    let parsed_files = parse_generated_files(&turn.content);
    let mut written_files = Vec::with_capacity(parsed_files.len());
    for (rel_file, content) in parsed_files {
        let ws_w = workspace_dir.to_path_buf();
        let proj_rel = project.rel_path.clone();
        let path_w = rel_file.clone();
        let write_res = tokio::task::spawn_blocking(move || {
            write_project_file(&ws_w, &proj_rel, &path_w, &content)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;

        if write_res.is_ok() {
            on_progress(ProjectBuildProgressEvent {
                stage: "writing".into(),
                message: format!("Wrote {rel_file}"),
                project_id: Some(project.id.clone()),
                file_path: Some(rel_file.clone()),
            });
            written_files.push(rel_file);
        }
    }

    let preview_url = if intent.template == ProjectTemplate::Html {
        if let Some(pm) = preview_mgr {
            let proj_dir = workspace_dir.join(&project.rel_path);
            pm.start_or_get(&project.id, proj_dir).ok()
        } else {
            None
        }
    } else {
        None
    };

    let next_command = info.quick_commands.first().cloned();
    let files_note = if written_files.is_empty() {
        format!("Scaffolded starter template files (`{}`).", info.entry_file)
    } else {
        written_files
            .iter()
            .map(|f| format!("- `{f}`"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut summary = format!(
        "Built **{}** using **{}** (`{}`).\n\n### Files Generated\n{}",
        project.name, info.label, project.rel_path, files_note
    );
    if let Some(ref url) = preview_url {
        summary.push_str(&format!("\n\nLive preview is ready at `{url}`."));
    } else if !info.quick_commands.is_empty() {
        let cmds = info
            .quick_commands
            .iter()
            .map(|c| format!("`{c}`"))
            .collect::<Vec<_>>()
            .join(" -> ");
        summary.push_str(&format!("\n\n### Next Steps\nOpen **Projects Studio** and run: {cmds}"));
    }

    on_progress(ProjectBuildProgressEvent {
        stage: "done".into(),
        message: format!("Built project \"{}\"", project.name),
        project_id: Some(project.id.clone()),
        file_path: None,
    });

    Ok(BuildProjectResult {
        project,
        written_files,
        summary,
        next_command,
        preview_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Arc;
    use crate::ollama::client::AssistantTurn;
    use crate::secrets::InMemorySecretStore;

    struct SingleTurnMockModel {
        reply: String,
    }

    #[async_trait]
    impl ChatModel for SingleTurnMockModel {
        async fn chat_stream(
            &self,
            _request: &OllamaChatRequest,
            on_token: &mut (dyn FnMut(String) + Send),
            _cancel: Option<watch::Receiver<bool>>,
        ) -> AppResult<AssistantTurn> {
            on_token(self.reply.clone());
            Ok(AssistantTurn {
                content: self.reply.clone(),
                tool_calls: Vec::new(),
            })
        }
    }

    #[test]
    fn parses_build_commands_across_all_languages_and_ignores_non_build() {
        assert!(parse_build_command("build").is_none());
        assert!(parse_build_command("building a house tomorrow").is_none());
        assert!(parse_build_command("what is the weather").is_none());

        let react = parse_build_command("build a portfolio website in react").unwrap();
        assert_eq!(react.template, ProjectTemplate::ReactVite);
        assert_eq!(react.project_name, "Portfolio");

        let react_ts = parse_build_command("/build todo dashboard in react with typescript").unwrap();
        assert_eq!(react_ts.template, ProjectTemplate::ReactTs);
        assert_eq!(react_ts.project_name, "Todo Dashboard");

        let next = parse_build_command("Build SaaS landing page with nextjs").unwrap();
        assert_eq!(next.template, ProjectTemplate::Nextjs);

        let vue = parse_build_command("build a kanban board using vue").unwrap();
        assert_eq!(vue.template, ProjectTemplate::VueVite);

        let py = parse_build_command("build a file organizer in python").unwrap();
        assert_eq!(py.template, ProjectTemplate::Python);

        let fastapi = parse_build_command("build a notes rest api with python fastapi").unwrap();
        assert_eq!(fastapi.template, ProjectTemplate::PythonFastapi);

        let rust = parse_build_command("build a markdown parser in rust").unwrap();
        assert_eq!(rust.template, ProjectTemplate::Rust);

        let go = parse_build_command("build a port scanner in go").unwrap();
        assert_eq!(go.template, ProjectTemplate::Go);

        let java = parse_build_command("build a banking simulator in java").unwrap();
        assert_eq!(java.template, ProjectTemplate::Java);

        let cpp = parse_build_command("build a pathfinder visualizer in c++").unwrap();
        assert_eq!(cpp.template, ProjectTemplate::Cpp);

        let js_html = parse_build_command("build a calculator in html and javascript").unwrap();
        assert_eq!(js_html.template, ProjectTemplate::Html);
    }

    #[test]
    fn parses_file_markers_and_markdown_fallback_blocks_and_blocks_traversal() {
        let strict = r#"
===FILE: src/App.jsx===
```jsx
export default function App() {
  return <h1>Hi</h1>;
}
```
===END_FILE===
===FILE: ../evil.txt===
hacked
===END_FILE===
===FILE: ./src/styles.css===
body { color: white; }
"#;
        let parsed = parse_generated_files(strict);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "src/App.jsx");
        assert!(parsed[0].1.contains("export default function App"));
        assert!(!parsed[0].1.contains("```"));
        assert_eq!(parsed[1].0, "src/styles.css");

        let md = r#"
### `main.py`
```python
print("hello")
```

**requirements.txt**
```
pytest
```
"#;
        let parsed_md = parse_generated_files(md);
        assert_eq!(parsed_md.len(), 2);
        assert_eq!(parsed_md[0].0, "main.py");
        assert_eq!(parsed_md[0].1, "print(\"hello\")");
        assert_eq!(parsed_md[1].0, "requirements.txt");
    }

    #[tokio::test]
    async fn pipeline_scaffolds_and_writes_generated_files_with_mock_model() {
        let mut db_path = std::env::temp_dir();
        db_path.push(format!("igris_build_{}.db", uuid::Uuid::new_v4()));
        let ws_dir = std::env::temp_dir().join(format!("igris_ws_{}", uuid::Uuid::new_v4()));
        let secrets = Arc::new(InMemorySecretStore::new());
        let db = Database::open(&db_path, secrets.as_ref()).unwrap();

        let model = SingleTurnMockModel {
            reply: "===FILE: main.py===\nprint('Generated CLI!')\n===END_FILE===".to_string(),
        };
        let intent = parse_build_command("build a greeting cli in python").unwrap();
        let (_tx, rx) = watch::channel(false);
        let mut stages = Vec::new();

        let res = run_build_project_pipeline(
            &model,
            "qwen2.5:3b",
            &db,
            &ws_dir,
            &intent,
            None,
            rx,
            |ev| stages.push(ev.stage),
        )
        .await
        .unwrap();

        assert_eq!(res.project.template, "python");
        assert_eq!(res.written_files, vec!["main.py".to_string()]);
        assert!(stages.contains(&"scaffolding".to_string()));
        assert!(stages.contains(&"generating".to_string()));
        assert!(stages.contains(&"writing".to_string()));
        assert!(stages.contains(&"done".to_string()));

        let content = read_project_file(&ws_dir, &res.project.rel_path, "main.py").unwrap();
        assert_eq!(content, "print('Generated CLI!')");

        let _ = std::fs::remove_dir_all(&ws_dir);
        let _ = std::fs::remove_file(&db_path);
    }
}
