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
    Nextjs,
}

impl ProjectTemplate {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::ReactVite => "react-vite",
            Self::Nextjs => "nextjs",
        }
    }

    pub fn parse(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "html" | "plain" => Ok(Self::Html),
            "react" | "react-vite" | "vite" => Ok(Self::ReactVite),
            "next" | "nextjs" | "next.js" => Ok(Self::Nextjs),
            other => Err(AppError::validation(format!(
                "Unknown template '{other}'. Expected html, react-vite, or nextjs."
            ))),
        }
    }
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
        if name_str == "node_modules" || name_str == ".next" || name_str == "dist" || name_str == ".git" {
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
