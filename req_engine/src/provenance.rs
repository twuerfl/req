//! Provenance: which tool version wrote a requirement file (LLR-0013).
//!
//! Every requirement file the tool writes or changes carries `tool_version`
//! in its frontmatter. `req check-provenance` lists the files without it —
//! files that were created or rewritten outside the tool — as audit
//! evidence. Protecting decisions is not done here: the Git host enforces
//! review and the MCP interface only proposes (LLR-0048).

use crate::Result;
use std::fs;
use std::path::{Path, PathBuf};

/// A requirement file without tool provenance.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProvenanceViolation {
    /// Requirement ID.
    pub req_id: String,
    /// File path relative to the project root (`/`-separated).
    pub file: String,
    /// Why the file counts as a violation.
    pub reason: String,
}

/// `true` if the frontmatter of `content` has a `tool_version` entry.
// REQ: LLR-0013
pub fn has_tool_version(content: &str) -> bool {
    let mut lines = content.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return false;
    }
    lines
        .take_while(|l| l.trim_end() != "---")
        .any(|l| l.starts_with("tool_version:"))
}

/// Check the given requirement files (ID, path); paths in the result are
/// relative to `base`. Sorted by ID.
// REQ: LLR-0013
pub fn check_files(
    base: &Path,
    files: impl IntoIterator<Item = (String, PathBuf)>,
) -> Result<Vec<ProvenanceViolation>> {
    let mut violations = Vec::new();
    for (req_id, path) in files {
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let reason = match fs::read_to_string(&path) {
            Err(_) => "file cannot be read",
            Ok(content) if !has_tool_version(&content) => "missing tool_version",
            Ok(_) => continue,
        };
        violations.push(ProvenanceViolation {
            req_id,
            file: rel,
            reason: reason.to_string(),
        });
    }
    violations.sort_by(|a, b| a.req_id.cmp(&b.req_id));
    Ok(violations)
}
