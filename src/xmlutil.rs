use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::xml_dom::{Document, NodeId, XmlSyntaxError};

#[derive(Debug, Clone)]
pub struct ParseFailure {
    pub path: PathBuf,
    pub line: usize,
    pub message: String,
}

pub enum ReadXmlError {
    Syntax(XmlSyntaxError),
    Io(std::io::Error),
}

/// RimWorld compares packageIds case-insensitively and ignores _steam/_copy suffixes.
pub fn normalise_package_id(package_id: &str) -> String {
    let mut pid = package_id.trim().to_ascii_lowercase();
    for suffix in ["_steam", "_copy"] {
        if let Some(stripped) = pid.strip_suffix(suffix) {
            pid = stripped.to_string();
        }
    }
    pid
}

pub fn parse_file(path: &Path) -> Result<Document, ReadXmlError> {
    let bytes = fs::read(path).map_err(ReadXmlError::Io)?;
    Document::parse_bytes(&bytes).map_err(ReadXmlError::Syntax)
}

pub fn parse_failure(path: &Path, err: &XmlSyntaxError) -> ParseFailure {
    ParseFailure {
        path: path.to_path_buf(),
        line: err.line,
        message: err.message.clone(),
    }
}

fn split_ids(raw: &str) -> Vec<String> {
    raw.split(',')
        .filter(|part| !part.trim().is_empty())
        .map(normalise_package_id)
        .collect()
}

/// Drop nodes gated by MayRequire/MayRequireAnyOf on inactive packageIds.
/// Returns -1 if the root itself is gated out.
pub fn apply_may_require(doc: &mut Document, root: NodeId, active: &HashSet<String>) -> isize {
    let mut doomed: Vec<NodeId> = Vec::new();
    for el in doc.iter_elements(root) {
        if let Some(required) = doc.attr(el, "MayRequire") {
            let ids = split_ids(required);
            if !ids.iter().all(|pid| active.contains(pid)) {
                doomed.push(el);
                continue;
            }
        }
        if let Some(any_of) = doc.attr(el, "MayRequireAnyOf") {
            let ids = split_ids(any_of);
            if !ids.iter().any(|pid| active.contains(pid)) {
                doomed.push(el);
            }
        }
    }

    if doomed.contains(&root) {
        return -1;
    }

    let mut removed = 0isize;
    for el in doomed {
        if doc.remove_node(el) {
            removed += 1;
        }
    }
    removed
}

/// Child of `parent` named `name`, falling back to a case-insensitive scan.
pub fn find_path(parent: &Path, name: &str) -> Option<PathBuf> {
    let direct = parent.join(name);
    if direct.exists() {
        return Some(direct);
    }
    if !parent.is_dir() {
        return None;
    }
    let lowered = name.to_ascii_lowercase();
    let entries = fs::read_dir(parent).ok()?;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().to_ascii_lowercase() == lowered {
            return Some(entry.path());
        }
    }
    None
}

/// `path` written relative to `base` with forward slashes, or absolute if unrelated.
pub fn display_path(path: &Path, base: &Path) -> String {
    let target = path.strip_prefix(base).unwrap_or(path);
    target.to_string_lossy().replace('\\', "/")
}
