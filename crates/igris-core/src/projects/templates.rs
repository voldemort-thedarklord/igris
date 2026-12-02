use std::path::Path;

use chrono::Utc;
use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::projects::sandbox::resolve_sandboxed;

static TEMPLATES_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/templates");

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum ProjectTemplate {
    Html,
    ReactVite,
    ReactTs,
    Nextjs,
    VueVite,
    NodeTs,
    Python,
    PythonFastapi,
    Rust,
    Go,
    Java,
    Cpp,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectTemplateInfo {
    pub id: String,
    pub label: String,
    pub category: String,
    pub language: String,
    pub description: String,
    pub entry_file: String,
    pub supports_preview: bool,
    pub quick_commands: Vec<String>,
}

pub const ALL_PROJECT_TEMPLATES: &[ProjectTemplate] = &[
    ProjectTemplate::Html,
    ProjectTemplate::ReactVite,
    ProjectTemplate::ReactTs,
    ProjectTemplate::Nextjs,
    ProjectTemplate::VueVite,
    ProjectTemplate::NodeTs,
    ProjectTemplate::Python,
    ProjectTemplate::PythonFastapi,
    ProjectTemplate::Rust,
    ProjectTemplate::Go,
    ProjectTemplate::Java,
    ProjectTemplate::Cpp,
];

impl ProjectTemplate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::ReactVite => "react-vite",
            Self::ReactTs => "react-ts",
            Self::Nextjs => "nextjs",
            Self::VueVite => "vue-vite",
            Self::NodeTs => "node-ts",
            Self::Python => "python",
            Self::PythonFastapi => "python-fastapi",
            Self::Rust => "rust",
            Self::Go => "go",
            Self::Java => "java",
            Self::Cpp => "cpp",
        }
    }

    pub fn parse(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "html" | "plain" | "static" | "vanilla" => Ok(Self::Html),
            "react" | "react-vite" | "vite" | "jsx" => Ok(Self::ReactVite),
            "react-ts" | "react-typescript" | "tsx" => Ok(Self::ReactTs),
            "next" | "nextjs" | "next.js" => Ok(Self::Nextjs),
            "vue" | "vue3" | "vuejs" | "vue-vite" => Ok(Self::VueVite),
            "node" | "nodejs" | "node-ts" | "ts" | "typescript" | "express" => Ok(Self::NodeTs),
            "py" | "python" => Ok(Self::Python),
            "python-fastapi" | "fastapi" | "flask" | "python-api" => Ok(Self::PythonFastapi),
            "rust" | "rs" | "cargo" => Ok(Self::Rust),
            "go" | "golang" => Ok(Self::Go),
            "java" => Ok(Self::Java),
            "cpp" | "c++" => Ok(Self::Cpp),
            other => Err(AppError::validation(format!(
                "Unknown template '{other}'. Expected html, react-vite, react-ts, nextjs, vue-vite, node-ts, python, python-fastapi, rust, go, java, or cpp."
            ))),
        }
    }

    pub fn info(self) -> ProjectTemplateInfo {
        match self {
            Self::Html => ProjectTemplateInfo {
                id: "html".into(),
                label: "HTML / CSS / JS".into(),
                category: "web".into(),
                language: "HTML / JS".into(),
                description: "Zero-config interactive web app with instant live preview.".into(),
                entry_file: "index.html".into(),
                supports_preview: true,
                quick_commands: vec![],
            },
            Self::ReactVite => ProjectTemplateInfo {
                id: "react-vite".into(),
                label: "React + Vite".into(),
                category: "web".into(),
                language: "JavaScript / JSX".into(),
                description: "Modern React 19 SPA powered by Vite with fast HMR.".into(),
                entry_file: "src/App.jsx".into(),
                supports_preview: true,
                quick_commands: vec![
                    "npm install".into(),
                    "npm run dev".into(),
                    "npm run build".into(),
                ],
            },
            Self::ReactTs => ProjectTemplateInfo {
                id: "react-ts".into(),
                label: "React + TypeScript".into(),
                category: "web".into(),
                language: "TypeScript / TSX".into(),
                description: "Type-safe React 19 + Vite starter with strict tsconfig.".into(),
                entry_file: "src/App.tsx".into(),
                supports_preview: true,
                quick_commands: vec![
                    "npm install".into(),
                    "npm run dev".into(),
                    "npm run build".into(),
                ],
            },
            Self::Nextjs => ProjectTemplateInfo {
                id: "nextjs".into(),
                label: "Next.js App Router".into(),
                category: "fullstack".into(),
                language: "React / Next.js".into(),
                description: "Full-stack React framework with App Router and SSR.".into(),
                entry_file: "app/page.js".into(),
                supports_preview: true,
                quick_commands: vec![
                    "npm install".into(),
                    "npm run dev".into(),
                    "npm run build".into(),
                ],
            },
            Self::VueVite => ProjectTemplateInfo {
                id: "vue-vite".into(),
                label: "Vue 3 + Vite".into(),
                category: "web".into(),
                language: "Vue SFC".into(),
                description: "Vue 3 Composition API single-file component app.".into(),
                entry_file: "src/App.vue".into(),
                supports_preview: true,
                quick_commands: vec![
                    "npm install".into(),
                    "npm run dev".into(),
                    "npm run build".into(),
                ],
            },
            Self::NodeTs => ProjectTemplateInfo {
                id: "node-ts".into(),
                label: "Node.js + TypeScript".into(),
                category: "backend".into(),
                language: "TypeScript".into(),
                description: "HTTP server / backend starter in TypeScript.".into(),
                entry_file: "src/index.ts".into(),
                supports_preview: true,
                quick_commands: vec![
                    "npm install".into(),
                    "npm run build".into(),
                    "npm run start".into(),
                ],
            },
            Self::Python => ProjectTemplateInfo {
                id: "python".into(),
                label: "Python".into(),
                category: "general".into(),
                language: "Python 3".into(),
                description: "Clean Python 3 script, CLI, automation, or data app.".into(),
                entry_file: "main.py".into(),
                supports_preview: false,
                quick_commands: vec![
                    "python3 main.py".into(),
                    "pip install -r requirements.txt".into(),
                    "pytest".into(),
                ],
            },
            Self::PythonFastapi => ProjectTemplateInfo {
                id: "python-fastapi".into(),
                label: "Python FastAPI".into(),
                category: "backend".into(),
                language: "Python / FastAPI".into(),
                description: "Async Python REST API backend with Uvicorn hot reload.".into(),
                entry_file: "main.py".into(),
                supports_preview: true,
                quick_commands: vec![
                    "pip install -r requirements.txt".into(),
                    "uvicorn main:app --reload --port 8000".into(),
                ],
            },
            Self::Rust => ProjectTemplateInfo {
                id: "rust".into(),
                label: "Rust (Cargo)".into(),
                category: "systems".into(),
                language: "Rust".into(),
                description: "Memory-safe compiled systems/CLI project via Cargo.".into(),
                entry_file: "src/main.rs".into(),
                supports_preview: false,
                quick_commands: vec![
                    "cargo run".into(),
                    "cargo check".into(),
                    "cargo test".into(),
                ],
            },
            Self::Go => ProjectTemplateInfo {
                id: "go".into(),
                label: "Go Module".into(),
                category: "systems".into(),
                language: "Go".into(),
                description: "Fast compiled Go service or CLI with go.mod.".into(),
                entry_file: "main.go".into(),
                supports_preview: false,
                quick_commands: vec![
                    "go run .".into(),
                    "go build .".into(),
                    "go test ./...".into(),
                ],
            },
            Self::Java => ProjectTemplateInfo {
                id: "java".into(),
                label: "Java".into(),
                category: "general".into(),
                language: "Java".into(),
                description: "Standard Java application with javac compile & run.".into(),
                entry_file: "src/Main.java".into(),
                supports_preview: false,
                quick_commands: vec![
                    "javac -cp src src/Main.java".into(),
                    "java -cp src Main".into(),
                ],
            },
            Self::Cpp => ProjectTemplateInfo {
                id: "cpp".into(),
                label: "C++ 17".into(),
                category: "systems".into(),
                language: "C++".into(),
                description: "Modern C++17 project with g++ and CMakeLists.txt.".into(),
                entry_file: "src/main.cpp".into(),
                supports_preview: false,
                quick_commands: vec![
                    "g++ -std=c++17 src/main.cpp -o app".into(),
                    "./app".into(),
                ],
            },
        }
    }
}

