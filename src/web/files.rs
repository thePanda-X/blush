//! Read-only file browsing for blush web: a session's working directory as a
//! tree, its most recently changed files, and raw file contents (so images
//! the agent saves, like screenshots, can be looked at from a phone).
//!
//! Everything is confined to the session's directory.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};

/// Directories that are never interesting to browse and can be huge.
const SKIP: &[&str] = &[".git", "node_modules", "target", "__pycache__", ".venv", ".next"];
const MAX_LIST: usize = 5_000;
const MAX_WALK: usize = 60_000;
/// Largest file served raw.
pub const MAX_RAW: u64 = 64 << 20;

fn mtime_ms(md: &std::fs::Metadata) -> Option<u64> {
    md.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

/// `rel` (forward slashes, relative to `root`) as a real path inside `root`.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|_| "The session's folder isn't there anymore".to_string())?;
    let rel = rel.trim().trim_start_matches(['/', '\\']);
    let rel_path = Path::new(rel);
    if rel_path.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err("That path is outside the session's folder".into());
    }
    let full = root.join(rel_path).canonicalize().map_err(|_| format!("No such file: {rel}"))?;
    // Symlinks may still point elsewhere.
    if !full.starts_with(&root) {
        return Err("That path is outside the session's folder".into());
    }
    Ok(full)
}

/// One directory's entries: folders first, then files, by name.
pub fn list(root: &Path, rel: &str) -> Result<Value, String> {
    let dir = resolve(root, rel)?;
    if !dir.is_dir() {
        return Err("Not a folder".into());
    }
    let mut out: Vec<(bool, String, Value)> = Vec::new();
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("Can't read that folder: {e}"))?;
    let mut truncated = false;
    for e in rd.flatten() {
        if out.len() >= MAX_LIST {
            truncated = true;
            break;
        }
        let name = e.file_name().to_string_lossy().to_string();
        // Follows symlinks, so a linked folder lists as a folder.
        let Ok(md) = std::fs::metadata(e.path()) else { continue };
        let is_dir = md.is_dir();
        let v = json!({
            "name": name,
            "dir": is_dir,
            "size": if is_dir { Value::Null } else { json!(md.len()) },
            "mtime": mtime_ms(&md),
            "skip": is_dir && SKIP.contains(&name.as_str()),
        });
        out.push((is_dir, name.to_lowercase(), v));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Ok(json!({
        "path": rel.trim_matches(['/', '\\']),
        "entries": out.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>(),
        "truncated": truncated,
    }))
}

/// The `limit` most recently modified files under `root` (gitignored ones
/// included: that's often where screenshots and build output land).
pub fn recent(root: &Path, limit: usize) -> Result<Value, String> {
    let root = root.canonicalize().map_err(|_| "The session's folder isn't there anymore".to_string())?;
    let walker = ignore::WalkBuilder::new(&root)
        .standard_filters(false)
        .filter_entry(|e| !(e.file_type().is_some_and(|t| t.is_dir()) && SKIP.contains(&e.file_name().to_string_lossy().as_ref())))
        .build();
    let mut files: Vec<(u64, String, u64)> = Vec::new();
    for (seen, entry) in walker.flatten().enumerate() {
        if seen >= MAX_WALK {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Ok(md) = entry.metadata() else { continue };
        let Some(m) = mtime_ms(&md) else { continue };
        let Ok(rel) = entry.path().strip_prefix(&root) else { continue };
        files.push((m, rel.to_string_lossy().replace('\\', "/"), md.len()));
    }
    files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    files.truncate(limit);
    let files: Vec<Value> = files.into_iter().map(|(m, p, size)| json!({"path": p, "mtime": m, "size": size})).collect();
    Ok(json!({"files": files}))
}

/// The content type a raw file is served with. Only types a browser shows
/// inertly; anything else is plain text or a download.
pub fn mime(path: &Path) -> &'static str {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "text/plain; charset=utf-8",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_stays_inside() {
        let root = std::env::temp_dir().join(format!("blush-files-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a").join("x.txt"), "hi").unwrap();
        assert!(resolve(&root, "a/x.txt").is_ok());
        assert!(resolve(&root, "").is_ok());
        assert!(resolve(&root, "../").is_err());
        assert!(resolve(&root, "a/../../x").is_err());
        let l = list(&root, "a").unwrap();
        assert_eq!(l["entries"][0]["name"], "x.txt");
        let r = recent(&root, 10).unwrap();
        assert_eq!(r["files"][0]["path"], "a/x.txt");
        let _ = std::fs::remove_dir_all(&root);
    }
}
