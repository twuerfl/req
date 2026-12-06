//! Diff of requirement files against a Git reference (LLR-0042).
//!
//! The comparison itself ([`diff_requirements`]) is pure. Git is accessed only
//! through read-only, local `git` subcommands (`ls-tree`, `show`,
//! `diff --name-only`, `ls-files`); nothing here touches the network.

use crate::adapter::markdown::MarkdownAdapter;
use crate::error::{Error, Result};
use req_lib::{Requirement, RequirementStatus};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// A requirement whose status differs between the reference and the working tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusTransition {
    pub id: String,
    pub from: RequirementStatus,
    pub to: RequirementStatus,
}

/// A requirement that exists on only one side of the diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RequirementPresence {
    pub id: String,
    pub status: RequirementStatus,
}

/// Requirement changes between a Git reference and the working tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RequirementDiff {
    /// The reference the working tree was compared with.
    pub base_ref: String,
    /// Status changes, sorted by ID.
    pub status_transitions: Vec<StatusTransition>,
    /// Requirements that are new in the working tree, sorted by ID.
    pub added: Vec<RequirementPresence>,
    /// Requirements that were deleted, sorted by ID.
    pub removed: Vec<RequirementPresence>,
    /// Requirements approved at the reference whose title, text or parents changed.
    pub changed_approved: Vec<String>,
    /// Requirements that became `approved` (transition or added as approved).
    pub approvals: Vec<String>,
    /// Changed tracked or new untracked files with a source extension, sorted.
    pub source_files_changed: Vec<String>,
    /// Requirement files at the reference that could not be parsed, sorted.
    pub unreadable: Vec<String>,
}

impl RequirementDiff {
    /// `true` when the change set approves requirements and also changes source files.
    // REQ: LLR-0042
    pub fn approval_with_code(&self) -> bool {
        !self.approvals.is_empty() && !self.source_files_changed.is_empty()
    }

    /// `true` when there is no requirement change at all.
    pub fn is_empty(&self) -> bool {
        self.status_transitions.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.changed_approved.is_empty()
    }
}

/// Compare the requirements at a reference (`old`) with the working tree (`new`).
// REQ: LLR-0042
pub fn diff_requirements(old: &[Requirement], new: &[Requirement]) -> RequirementDiff {
    let old: BTreeMap<&str, &Requirement> = old.iter().map(|r| (r.id.as_str(), r)).collect();
    let new: BTreeMap<&str, &Requirement> = new.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut diff = RequirementDiff::default();

    for (id, before) in &old {
        let Some(after) = new.get(id) else {
            diff.removed.push(RequirementPresence {
                id: id.to_string(),
                status: before.status,
            });
            continue;
        };
        if before.status != after.status {
            diff.status_transitions.push(StatusTransition {
                id: id.to_string(),
                from: before.status,
                to: after.status,
            });
            if after.status == RequirementStatus::Approved {
                diff.approvals.push(id.to_string());
            }
        }
        if before.status == RequirementStatus::Approved && content_changed(before, after) {
            diff.changed_approved.push(id.to_string());
        }
    }
    for (id, after) in &new {
        if old.contains_key(id) {
            continue;
        }
        diff.added.push(RequirementPresence {
            id: id.to_string(),
            status: after.status,
        });
        if after.status == RequirementStatus::Approved {
            diff.approvals.push(id.to_string());
        }
    }
    diff.approvals.sort();
    diff
}

fn content_changed(before: &Requirement, after: &Requirement) -> bool {
    before.title.trim() != after.title.trim()
        || normalise(&before.text) != normalise(&after.text)
        || before.parents() != after.parents()
}

fn normalise(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

/// Reject references that `git` could read as an option.
// REQ: LLR-0042
pub fn validate_ref(git_ref: &str) -> Result<()> {
    if git_ref.is_empty() || git_ref.starts_with('-') || git_ref.contains('\0') {
        return Err(Error::Git(format!("invalid Git reference '{git_ref}'")));
    }
    Ok(())
}

/// Run a read-only `git` subcommand in `dir` and return its stdout.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| Error::Git(format!("cannot run git: {e}")))?;
    if !output.status.success() {
        return Err(Error::Git(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

fn split_nul(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

/// Read the requirement files below `req_dir` as they were at `git_ref`.
///
/// Returns the parsed requirements and the paths (relative to `req_dir`) of
/// Markdown files that could not be parsed.
// REQ: LLR-0042
pub fn requirements_at_ref(
    req_dir: &Path,
    git_ref: &str,
    adapter: &MarkdownAdapter,
) -> Result<(Vec<Requirement>, Vec<String>)> {
    validate_ref(git_ref)?;
    let commit = format!("{git_ref}^{{commit}}");
    git(req_dir, &["rev-parse", "--verify", "--quiet", &commit])
        .map_err(|_| Error::Git(format!("unknown Git reference '{git_ref}'")))?;
    let files = split_nul(&git(
        req_dir,
        &["ls-tree", "-r", "-z", "--name-only", git_ref, "--", "."],
    )?);

    let mut requirements = Vec::new();
    let mut unreadable = Vec::new();
    for file in files {
        let hidden = Path::new(&file)
            .file_name()
            .is_none_or(|n| n.to_string_lossy().starts_with('.'));
        let external = file.starts_with(&format!("{}/", crate::upstream::EXTERNAL_DIR));
        if !file.ends_with(".md") || hidden || external {
            continue;
        }
        let blob = git(req_dir, &["show", &format!("{git_ref}:./{file}")])?;
        match adapter.parse_content(&String::from_utf8_lossy(&blob), None) {
            Ok(req) => requirements.push(req),
            Err(_) => unreadable.push(file),
        }
    }
    unreadable.sort();
    Ok((requirements, unreadable))
}

/// Source files changed between `git_ref` and the working tree, plus new
/// untracked source files. Paths are relative to `base`, sorted and unique.
// REQ: LLR-0042
pub fn changed_source_files(base: &Path, git_ref: &str) -> Result<Vec<String>> {
    validate_ref(git_ref)?;
    let mut files = split_nul(&git(
        base,
        &["diff", "--name-only", "-z", "--relative", git_ref, "--"],
    )?);
    files.extend(split_nul(&git(
        base,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?));
    files.retain(|f| crate::scanner::CodeScanner::is_source_file(Path::new(f)));
    files.sort();
    files.dedup();
    Ok(files)
}
