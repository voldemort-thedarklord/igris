use std::path::{Component, Path, PathBuf};

use crate::error::{AppError, AppResult, ErrorKind};

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    WINDOWS_RESERVED
        .iter()
        .any(|r| r.eq_ignore_ascii_case(stem))
}

/// Resolves a relative path `rel` strictly inside `root`.
/// Blocks empty paths, absolute/UNC/drive paths, `..` traversal, NUL bytes,
/// `:` (Alternate Data Streams), Windows reserved device names, and symlink escapes.
pub fn resolve_sandboxed(root: &Path, rel: &str) -> AppResult<PathBuf> {
    if rel.trim().is_empty() {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Relative path cannot be empty.",
        ));
    }
    if rel.contains('\0') {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Path contains NUL byte.",
        ));
    }
    if rel.contains(':') {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Drive letters and NTFS Alternate Data Streams (:) are not permitted.",
        ));
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Absolute or UNC paths are not permitted.",
        ));
    }

    let normalized = rel.replace('\\', "/");
    let rel_path = Path::new(&normalized);
    let mut clean_parts = Vec::new();

    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || is_windows_reserved_name(&s) {
                    return Err(AppError::new(
                        ErrorKind::PermissionDenied,
                        format!("Invalid or reserved path segment: '{s}'"),
                    ));
                }
                clean_parts.push(seg.to_os_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::new(
                    ErrorKind::PermissionDenied,
                    format!("Path traversal or non-relative component blocked: '{rel}'"),
                ));
            }
        }
    }

    if clean_parts.is_empty() {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Resolved path cannot point to the workspace root itself.",
        ));
    }

    std::fs::create_dir_all(root)?;
    let canon_root = std::fs::canonicalize(root)?;

    let mut candidate = canon_root.clone();
    for part in &clean_parts {
        candidate.push(part);
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    if !candidate.exists() {
                        return Err(AppError::new(
                            ErrorKind::PermissionDenied,
                            "Dangling symlink inside workspace sandbox blocked.",
                        ));
                    }
                    let canon_link = std::fs::canonicalize(&candidate)?;
                    if !canon_link.starts_with(&canon_root) {
                        return Err(AppError::new(
                            ErrorKind::PermissionDenied,
                            "Symlink escape outside workspace sandbox blocked.",
                        ));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Prefix does not exist yet; remaining segments will be created inside canon_root.
            }
            Err(e) => return Err(AppError::from(e)),
        }
    }

    // Verify canonical containment of the target (if it exists) or its nearest existing ancestor
    if candidate.exists() {
        let canon_target = std::fs::canonicalize(&candidate)?;
        if !canon_target.starts_with(&canon_root) {
            return Err(AppError::new(
                ErrorKind::PermissionDenied,
                "Symlink escape outside workspace sandbox blocked.",
            ));
        }
        return Ok(canon_target);
    }

    let mut probe = candidate.clone();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let canon_ancestor = std::fs::canonicalize(&probe)?;
    if !canon_ancestor.starts_with(&canon_root) {
        return Err(AppError::new(
            ErrorKind::PermissionDenied,
            "Symlink ancestor escape outside workspace sandbox blocked.",
        ));
    }

    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("igris_sandbox_{name}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn allows_valid_relative_paths() {
        let root = temp_root("ok");
        let res = resolve_sandboxed(&root, "src/components/App.jsx").unwrap();
        assert!(res.starts_with(std::fs::canonicalize(&root).unwrap()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn blocks_traversal_absolute_ads_and_reserved_names() {
        let root = temp_root("blocked");
        for bad in [
            "",
            ".",
            "..",
            "../secret.txt",
            "a/../../b",
            "/etc/passwd",
            "\\\\server\\share\\file",
            "C:\\Windows\\system32",
            "file.txt:stream",
            "CON",
            "sub/nul.txt",
            "COM1",
            "bad\0name",
        ] {
            let err = resolve_sandboxed(&root, bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::PermissionDenied, "expected block for {bad:?}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn blocks_symlink_escape() {
        let root = temp_root("symlink");
        let outside = temp_root("outside");
        let outside_file = outside.join("secret.txt");
        std::fs::write(&outside_file, "secret").unwrap();

        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        let err = resolve_sandboxed(&root, "escape/secret.txt").unwrap_err();
        assert_eq!(err.kind, ErrorKind::PermissionDenied);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[cfg(unix)]
    #[test]
    fn blocks_dangling_symlink_escape() {
        let root = temp_root("dangling");
        let outside = temp_root("dangling_out");
        let non_existent_target = outside.join("future_pwned.txt");

        std::os::unix::fs::symlink(&non_existent_target, root.join("dangling_link.txt")).unwrap();
        let err = resolve_sandboxed(&root, "dangling_link.txt").unwrap_err();
        assert_eq!(err.kind, ErrorKind::PermissionDenied);

        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(outside);
    }
}