pub fn all_project_templates() -> Vec<ProjectTemplateInfo> {
    ALL_PROJECT_TEMPLATES.iter().map(|t| t.info()).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub template: String,
    pub rel_path: String,
    #[ts(type = "number")]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectFileEntry {
    pub path: String,
    pub is_dir: bool,
    #[ts(type = "number")]
    pub size: u64,
}

pub fn slugify_project_name(name: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "igris-project".to_string()
    } else {
        trimmed
    }
}

fn copy_dir_recursive(dir: &Dir<'_>, dest_root: &Path, strip_prefix: &Path) -> AppResult<()> {
    for file in dir.files() {
        let rel = file.path().strip_prefix(strip_prefix).unwrap_or(file.path());
        let rel_str = rel.to_string_lossy();
        let target = resolve_sandboxed(dest_root, &rel_str)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, file.contents())?;
    }
    for sub in dir.dirs() {
        copy_dir_recursive(sub, dest_root, strip_prefix)?;
    }
    Ok(())
}

pub fn create_project_from_template(
    db: &Database,
    workspace_root: &Path,
    name: &str,
    template: ProjectTemplate,
) -> AppResult<ProjectRecord> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err(AppError::validation("Project name cannot be empty."));
    }
    std::fs::create_dir_all(workspace_root)?;

    let base_slug = slugify_project_name(clean_name);
    let mut rel_path = base_slug.clone();
    let mut idx = 2usize;
    while workspace_root.join(&rel_path).exists() {
        rel_path = format!("{base_slug}-{idx}");
        idx += 1;
    }

    let project_root = resolve_sandboxed(workspace_root, &rel_path)?;
    std::fs::create_dir_all(&project_root)?;

    let tmpl_name = template.as_str();
    let tmpl_dir = TEMPLATES_DIR
        .get_dir(tmpl_name)
        .ok_or_else(|| AppError::internal(format!("Embedded template '{tmpl_name}' missing.")))?;
    copy_dir_recursive(tmpl_dir, &project_root, Path::new(tmpl_name))?;

    let rec = ProjectRecord {
        id: uuid::Uuid::new_v4().to_string(),
        name: clean_name.to_string(),
        template: tmpl_name.to_string(),
        rel_path,
        created_at: Utc::now().timestamp(),
    };

    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO projects (id, name, template, rel_path, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![rec.id, rec.name, rec.template, rec.rel_path, rec.created_at],
        )?;
        Ok(())
    })?;

    Ok(rec)
}

