//! The Git history of a requirement file (LLR-0068). Git is only read
//! (`git log`, `git show`, `git status`); not part of the qualified core.

use crate::{RequirementChangeDiff, diff};
use req_engine::adapter::MarkdownAdapter;
use req_engine::{ReqEngine, Requirement};
use serde::Serialize;
use std::path::Path;
use std::process::Command;

/// One change of a requirement file, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HistoryEntry {
    /// The commit; `None` for uncommitted changes (working copy).
    pub commit: Option<String>,
    pub date: String,
    pub author: String,
    pub subject: String,
    /// What this change did, compared with the version before.
    pub change: RequirementChangeDiff,
}

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// The requirement without content: the "before" of its first version.
fn blank(r: &Requirement) -> Requirement {
    let mut b = r.clone();
    b.title.clear();
    b.text.clear();
    b.parent = None;
    b.additional_parents.clear();
    b
}

fn change(old: Option<&Requirement>, new: Option<&Requirement>) -> RequirementChangeDiff {
    match (old, new) {
        (Some(o), Some(n)) => diff(o, n),
        (None, Some(n)) => diff(&blank(n), n),
        (Some(o), None) => diff(o, &blank(o)),
        (None, None) => RequirementChangeDiff {
            fields: Vec::new(),
            text: Vec::new(),
        },
    }
}

/// The history of the requirement in `file`, newest first, renames
/// followed; uncommitted changes on top as working copy. `None` outside a
/// Git repository or without Git (LLR-0068).
// REQ: LLR-0068
pub fn history(engine: &ReqEngine, file: &Path) -> Option<Vec<HistoryEntry>> {
    let dir = file.parent()?;
    let name = file.file_name()?.to_str()?;
    git(dir, &["rev-parse", "--is-inside-work-tree"])?;
    let adapter = MarkdownAdapter::with_kinds(engine.kinds().clone());
    let parse = |bytes: &[u8]| {
        adapter
            .parse_content(&String::from_utf8_lossy(bytes), None)
            .ok()
    };
    let log = git(
        dir,
        &[
            "log",
            "--follow",
            "--date=short",
            "--name-only",
            "--format=%x1e%H%x1f%ad%x1f%an%x1f%s",
            "--",
            name,
        ],
    )?;
    let log = String::from_utf8_lossy(&log);
    // (commit, date, author, subject, version)
    let mut commits = Vec::new();
    for record in log.split('\u{1e}').filter(|r| !r.trim().is_empty()) {
        let mut lines = record.lines();
        let head: Vec<&str> = lines.next().unwrap_or_default().split('\u{1f}').collect();
        let [hash, date, author, subject] = head[..] else {
            continue;
        };
        // The path at that commit, relative to the repository root.
        let path = lines
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or(name);
        let version = git(dir, &["show", &format!("{hash}:{path}")]).and_then(|b| parse(&b));
        commits.push((
            hash.to_string(),
            date.to_string(),
            author.to_string(),
            subject.to_string(),
            version,
        ));
    }
    let mut entries = Vec::new();
    let status = git(dir, &["status", "--porcelain", "--", name]).unwrap_or_default();
    if !status.is_empty() {
        let current = std::fs::read(file).ok().and_then(|b| parse(&b));
        entries.push(HistoryEntry {
            commit: None,
            date: String::new(),
            author: String::new(),
            subject: "Working copy".to_string(),
            change: change(commits.first().and_then(|c| c.4.as_ref()), current.as_ref()),
        });
    }
    for (i, (hash, date, author, subject, version)) in commits.iter().enumerate() {
        let before = commits.get(i + 1).and_then(|c| c.4.as_ref());
        entries.push(HistoryEntry {
            commit: Some(hash.clone()),
            date: date.clone(),
            author: author.clone(),
            subject: subject.clone(),
            change: change(before, version.as_ref()),
        });
    }
    Some(entries)
}
