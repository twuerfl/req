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
    /// Decisions a person has to review (LLR-0048), sorted by kind and ID.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decision>,
}

/// What kind of decision a change represents (LLR-0048).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    /// A new requirement that is not `draft`.
    Added,
    /// A status transition.
    Status,
    /// A content change of an approved requirement.
    Changed,
    /// A re-confirmed parent link (`parent_hashes` changed).
    Confirmed,
    /// A removed requirement that was not `draft`.
    Removed,
    /// A new, changed or removed upstream baseline.
    Upstream,
    /// A new, changed or removed collected downstream bundle.
    Downstream,
    /// A change of `.req/config.toml`.
    Config,
}

impl DecisionKind {
    /// Label for text output.
    pub fn as_str(&self) -> &'static str {
        match self {
            DecisionKind::Added => "added",
            DecisionKind::Status => "status",
            DecisionKind::Changed => "changed",
            DecisionKind::Confirmed => "confirmed",
            DecisionKind::Removed => "removed",
            DecisionKind::Upstream => "upstream",
            DecisionKind::Downstream => "downstream",
            DecisionKind::Config => "config",
        }
    }
}

/// One decision in a change set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Decision {
    pub kind: DecisionKind,
    /// Requirement ID, upstream/downstream namespace or file.
    pub id: String,
    /// What was decided, for the reviewer.
    pub detail: String,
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
            && self.decisions.is_empty()
    }
}

/// The decisions among requirement changes (LLR-0048): non-draft additions,
/// status transitions, content changes of approved requirements,
/// re-confirmed parent links and removals of non-draft requirements.
// REQ: LLR-0048
pub fn requirement_decisions(old: &[Requirement], new: &[Requirement]) -> Vec<Decision> {
    let old: BTreeMap<&str, &Requirement> = old.iter().map(|r| (r.id.as_str(), r)).collect();
    let new: BTreeMap<&str, &Requirement> = new.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut out = Vec::new();
    let mut push = |kind, id: &str, detail: String| {
        out.push(Decision {
            kind,
            id: id.to_string(),
            detail,
        })
    };
    for (id, before) in &old {
        let Some(after) = new.get(id) else {
            if before.status != RequirementStatus::Draft {
                push(
                    DecisionKind::Removed,
                    id,
                    format!("removed while {}", before.status),
                );
            }
            continue;
        };
        if before.status != after.status {
            push(
                DecisionKind::Status,
                id,
                format!("{} → {}", before.status, after.status),
            );
        }
        if before.status == RequirementStatus::Approved && content_changed(before, after) {
            push(
                DecisionKind::Changed,
                id,
                "content of an approved requirement changed".to_string(),
            );
        }
        let confirmed: Vec<&str> = after
            .parent_hashes
            .iter()
            .filter(|(p, h)| before.parent_hashes.get(*p) != Some(*h))
            .map(|(p, _)| p.as_str())
            .collect();
        if !confirmed.is_empty() {
            push(
                DecisionKind::Confirmed,
                id,
                format!("link to {} re-confirmed", confirmed.join(", ")),
            );
        }
    }
    for (id, after) in &new {
        if !old.contains_key(id) && after.status != RequirementStatus::Draft {
            push(
                DecisionKind::Added,
                id,
                format!("added as {}", after.status),
            );
        }
    }
    out.sort();
    out
}

/// The decisions recorded in the lock files and the configuration
/// (LLR-0048): pulled baselines, collected bundles, configuration changes.
// REQ: LLR-0048
pub fn file_decisions(base: &Path, git_ref: &str) -> Result<Vec<Decision>> {
    validate_ref(git_ref)?;
    let at_ref = |rel: &str| git(base, &["show", &format!("{git_ref}:./{rel}")]).ok();
    let now = |rel: &str| std::fs::read(base.join(rel)).ok();
    let mut out = Vec::new();

    let config = ".req/config.toml";
    let (before, after) = (at_ref(config), now(config));
    if before != after {
        out.push(Decision {
            kind: DecisionKind::Config,
            id: config.to_string(),
            detail: match (&before, &after) {
                (None, _) => "added",
                (_, None) => "removed",
                _ => "changed",
            }
            .to_string(),
        });
    }

    for (rel, kind) in [
        (".req/upstream.lock", DecisionKind::Upstream),
        (".req/downstream.lock", DecisionKind::Downstream),
    ] {
        let parse = |bytes: Option<Vec<u8>>| -> BTreeMap<String, String> {
            let text = bytes.map(|b| String::from_utf8_lossy(&b).into_owned());
            let value: toml::Value = text
                .and_then(|t| toml::from_str(&t).ok())
                .unwrap_or(toml::Value::Table(Default::default()));
            let key = if kind == DecisionKind::Upstream {
                "upstream"
            } else {
                "downstream"
            };
            value
                .get(key)
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let id = e.get("id")?.as_str()?.to_string();
                    let commit = e.get("commit").and_then(|c| c.as_str()).unwrap_or("-");
                    let hash = e
                        .get("content")
                        .or_else(|| e.get("hash"))
                        .and_then(|c| c.as_str())
                        .unwrap_or("");
                    Some((id, format!("{} {}", short(commit), short(hash))))
                })
                .collect()
        };
        let (before, after) = (parse(at_ref(rel)), parse(now(rel)));
        let ids: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        for id in ids {
            let detail = match (before.get(id), after.get(id)) {
                (None, Some(_)) => "added".to_string(),
                (Some(_), None) => "removed".to_string(),
                (Some(b), Some(a)) if b != a => format!("updated (commit/hash {b} → {a})"),
                _ => continue,
            };
            out.push(Decision {
                kind,
                id: id.clone(),
                detail,
            });
        }
    }
    out.sort();
    Ok(out)
}

/// The first 12 characters (never splits a character; LLR-0049).
fn short(s: &str) -> &str {
    s.char_indices().nth(12).map_or(s, |(i, _)| &s[..i])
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

/// The `git` subcommands the engine may run: read-only and local, none of
/// them contacts a remote (LLR-0042). Every Git call of the engine goes
/// through [`git`], which refuses any other subcommand.
pub const READ_ONLY_GIT_COMMANDS: &[&str] = &[
    "diff",
    "log",
    "ls-files",
    "ls-tree",
    "merge-base",
    "rev-parse",
    "show",
    "status",
];

/// Run a read-only `git` subcommand in `dir` and return its stdout.
// REQ: LLR-0042
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let command = args.first().copied().unwrap_or_default();
    if !READ_ONLY_GIT_COMMANDS.contains(&command) {
        return Err(Error::Git(format!(
            "git {command} is not permitted (read-only, local commands only)"
        )));
    }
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