pub fn list_projects(db: &Database) -> AppResult<Vec<ProjectRecord>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, template, rel_path, created_at FROM projects ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ProjectRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                template: r.get(2)?,
                rel_path: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    })
}

pub fn find_project(db: &Database, id_or_name: &str) -> AppResult<ProjectRecord> {
    let key = id_or_name.trim();
    list_projects(db)?
        .into_iter()
        .find(|p| p.id == key || p.rel_path == key || p.name.eq_ignore_ascii_case(key))
        .ok_or_else(|| AppError::not_found(format!("Project '{id_or_name}' not found.")))
}

pub fn delete_project_record(db: &Database, id: &str) -> AppResult<()> {
    db.with_conn(|conn| {
        conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![id])?;
        Ok(())
    })
}

pub fn list_project_files(workspace_root: &Path, project_rel: &str) -> AppResult<Vec<ProjectFileEntry>> {
    let proj_dir = resolve_sandboxed(workspace_root, project_rel)?;
    let mut entries = Vec::new();
    collect_files(&proj_dir, &proj_dir, &mut entries)?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn collect_files(base: &Path, dir: &Path, out: &mut Vec<ProjectFileEntry>) -> AppResult<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            "node_modules"
                | ".next"
                | "dist"
                | ".git"
                | "target"
                | "__pycache__"
                | ".venv"
                | "venv"
                | "build"
                | "out"
                | ".pytest_cache"
        ) {
            continue;
        }
        let path = entry.path();
        let meta = entry.metadata()?;
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if meta.is_dir() {
            out.push(ProjectFileEntry {
                path: rel,
                is_dir: true,
                size: 0,
            });
            collect_files(base, &path, out)?;
        } else {
            out.push(ProjectFileEntry {
                path: rel,
                is_dir: false,
                size: meta.len(),
            });
        }
    }
    Ok(())
}

pub fn read_project_file(
    workspace_root: &Path,
    project_rel: &str,
    file_rel: &str,
) -> AppResult<String> {
    let proj_dir = resolve_sandboxed(workspace_root, project_rel)?;
    let target = resolve_sandboxed(&proj_dir, file_rel)?;
    std::fs::read_to_string(&target).map_err(AppError::from)
}

pub fn write_project_file(
    workspace_root: &Path,
    project_rel: &str,
    file_rel: &str,
    content: &str,
) -> AppResult<()> {
    let proj_dir = resolve_sandboxed(workspace_root, project_rel)?;
    let target = resolve_sandboxed(&proj_dir, file_rel)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, content)?;
    Ok(())
}

pub fn delete_project_file(
    workspace_root: &Path,
    project_rel: &str,
    file_rel: &str,
) -> AppResult<()> {
    let trimmed = file_rel.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Err(AppError::validation("File path cannot be empty."));
    }
    let proj_dir = resolve_sandboxed(workspace_root, project_rel)?;
    let target = resolve_sandboxed(&proj_dir, trimmed)?;
    if target == proj_dir {
        return Err(AppError::validation("Cannot delete project root directory."));
    }
    if target.is_dir() {
        std::fs::remove_dir_all(&target)?;
    } else if target.exists() {
        std::fs::remove_file(&target)?;
    }
    Ok(())
}
