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
    create_project_from_template, delete_project_file, list_project_files, read_project_file,
    write_project_file, ProjectRecord, ProjectTemplate,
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

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectAiMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectAiEditResult {
    pub reply: String,
    pub written_files: Vec<String>,
    pub deleted_files: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectAiStreamEvent {
    pub project_id: String,
    pub kind: String,
    pub delta: Option<String>,
    pub file_path: Option<String>,
    pub message: Option<String>,
}

fn collapse_repeated_chars(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut prev: Option<char> = None;
    for ch in word.chars() {
        if ch.is_ascii_alphabetic() && prev == Some(ch) {
            continue;
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}

fn has_lang_token(haystack_lower: &str, aliases: &[&str]) -> bool {
    haystack_lower
        .split(|c: char| !c.is_alphanumeric() && c != '+' && c != '.')
        .map(|tok| tok.trim_matches('.'))
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            aliases.iter().any(|&alias| {
                if tok == alias {
                    return true;
                }
                if alias.len() >= 4 && !alias.contains('+') {
                    return collapse_repeated_chars(tok) == collapse_repeated_chars(alias);
                }
                false
            })
        })
}

/// Detects the best project template from a natural-language build prompt.
pub fn detect_template_from_prompt(prompt: &str) -> ProjectTemplate {
    let lower = prompt.to_ascii_lowercase();

    if lower.contains("nextjs")
        || lower.contains("next.js")
        || lower.contains("next js")
        || has_lang_token(&lower, &["nexjs"])
    {
        return ProjectTemplate::Nextjs;
    }

    let has_react = has_lang_token(&lower, &["react", "raect", "recat", "jsx"]);
    let has_ts = has_lang_token(&lower, &["typescript", "typescirpt", "ts", "tsx"]);
    if has_react && has_ts {
        return ProjectTemplate::ReactTs;
    }
    if has_react || has_lang_token(&lower, &["vite"]) {
        return ProjectTemplate::ReactVite;
    }
    if has_lang_token(&lower, &["vue", "vuejs", "vue.js"]) {
        return ProjectTemplate::VueVite;
    }
    if has_lang_token(&lower, &["fastapi", "flask"]) {
        return ProjectTemplate::PythonFastapi;
    }

    let has_python = has_lang_token(&lower, &["python", "pyhton", "pyton", "pythn", "py"]);
    let has_api_hint = has_lang_token(&lower, &["api", "web", "server", "backend", "rest"]);
    if has_python && has_api_hint {
        return ProjectTemplate::PythonFastapi;
    }
    if has_python {
        return ProjectTemplate::Python;
    }
    if has_lang_token(&lower, &["rust", "ruts", "cargo"]) {
        return ProjectTemplate::Rust;
    }
    if has_lang_token(&lower, &["golang", "golnag"])
        || lower.contains("in go")
        || lower.contains("with go")
        || lower.contains("using go")
        || lower.contains("go cli")
        || lower.contains("go api")
        || lower.contains("go server")
    {
        return ProjectTemplate::Go;
    }
    if has_lang_token(&lower, &["java", "jva"])
        && !has_lang_token(&lower, &["javascript", "javscript"])
    {
        return ProjectTemplate::Java;
    }
    if lower.contains("c++")
        || lower.contains("c plus plus")
        || has_lang_token(&lower, &["cpp"])
    {
        return ProjectTemplate::Cpp;
    }
    if has_lang_token(&lower, &["node", "nodejs", "node.js", "express"]) || has_ts {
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
        "me",
        "a",
        "an",
        "the",
        "new",
        "simple",
        "modern",
        "clean",
        "whole",
        "full",
        "complete",
        "working",
        "entire",
        "fully",
        "functional",
        "interactive",
        "build",
        "create",
        "make",
        "app",
        "application",
        "project",
        "website",
        "site",
        "web",
        "program",
        "script",
        "please",
        "in",
        "with",
        "using",
        "for",
        "on",
        "of",
        "and",
        "to",
        "react",
        "raect",
        "recat",
        "nextjs",
        "next.js",
        "nexjs",
        "vue",
        "vuejs",
        "vite",
        "node",
        "nodejs",
        "typescript",
        "typescirpt",
        "javascript",
        "javscript",
        "python",
        "pyhton",
        "pyton",
        "pythn",
        "fastapi",
        "flask",
        "rust",
        "ruts",
        "cargo",
        "go",
        "golang",
        "golnag",
        "java",
        "jaava",
        "jva",
        "cpp",
        "c++",
        "html",
        "css",
        "js",
        "ts",
        "tsx",
        "jsx",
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

fn strip_think_blocks(raw: &str) -> String {
    let mut current = raw.to_string();
    loop {
        let lower = current.to_ascii_lowercase();
        let Some(start) = lower.find("<think>") else {
            break;
        };
        let search_from = start + "<think>".len();
        let Some(rel_end) = lower[search_from..].find("</think>") else {
            break;
        };
        let end = search_from + rel_end + "</think>".len();
        current.replace_range(start..end, "\n");
    }
    current
}

fn is_known_source_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.contains('/') || matches!(lower.as_str(), "makefile" | "dockerfile") {
        return true;
    }
    const EXTS: &[&str] = &[
        ".java", ".py", ".js", ".jsx", ".ts", ".tsx", ".vue", ".html", ".htm", ".css", ".scss",
        ".rs", ".go", ".cpp", ".cc", ".cxx", ".c", ".h", ".hpp", ".json", ".toml", ".yaml",
        ".yml", ".txt", ".md", ".sh", ".sql",
    ];
    EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn strip_list_prefix(s: &str) -> &str {
    let trimmed = s.trim_start();
    if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
        return rest.trim_start();
    }
    let digits_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0 {
        let after = &trimmed[digits_len..];
        if let Some(rest) = after.strip_prefix('.').or_else(|| after.strip_prefix(')')) {
            return rest.trim_start();
        }
    }
    trimmed
}

fn extract_filename_hint(line: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() || t.starts_with("```") {
        return None;
    }
    let mut cleaned = t
        .trim_start_matches('#')
        .trim()
        .trim_start_matches("//")
        .trim_start_matches('-')
        .trim_start_matches("/*")
        .trim_start_matches("<!--")
        .trim_end_matches("-->")
        .trim_end_matches("*/")
        .trim_end_matches('-')
        .trim();
    cleaned = strip_list_prefix(cleaned);
    cleaned = cleaned.trim_matches('*').trim();

    for label in ["File:", "file:", "FILE:", "Path:", "path:", "PATH:", "Filename:", "filename:"] {
        if let Some(rest) = cleaned.strip_prefix(label) {
            cleaned = rest.trim();
            break;
        }
    }

    // Strip trailing parenthetical note like "(entry point)"
    let main_part = if let Some(idx) = cleaned.find(" (") {
        cleaned[..idx].trim()
    } else {
        cleaned
    };

    if main_part.split_whitespace().count() == 1 {
        if let Some(valid) = sanitize_rel_file_path(main_part) {
            return Some(valid);
        }
    }
    if let Some(bt_start) = main_part.find('`') {
        if let Some(bt_rel_end) = main_part[bt_start + 1..].find('`') {
            let candidate = &main_part[bt_start + 1..bt_start + 1 + bt_rel_end];
            if let Some(valid) = sanitize_rel_file_path(candidate) {
                return Some(valid);
            }
        }
    }
    for tok in main_part.split_whitespace() {
        if let Some(valid) = sanitize_rel_file_path(tok) {
            if is_known_source_file(&valid) {
                return Some(valid);
            }
        }
    }
    None
}

fn extract_first_line_path_comment(body_lines: &[&str]) -> Option<(String, usize)> {
    let (idx, first) = body_lines
        .iter()
        .enumerate()
        .find(|(_, l)| !l.trim().is_empty())?;
    let trimmed = first.trim();
    let is_comment = trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("<!--")
        || trimmed.starts_with("/*")
        || trimmed.starts_with("--");
    if !is_comment {
        return None;
    }
    let hint = extract_filename_hint(trimmed)?;
    is_known_source_file(&hint).then_some((hint, idx))
}

fn parse_file_start_marker(trimmed: &str) -> Option<String> {
    let upper = trimmed.to_ascii_uppercase();
    for (prefix, suffix) in [
        ("===FILE:", "==="),
        ("=== FILE:", "==="),
        ("---FILE:", "---"),
        ("--- FILE:", "---"),
    ] {
        if upper.starts_with(prefix) {
            let mut rest = trimmed[prefix.len()..].trim();
            if let Some(stripped) = rest.strip_suffix(suffix) {
                rest = stripped.trim();
            }
            return sanitize_rel_file_path(rest);
        }
    }
    None
}

fn is_file_end_marker(trimmed: &str) -> bool {
    let normalized: String = trimmed
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase();
    matches!(
        normalized.as_str(),
        "===END_FILE===" | "---END_FILE---" | "===ENDFILE==="
    )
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

fn extract_fence_lang(fence_line: &str) -> String {
    fence_line
        .trim()
        .trim_start_matches('`')
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn extract_java_public_class(body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        if let Some(pos) = trimmed.find("public class ") {
            let after = trimmed[pos + "public class ".len()..].trim_start();
            let ident: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
                .collect();
            if !ident.is_empty() {
                return Some(ident);
            }
        }
    }
    None
}

fn infer_path_for_untitled_block(
    lang: &str,
    body: &str,
    template: ProjectTemplate,
    existing_files: &[String],
) -> Option<String> {
    match template {
        ProjectTemplate::Java => {
            if lang.is_empty() || lang == "java" || body.contains("class ") {
                let class_name = extract_java_public_class(body).unwrap_or_else(|| "Main".into());
                return Some(format!("src/{class_name}.java"));
            }
            None
        }
        ProjectTemplate::Html => match lang {
            "html" | "htm" => Some("index.html".into()),
            "css" => Some("styles.css".into()),
            "js" | "javascript" => Some("app.js".into()),
            _ if body.contains("<html") || body.contains("<!DOCTYPE") => Some("index.html".into()),
            _ => None,
        },
        ProjectTemplate::ReactVite => match lang {
            "jsx" | "js" | "javascript" => Some("src/App.jsx".into()),
            "css" => Some(
                existing_files
                    .iter()
                    .find(|f| f.ends_with(".css"))
                    .cloned()
                    .unwrap_or_else(|| "src/index.css".into()),
            ),
            "html" => Some("index.html".into()),
            _ => None,
        },
        ProjectTemplate::ReactTs => match lang {
            "tsx" | "ts" | "typescript" => Some("src/App.tsx".into()),
            "css" => Some(
                existing_files
                    .iter()
                    .find(|f| f.ends_with(".css"))
                    .cloned()
                    .unwrap_or_else(|| "src/index.css".into()),
            ),
            "html" => Some("index.html".into()),
            _ => None,
        },
        ProjectTemplate::Nextjs => match lang {
            "jsx" | "js" | "javascript" | "tsx" | "ts" | "typescript" => Some("app/page.js".into()),
            "css" => Some("app/globals.css".into()),
            _ => None,
        },
        ProjectTemplate::VueVite => match lang {
            "vue" | "html" => Some("src/App.vue".into()),
            "css" => Some("src/style.css".into()),
            _ => None,
        },
        ProjectTemplate::NodeTs => match lang {
            "ts" | "typescript" | "js" | "javascript" => Some("src/index.ts".into()),
            "json" => Some("package.json".into()),
            _ => None,
        },
        ProjectTemplate::Python | ProjectTemplate::PythonFastapi => match lang {
            "py" | "python" => Some("main.py".into()),
            "txt" => Some("requirements.txt".into()),
            _ => None,
        },
        ProjectTemplate::Rust => match lang {
            "rs" | "rust" => Some("src/main.rs".into()),
            "toml" => Some("Cargo.toml".into()),
            _ => None,
        },
        ProjectTemplate::Go => match lang {
            "go" | "golang" => Some("main.go".into()),
            _ => None,
        },
        ProjectTemplate::Cpp => match lang {
            "cpp" | "c++" | "cc" | "cxx" => Some("src/main.cpp".into()),
            "h" | "hpp" => Some("src/app.hpp".into()),
            _ => None,
        },
    }
}

fn looks_like_raw_source(cleaned: &str, template: ProjectTemplate) -> bool {
    let trimmed = cleaned.trim();
    if trimmed.len() < 24 {
        return false;
    }
    match template {
        ProjectTemplate::Java => trimmed.contains("class ") && trimmed.contains('{'),
        ProjectTemplate::Html => {
            let lower = trimmed.to_ascii_lowercase();
            lower.contains("<!doctype html") || lower.contains("<html")
        }
        ProjectTemplate::ReactVite | ProjectTemplate::ReactTs | ProjectTemplate::Nextjs => {
            trimmed.contains("export default") || trimmed.contains("function App")
        }
        ProjectTemplate::VueVite => trimmed.contains("<template>") && trimmed.contains("<script"),
        ProjectTemplate::NodeTs => {
            trimmed.contains("import ") || trimmed.contains("createServer")
        }
        ProjectTemplate::Python | ProjectTemplate::PythonFastapi => {
            trimmed.contains("def ") || trimmed.contains("import ")
        }
        ProjectTemplate::Rust => trimmed.contains("fn main("),
        ProjectTemplate::Go => trimmed.contains("package main"),
        ProjectTemplate::Cpp => trimmed.contains("#include") && trimmed.contains("main("),
    }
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
    let stripped = strip_think_blocks(raw_output);
    let normalized = stripped.replace("\r\n", "\n");
    let mut results: Vec<(String, String)> = Vec::new();
    let mut index_by_path: HashMap<String, usize> = HashMap::new();

    // 1. Primary marker format: ===FILE: path=== ... ===END_FILE=== (plus relaxed spacing/dash variants)
    let mut current_path: Option<String> = None;
    let mut current_buf: Vec<&str> = Vec::new();
    let mut found_marker = false;

    for line in normalized.lines() {
        let trimmed = line.trim();
        if let Some(raw_p) = parse_file_start_marker(trimmed) {
            if let Some(prev_path) = current_path.take() {
                let body = strip_outer_markdown_fence(&current_buf.join("\n"));
                insert_parsed_file(&mut results, &mut index_by_path, prev_path, body);
            }
            current_buf.clear();
            current_path = Some(raw_p);
            found_marker = true;
            continue;
        }
        if is_file_end_marker(trimmed) {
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

    // 2. Fallback: Markdown fenced blocks with filename headings, fence metadata, or line-1 comment paths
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
            if path_opt.is_none() {
                if let Some((comment_path, skip_idx)) = extract_first_line_path_comment(&body_lines)
                {
                    path_opt = Some(comment_path);
                    body_lines.remove(skip_idx);
                }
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

fn normalize_path_for_template(raw_path: &str, template: ProjectTemplate) -> String {
    let entry = template.info().entry_file;
    if let Some((_, entry_base)) = entry.rsplit_once('/') {
        if !raw_path.contains('/') && raw_path.eq_ignore_ascii_case(entry_base) {
            return entry;
        }
    }
    if template == ProjectTemplate::Java
        && !raw_path.contains('/')
        && raw_path.to_ascii_lowercase().ends_with(".java")
    {
        return format!("src/{raw_path}");
    }
    raw_path.to_string()
}

/// Template-aware extraction that recovers untitled fenced/raw code blocks, normalizes scaffold paths,
/// and wires `src/Main.java` if Java code defines another main class.
pub fn parse_generated_files_for_template(
    raw_output: &str,
    template: ProjectTemplate,
    existing_files: &[String],
) -> Vec<(String, String)> {
    let initial = parse_generated_files(raw_output);
    let cleaned = strip_think_blocks(raw_output);
    let normalized = cleaned.replace("\r\n", "\n");

    let mut raw_results = initial;
    if raw_results.is_empty() {
        let mut index_by_path: HashMap<String, usize> = HashMap::new();
        let lines: Vec<&str> = normalized.lines().collect();
        let mut i = 0;
        let mut saw_fence = false;
        while i < lines.len() {
            let trimmed = lines[i].trim();
            if trimmed.starts_with("```") {
                saw_fence = true;
                let lang = extract_fence_lang(trimmed);
                let mut end = i + 1;
                let mut body_lines = Vec::new();
                while end < lines.len() && lines[end].trim() != "```" {
                    body_lines.push(lines[end]);
                    end += 1;
                }
                let body = body_lines.join("\n");
                if let Some(inferred) =
                    infer_path_for_untitled_block(&lang, &body, template, existing_files)
                {
                    insert_parsed_file(&mut raw_results, &mut index_by_path, inferred, body);
                }
                i = end + 1;
            } else {
                i += 1;
            }
        }
        if !saw_fence && looks_like_raw_source(&normalized, template) {
            let fallback_path = if template == ProjectTemplate::Java {
                let cls = extract_java_public_class(&normalized).unwrap_or_else(|| "Main".into());
                format!("src/{cls}.java")
            } else {
                template.info().entry_file
            };
            raw_results.push((fallback_path, normalized.trim().to_string()));
        }
    }

    let mut final_results: Vec<(String, String)> = Vec::new();
    let mut final_index: HashMap<String, usize> = HashMap::new();
    for (path, content) in raw_results {
        let norm_path = normalize_path_for_template(&path, template);
        insert_parsed_file(&mut final_results, &mut final_index, norm_path, content);
    }

    // If Java code defines `public class Calculator` with `static void main` and omitted `src/Main.java`,
    // generate a tiny launcher in `src/Main.java` so `javac -cp src src/Main.java && java -cp src Main` runs it.
    if template == ProjectTemplate::Java
        && !final_results
            .iter()
            .any(|(p, _)| p.eq_ignore_ascii_case("src/Main.java"))
    {
        let launcher_target = final_results.iter().find_map(|(path, content)| {
            let stem = path
                .strip_prefix("src/")
                .and_then(|s| s.strip_suffix(".java"))?;
            if stem.contains('/') || stem == "Main" {
                return None;
            }
            let has_package = content
                .lines()
                .any(|l| l.trim_start().starts_with("package "));
            if !has_package && content.contains("static void main") {
                Some(stem.to_string())
            } else {
                None
            }
        });
        if let Some(cls) = launcher_target {
            let main_wrapper = format!(
                "public class Main {{\n    public static void main(String[] args) {{\n        {cls}.main(args);\n    }}\n}}\n"
            );
            insert_parsed_file(
                &mut final_results,
                &mut final_index,
                "src/Main.java".to_string(),
                main_wrapper,
            );
        }
    }

    final_results
}

/// Returns true when at least one non-README generated file contains non-trivial code that differs from the starter template.
pub fn is_meaningful_generation(
    parsed: &[(String, String)],
    starter_contents: &HashMap<String, String>,
) -> bool {
    parsed.iter().any(|(path, content)| {
        let lower = path.to_ascii_lowercase();
        if lower == "readme.md" || lower.ends_with("/readme.md") {
            return false;
        }
        let trimmed = content.trim();
        if trimmed.len() < 16 || trimmed.contains("Hello from Igris") {
            return false;
        }
        starter_contents
            .get(path)
            .is_none_or(|starter| starter.trim() != trimmed)
    })
}

/// Scaffolds a project from the selected template, asks the active LLM to generate full source files
/// in one deterministic pass (with an automatic corrective retry if only starter/prose is returned),
/// writes them safely inside the project sandbox, and prepares preview/summary.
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
    let (existing_files, starter_contents, context_snippets) = tokio::task::spawn_blocking(move || {
        let entries = list_project_files(&ws_c2, &rel_c)?;
        let files: Vec<String> = entries
            .into_iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.path)
            .collect();
        let mut starter_map: HashMap<String, String> = HashMap::new();
        let mut snippets = String::new();
        let mut budget = 6000usize;
        for f in &files {
            if let Ok(contents) = read_project_file(&ws_c2, &rel_c, f) {
                starter_map.insert(f.clone(), contents.clone());
                if budget > 0 {
                    let take = contents.len().min(budget);
                    snippets.push_str(&format!(
                        "\n<starter_file path=\"{f}\">\n{}\n</starter_file>\n",
                        &contents[..take]
                    ));
                    budget = budget.saturating_sub(take);
                }
            }
        }
        Ok::<_, AppError>((files, starter_map, snippets))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;
    let file_list_str = existing_files.join(", ");

    if *cancel.borrow() {
        return Err(AppError::new(ErrorKind::Cancelled, "Project build cancelled."));
    }

    on_progress(ProjectBuildProgressEvent {
        stage: "generating".into(),
        message: format!("Generating {} application code...", info.label),
        project_id: Some(project.id.clone()),
        file_path: None,
    });

    let stack_guidance = match intent.template {
        ProjectTemplate::Java => {
            "- For Java: build a complete, runnable Java application using ONLY standard JDK libraries (use a rich javax.swing GUI with clean layout and full logic for desktop apps like calculators, editors, or games, or a rich interactive Scanner CLI when console mode is asked). Put `public class Main` in `src/Main.java` and keep any helper classes in `src/` with NO external Maven/Gradle dependencies.\n"
        }
        ProjectTemplate::Html => {
            "- For HTML/CSS/JS: generate complete, modern, visually polished, responsive `index.html`, `styles.css`, and `app.js` with full interactivity and zero placeholders.\n"
        }
        _ => "",
    };

    let sys_prompt = format!(
        "You are Igris Code Builder, an expert software engineer.\n\
         Target stack: {} ({})\n\
         Project name: {}\n\
         Existing scaffold files: {}\n\
         Primary entry file (MUST be overwritten with full working code): {}\n\n\
         Existing starter files:\n{}\n\n\
         Instructions:\n\
         - Build a COMPLETE, FULLY FUNCTIONAL, END-TO-END runnable application matching EVERY part of the user's request.\n\
         - Do NOT leave the starter template code (`Hello from Igris`), `TODO` comments, stubs, or simplified placeholders.\n\
         - Overwrite `{}` (and add helper files if helpful) with complete working source code.\n\
         {stack_guidance}\
         - Keep compatible with the starter build configuration unless adding clean dependencies.\n\
         - Output ONLY file blocks using this exact format (no prose before or after):\n\
         ===FILE: {}===\n\
         <complete runnable source code here>\n\
         ===END_FILE===",
        info.label,
        info.language,
        project.name,
        file_list_str,
        info.entry_file,
        context_snippets,
        info.entry_file,
        info.entry_file,
    );

    let user_prompt = format!("Build: {}", intent.prompt);
    let req = OllamaChatRequest {
        model: model_name.to_string(),
        messages: vec![
            OllamaChatMessage {
                role: "system".into(),
                content: sys_prompt.clone(),
                tool_calls: None,
                tool_name: None,
            },
            OllamaChatMessage {
                role: "user".into(),
                content: user_prompt.clone(),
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

    let mut parsed_files =
        parse_generated_files_for_template(&turn.content, intent.template, &existing_files);

    if !is_meaningful_generation(&parsed_files, &starter_contents) && !*cancel.borrow() {
        on_progress(ProjectBuildProgressEvent {
            stage: "generating".into(),
            message: "Refining complete source code...".into(),
            project_id: Some(project.id.clone()),
            file_path: None,
        });

        let corrective_prompt = format!(
            "Your previous response did not include complete runnable source files implementing `{}`.\n\
             You MUST overwrite `{}` with the FULL working application now—no commentary, no starter template text, no TODOs.\n\
             Use this exact format:\n\
             ===FILE: {}===\n\
             <complete runnable code>\n\
             ===END_FILE===",
            intent.prompt, info.entry_file, info.entry_file
        );
        let retry_req = OllamaChatRequest {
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
                    content: user_prompt,
                    tool_calls: None,
                    tool_name: None,
                },
                OllamaChatMessage {
                    role: "assistant".into(),
                    content: turn.content,
                    tool_calls: None,
                    tool_name: None,
                },
                OllamaChatMessage {
                    role: "user".into(),
                    content: corrective_prompt,
                    tool_calls: None,
                    tool_name: None,
                },
            ],
            tools: Vec::new(),
            stream: true,
            options: OllamaOptions { num_ctx: 8192 },
        };

        let retry_turn = model
            .chat_stream(&retry_req, &mut noop_tok, Some(cancel.clone()))
            .await?;
        let retry_parsed = parse_generated_files_for_template(
            &retry_turn.content,
            intent.template,
            &existing_files,
        );
        if is_meaningful_generation(&retry_parsed, &starter_contents)
            || (parsed_files.is_empty() && !retry_parsed.is_empty())
        {
            parsed_files = retry_parsed;
        }
    }

    on_progress(ProjectBuildProgressEvent {
        stage: "writing".into(),
        message: "Writing generated files into project workspace...".into(),
        project_id: Some(project.id.clone()),
        file_path: None,
    });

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
        format!(
            "⚠️ Only the starter template (`{}`) was scaffolded because active model `{}` did not output usable source files. Try switching to a stronger code model (such as `qwen2.5-coder:7b` or `qwen2.5:7b`) in Settings and re-running the build.",
            info.entry_file, model_name
        )
    } else {
        written_files
            .iter()
            .map(|f| format!("- `{f}`"))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut summary = if written_files.is_empty() {
        format!(
            "Scaffolded **{}** using **{}** (`{}`), but code generation returned no source files.\n\n{}",
            project.name, info.label, project.rel_path, files_note
        )
    } else {
        format!(
            "Built **{}** using **{}** (`{}`).\n\n### Files Generated\n{}",
            project.name, info.label, project.rel_path, files_note
        )
    };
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

/// Parses `===DELETE_FILE: relative/path===` directives from AI output.
pub fn parse_deleted_files(raw_output: &str) -> Vec<String> {
    let stripped = strip_think_blocks(raw_output);
    let mut out = Vec::new();
    for line in stripped.replace("\r\n", "\n").lines() {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        for prefix in ["===DELETE_FILE:", "=== DELETE_FILE:"] {
            if upper.starts_with(prefix) {
                let mut rest = trimmed[prefix.len()..].trim();
                if let Some(s) = rest.strip_suffix("===") {
                    rest = s.trim();
                }
                if let Some(valid) = sanitize_rel_file_path(rest) {
                    if !out.contains(&valid) {
                        out.push(valid);
                    }
                }
                break;
            }
        }
    }
    out
}

/// Strips `<think>` blocks, `===FILE:...===` code blocks, and `===DELETE_FILE:...===` lines
/// so the project AI sidebar shows a clean conversational explanation.
pub fn strip_file_blocks_for_reply(raw_output: &str) -> String {
    let stripped = strip_think_blocks(raw_output);
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_file_block = false;

    for line in stripped.replace("\r\n", "\n").lines() {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        if upper.starts_with("===DELETE_FILE:") || upper.starts_with("=== DELETE_FILE:") {
            continue;
        }
        if parse_file_start_marker(trimmed).is_some() {
            in_file_block = true;
            continue;
        }
        if is_file_end_marker(trimmed) {
            in_file_block = false;
            continue;
        }
        if !in_file_block {
            out_lines.push(line.to_string());
        }
    }

    let mut collapsed = Vec::with_capacity(out_lines.len());
    let mut prev_blank = false;
    for l in out_lines {
        let is_blank = l.trim().is_empty();
        if is_blank && prev_blank {
            continue;
        }
        prev_blank = is_blank;
        collapsed.push(l);
    }
    collapsed.join("\n").trim().to_string()
}

fn is_skipped_context_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if lower.contains("node_modules/")
        || lower.contains(".git/")
        || lower.contains("target/")
        || lower.ends_with(".class")
        || lower.ends_with(".jar")
        || lower.ends_with(".exe")
        || lower.ends_with(".dll")
        || lower.ends_with(".so")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".woff")
        || lower.ends_with(".woff2")
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "package-lock.json" | "cargo.lock" | "yarn.lock" | "pnpm-lock.yaml"
    )
}

fn active_file_matches_fence_lang(active_file: &str, lang: &str) -> bool {
    if lang.is_empty() {
        return true;
    }
    let lower = active_file.to_ascii_lowercase();
    match lang {
        "java" => lower.ends_with(".java"),
        "py" | "python" => lower.ends_with(".py"),
        "js" | "javascript" | "jsx" => lower.ends_with(".js") || lower.ends_with(".jsx"),
        "ts" | "typescript" | "tsx" => lower.ends_with(".ts") || lower.ends_with(".tsx"),
        "vue" => lower.ends_with(".vue"),
        "html" | "htm" => lower.ends_with(".html") || lower.ends_with(".htm"),
        "css" | "scss" => lower.ends_with(".css") || lower.ends_with(".scss"),
        "rs" | "rust" => lower.ends_with(".rs"),
        "go" | "golang" => lower.ends_with(".go"),
        "cpp" | "c++" | "c" | "h" | "hpp" => {
            lower.ends_with(".cpp")
                || lower.ends_with(".cc")
                || lower.ends_with(".c")
                || lower.ends_with(".h")
                || lower.ends_with(".hpp")
        }
        "json" => lower.ends_with(".json"),
        "toml" => lower.ends_with(".toml"),
        "md" | "markdown" => lower.ends_with(".md"),
        _ => false,
    }
}

/// Runs a project-scoped AI turn with full project & active-file context and directly applies edits/deletions inside the project sandbox.
#[allow(clippy::too_many_arguments)]
pub async fn run_project_ai_edit<F>(
    model: &dyn ChatModel,
    model_name: &str,
    workspace_dir: &Path,
    project: &ProjectRecord,
    instruction: &str,
    active_file: Option<&str>,
    history: &[ProjectAiMessage],
    cancel: watch::Receiver<bool>,
    mut on_event: F,
) -> AppResult<ProjectAiEditResult>
where
    F: FnMut(ProjectAiStreamEvent),
{
    if *cancel.borrow() {
        return Err(AppError::new(
            ErrorKind::Cancelled,
            "Project AI request cancelled.",
        ));
    }

    let template = ProjectTemplate::parse(&project.template).unwrap_or(ProjectTemplate::Html);
    let info = template.info();
    let active_clean = active_file.and_then(sanitize_rel_file_path);

    let ws_c = workspace_dir.to_path_buf();
    let rel_c = project.rel_path.clone();
    let active_for_read = active_clean.clone();
    let (existing_files, file_tree_str, context_xml) = tokio::task::spawn_blocking(move || {
        let entries = list_project_files(&ws_c, &rel_c)?;
        let files: Vec<String> = entries
            .into_iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.path)
            .collect();
        let tree_str = files.join("\n");

        let mut context = String::new();
        let mut budget = 14_000usize;
        let mut seen = HashSet::new();

        if let Some(ref af) = active_for_read {
            if let Ok(content) = read_project_file(&ws_c, &rel_c, af) {
                seen.insert(af.clone());
                let take = content.len().min(budget);
                context.push_str(&format!(
                    "<active_file path=\"{af}\">\n{}\n</active_file>\n",
                    &content[..take]
                ));
                budget = budget.saturating_sub(take);
            }
        }

        for f in &files {
            if budget == 0 {
                break;
            }
            if seen.contains(f) || is_skipped_context_file(f) {
                continue;
            }
            if let Ok(content) = read_project_file(&ws_c, &rel_c, f) {
                let cap = content.len().min(4_000).min(budget);
                context.push_str(&format!(
                    "<project_file path=\"{f}\">\n{}\n</project_file>\n",
                    &content[..cap]
                ));
                budget = budget.saturating_sub(cap);
            }
        }

        Ok::<_, AppError>((files, tree_str, context))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))??;

    if *cancel.borrow() {
        return Err(AppError::new(
            ErrorKind::Cancelled,
            "Project AI request cancelled.",
        ));
    }

    on_event(ProjectAiStreamEvent {
        project_id: project.id.clone(),
        kind: "status".into(),
        delta: None,
        file_path: None,
        message: Some("Reading project context & generating response...".into()),
    });

    let active_label = active_clean.as_deref().unwrap_or("none");
    let sys_prompt = format!(
        "You are Igris Project AI, a concise expert software engineer embedded inside Igris Projects Studio.\n\
         Project: {} (template: {} / {})\n\
         Primary entry file: {}\n\
         Currently open editor file: {}\n\n\
         Project files:\n{}\n\n\
         Project context:\n{}\n\n\
         Rules:\n\
         - When the user asks to edit, fix, add, update, refactor, or build features in this project:\n\
           1) Output a brief 1-3 sentence explanation of what you changed.\n\
           2) For EVERY modified or newly created file, output the COMPLETE file contents inside exact markers (never use `// ... existing code` or placeholders):\n\
              ===FILE: relative/path.ext===\n\
              <complete file contents>\n\
              ===END_FILE===\n\
           3) To delete a file, emit a single line: ===DELETE_FILE: relative/path.ext===\n\
         - When the user asks a pure question or explanation without requesting edits, answer concisely from the project context above without emitting any file markers.",
        project.name, info.label, info.language, info.entry_file, active_label, file_tree_str, context_xml
    );

    let mut messages = Vec::with_capacity(12);
    messages.push(OllamaChatMessage {
        role: "system".into(),
        content: sys_prompt,
        tool_calls: None,
        tool_name: None,
    });
    let hist_start = history.len().saturating_sub(10);
    for msg in &history[hist_start..] {
        let role = match msg.role.trim().to_ascii_lowercase().as_str() {
            "assistant" => "assistant",
            _ => "user",
        };
        if !msg.content.trim().is_empty() {
            messages.push(OllamaChatMessage {
                role: role.into(),
                content: msg.content.clone(),
                tool_calls: None,
                tool_name: None,
            });
        }
    }
    messages.push(OllamaChatMessage {
        role: "user".into(),
        content: instruction.trim().to_string(),
        tool_calls: None,
        tool_name: None,
    });

    let req = OllamaChatRequest {
        model: model_name.to_string(),
        messages,
        tools: Vec::new(),
        stream: true,
        options: OllamaOptions { num_ctx: 8192 },
    };

    let mut noop_tok = |_tok: String| {};
    let turn = model
        .chat_stream(&req, &mut noop_tok, Some(cancel.clone()))
        .await?;

    if *cancel.borrow() {
        return Err(AppError::new(
            ErrorKind::Cancelled,
            "Project AI request cancelled.",
        ));
    }

    // Parse file edits; if model returned a single untitled code block while editing an open file, target `active_clean`.
    let explicit_files = parse_generated_files(&turn.content);
    let mut parsed_files =
        parse_generated_files_for_template(&turn.content, template, &existing_files);
    if explicit_files.is_empty() {
        if let Some(ref af) = active_clean {
            let cleaned_raw = strip_think_blocks(&turn.content).replace("\r\n", "\n");
            let mut single_fence: Option<(String, String)> = None;
            let mut fence_count = 0usize;
            let lines: Vec<&str> = cleaned_raw.lines().collect();
            let mut i = 0;
            while i < lines.len() {
                let t = lines[i].trim();
                if t.starts_with("```") {
                    fence_count += 1;
                    let lang = extract_fence_lang(t);
                    let mut end = i + 1;
                    let mut body_lines = Vec::new();
                    while end < lines.len() && lines[end].trim() != "```" {
                        body_lines.push(lines[end]);
                        end += 1;
                    }
                    single_fence = Some((lang, body_lines.join("\n")));
                    i = end + 1;
                } else {
                    i += 1;
                }
            }
            if fence_count == 1 {
                if let Some((lang, body)) = single_fence {
                    let java_other_class = template == ProjectTemplate::Java
                        && extract_java_public_class(&body).is_some_and(|cls| {
                            !af.eq_ignore_ascii_case(&format!("src/{cls}.java"))
                        });
                    if active_file_matches_fence_lang(af, &lang) && !java_other_class {
                        parsed_files = vec![(af.clone(), body)];
                    }
                }
            }
        }
    }

    let deleted_candidates = parse_deleted_files(&turn.content);
    let mut written_files = Vec::new();
    let mut deleted_files = Vec::new();

    if !parsed_files.is_empty() || !deleted_candidates.is_empty() {
        on_event(ProjectAiStreamEvent {
            project_id: project.id.clone(),
            kind: "status".into(),
            delta: None,
            file_path: None,
            message: Some("Applying edits to project files...".into()),
        });
    }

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
            on_event(ProjectAiStreamEvent {
                project_id: project.id.clone(),
                kind: "file_written".into(),
                delta: None,
                file_path: Some(rel_file.clone()),
                message: Some(format!("Updated {rel_file}")),
            });
            written_files.push(rel_file);
        }
    }

    for del_file in deleted_candidates {
        if written_files.iter().any(|w| w == &del_file) {
            continue;
        }
        let ws_d = workspace_dir.to_path_buf();
        let proj_rel = project.rel_path.clone();
        let path_d = del_file.clone();
        let del_res = tokio::task::spawn_blocking(move || {
            delete_project_file(&ws_d, &proj_rel, &path_d)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;

        if del_res.is_ok() {
            on_event(ProjectAiStreamEvent {
                project_id: project.id.clone(),
                kind: "file_deleted".into(),
                delta: None,
                file_path: Some(del_file.clone()),
                message: Some(format!("Deleted {del_file}")),
            });
            deleted_files.push(del_file);
        }
    }

    let mut reply = strip_file_blocks_for_reply(&turn.content);
    let summary = if written_files.is_empty() && deleted_files.is_empty() {
        "Replied with project guidance.".to_string()
    } else {
        let mut parts = Vec::new();
        if !written_files.is_empty() {
            parts.push(format!(
                "Updated {} file{}: {}",
                written_files.len(),
                if written_files.len() == 1 { "" } else { "s" },
                written_files.join(", ")
            ));
        }
        if !deleted_files.is_empty() {
            parts.push(format!(
                "Deleted {} file{}: {}",
                deleted_files.len(),
                if deleted_files.len() == 1 { "" } else { "s" },
                deleted_files.join(", ")
            ));
        }
        parts.join(". ") + "."
    };

    if reply.is_empty() {
        reply = summary.clone();
    }

    on_event(ProjectAiStreamEvent {
        project_id: project.id.clone(),
        kind: "done".into(),
        delta: None,
        file_path: None,
        message: Some(summary.clone()),
    });

    Ok(ProjectAiEditResult {
        reply,
        written_files,
        deleted_files,
        summary,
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

    #[test]
    fn handles_language_typos_and_cleans_project_name() {
        let jaava = parse_build_command("Build a whole calculator app in jaava").unwrap();
        assert_eq!(jaava.template, ProjectTemplate::Java);
        assert_eq!(jaava.project_name, "Calculator");

        let pyhton = parse_build_command("build a task cli in pyhton").unwrap();
        assert_eq!(pyhton.template, ProjectTemplate::Python);

        let raect = parse_build_command("build a portfolio in raect").unwrap();
        assert_eq!(raect.template, ProjectTemplate::ReactVite);

        let ruust = parse_build_command("build a json parser in ruust").unwrap();
        assert_eq!(ruust.template, ProjectTemplate::Rust);

        let javscript = parse_build_command("build a game in javscript").unwrap();
        assert_ne!(javscript.template, ProjectTemplate::Java);
    }

    #[test]
    fn template_aware_parser_recovers_untitled_blocks_comments_and_java_entrypoint() {
        let untitled_java = r#"
Here is the calculator:
```java
import javax.swing.*;

public class Calculator {
    public static void main(String[] args) {
        System.out.println("Calculator ready");
    }
}
```
"#;
        let java_files = parse_generated_files_for_template(
            untitled_java,
            ProjectTemplate::Java,
            &["src/Main.java".to_string()],
        );
        assert_eq!(java_files.len(), 2);
        assert_eq!(java_files[0].0, "src/Calculator.java");
        assert_eq!(java_files[1].0, "src/Main.java");
        assert!(java_files[1].1.contains("Calculator.main(args);"));

        let web_blocks = r#"
```html
<!DOCTYPE html><html><body><div id="app"></div></body></html>
```
```css
body { margin: 0; }
```
```javascript
console.log("ok");
```
"#;
        let web_files =
            parse_generated_files_for_template(web_blocks, ProjectTemplate::Html, &[]);
        assert_eq!(
            web_files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(),
            vec!["index.html", "styles.css", "app.js"]
        );

        let mixed = r#"
<think>
Plan: create Main.java, Helper.java, Engine.java
</think>
### 1. Main.java
```java
public class Main { public static void main(String[] a) {} }
```

--- src/Helper.java ---
```java
public class Helper {}
```

```java
// src/Engine.java
public class Engine {}
```
"#;
        let mixed_files = parse_generated_files_for_template(
            mixed,
            ProjectTemplate::Java,
            &["src/Main.java".to_string()],
        );
        assert!(mixed_files.iter().any(|(p, _)| p == "src/Main.java"));
        assert!(mixed_files.iter().any(|(p, _)| p == "src/Helper.java"));
        assert!(mixed_files.iter().any(|(p, _)| p == "src/Engine.java"));
        assert!(!mixed_files
            .iter()
            .any(|(_, body)| body.contains("Plan: create")));
    }

    #[tokio::test]
    async fn pipeline_retries_when_first_turn_has_only_commentary_and_overwrites_starter() {
        use std::collections::VecDeque;
        use std::sync::Mutex;

        struct MultiTurnMockModel {
            replies: Mutex<VecDeque<String>>,
        }
        #[async_trait]
        impl ChatModel for MultiTurnMockModel {
            async fn chat_stream(
                &self,
                _request: &OllamaChatRequest,
                on_token: &mut (dyn FnMut(String) + Send),
                _cancel: Option<watch::Receiver<bool>>,
            ) -> AppResult<AssistantTurn> {
                let next = self
                    .replies
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_default();
                on_token(next.clone());
                Ok(AssistantTurn {
                    content: next,
                    tool_calls: Vec::new(),
                })
            }
        }

        let mut db_path = std::env::temp_dir();
        db_path.push(format!("igris_build_retry_{}.db", uuid::Uuid::new_v4()));
        let ws_dir = std::env::temp_dir().join(format!("igris_ws_retry_{}", uuid::Uuid::new_v4()));
        let secrets = Arc::new(InMemorySecretStore::new());
        let db = Database::open(&db_path, secrets.as_ref()).unwrap();

        let model = MultiTurnMockModel {
            replies: Mutex::new(VecDeque::from([
                "Sure! You can implement a calculator in Java using Swing.".to_string(),
                "```java\nimport javax.swing.*;\npublic class Calculator {\n    public static void main(String[] args) {\n        SwingUtilities.invokeLater(() -> System.out.println(\"Calc\"));\n    }\n}\n```".to_string(),
            ])),
        };
        let intent = parse_build_command("Build a whole calculator app in jaava").unwrap();
        let (_tx, rx) = watch::channel(false);

        let res = run_build_project_pipeline(
            &model,
            "qwen2.5:3b",
            &db,
            &ws_dir,
            &intent,
            None,
            rx,
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(res.project.template, "java");
        assert_eq!(res.project.name, "Calculator");
        assert!(res.written_files.contains(&"src/Calculator.java".to_string()));
        assert!(res.written_files.contains(&"src/Main.java".to_string()));

        let main_java = read_project_file(&ws_dir, &res.project.rel_path, "src/Main.java").unwrap();
        assert!(!main_java.contains("Hello from Igris"));
        assert!(main_java.contains("Calculator.main(args);"));

        let _ = std::fs::remove_dir_all(&ws_dir);
        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn parses_deleted_files_and_strips_file_blocks_for_reply() {
        let raw = r#"
<think>internal</think>
Added scientific mode and removed legacy helper.

===FILE: src/Main.java===
public class Main {}
===END_FILE===

===DELETE_FILE: src/OldHelper.java===
===DELETE_FILE: ../outside.txt===
"#;
        assert_eq!(parse_deleted_files(raw), vec!["src/OldHelper.java"]);
        let reply = strip_file_blocks_for_reply(raw);
        assert_eq!(reply, "Added scientific mode and removed legacy helper.");
    }

    #[tokio::test]
    async fn project_ai_edit_injects_context_applies_edits_and_preserves_files_on_qa() {
        use std::collections::VecDeque;
        use std::sync::Mutex;

        struct CapturingModel {
            replies: Mutex<VecDeque<String>>,
            seen_system: Mutex<Vec<String>>,
        }
        #[async_trait]
        impl ChatModel for CapturingModel {
            async fn chat_stream(
                &self,
                request: &OllamaChatRequest,
                on_token: &mut (dyn FnMut(String) + Send),
                _cancel: Option<watch::Receiver<bool>>,
            ) -> AppResult<AssistantTurn> {
                if let Some(sys) = request.messages.first() {
                    self.seen_system.lock().unwrap().push(sys.content.clone());
                }
                let next = self
                    .replies
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_default();
                on_token(next.clone());
                Ok(AssistantTurn {
                    content: next,
                    tool_calls: Vec::new(),
                })
            }
        }

        let mut db_path = std::env::temp_dir();
        db_path.push(format!("igris_ai_edit_{}.db", uuid::Uuid::new_v4()));
        let ws_dir = std::env::temp_dir().join(format!("igris_ws_ai_{}", uuid::Uuid::new_v4()));
        let secrets = Arc::new(InMemorySecretStore::new());
        let db = Database::open(&db_path, secrets.as_ref()).unwrap();

        let proj =
            create_project_from_template(&db, &ws_dir, "Calc", ProjectTemplate::Java).unwrap();
        write_project_file(&ws_dir, &proj.rel_path, "src/Helper.java", "class Helper {}\n")
            .unwrap();

        let model = CapturingModel {
            replies: Mutex::new(VecDeque::from([
                "Updated `src/Helper.java` with an add method.\n===FILE: src/Helper.java===\npublic class Helper {\n    public static int add(int a, int b) { return a + b; }\n}\n===END_FILE===".to_string(),
                "The helper class provides integer addition.".to_string(),
            ])),
            seen_system: Mutex::new(Vec::new()),
        };

        let (_tx, rx) = watch::channel(false);
        let edit_res = run_project_ai_edit(
            &model,
            "mock",
            &ws_dir,
            &proj,
            "Add an add method",
            Some("src/Helper.java"),
            &[],
            rx.clone(),
            |_| {},
        )
        .await
        .unwrap();

        assert_eq!(edit_res.written_files, vec!["src/Helper.java".to_string()]);
        assert_eq!(
            edit_res.reply,
            "Updated `src/Helper.java` with an add method."
        );
        let helper_disk = read_project_file(&ws_dir, &proj.rel_path, "src/Helper.java").unwrap();
        assert!(helper_disk.contains("return a + b;"));

        let sys_seen = model.seen_system.lock().unwrap()[0].clone();
        assert!(sys_seen.contains("<active_file path=\"src/Helper.java\">"));

        // Question-only turn must not modify files
        let qa_res = run_project_ai_edit(
            &model,
            "mock",
            &ws_dir,
            &proj,
            "What does Helper do?",
            Some("src/Helper.java"),
            &[ProjectAiMessage {
                role: "user".into(),
                content: "Add an add method".into(),
            }],
            rx,
            |_| {},
        )
        .await
        .unwrap();
        assert!(qa_res.written_files.is_empty());
        assert_eq!(qa_res.reply, "The helper class provides integer addition.");

        let _ = std::fs::remove_dir_all(&ws_dir);
        let _ = std::fs::remove_file(&db_path);
    }
}
