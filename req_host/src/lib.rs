//! # req_host — Git host adapters for approval evidence (LLR-0047).
//!
//! This crate is **not** part of the qualified kernel. It is the only place
//! where `req` reaches a Git host: through the host's own command-line client
//! (`gh api`, `glab api`), which also handles authentication. It reports raw
//! data ([`HostChange`]); evaluating approvals is done by `req_engine`.

use req_engine::{ApprovalRange, HostChange, Review};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// A supported Git host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// GitHub, via `gh api`.
    GitHub,
    /// GitLab, via `glab api`.
    GitLab,
}

impl Host {
    /// Name used in the bundle (`github`, `gitlab`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Host::GitHub => "github",
            Host::GitLab => "gitlab",
        }
    }

    /// The command-line client of the host.
    pub fn program(&self) -> &'static str {
        match self {
            Host::GitHub => "gh",
            Host::GitLab => "glab",
        }
    }
}

/// Read access to a host's REST API.
pub trait HostApi {
    /// GET `path` (relative to the API root) and parse the JSON response.
    fn get(&self, path: &str) -> Result<Value, String>;
}

/// [`HostApi`] through the host's command-line client (`gh api <path>`).
pub struct CliApi {
    program: String,
}

impl CliApi {
    /// Client for `host`.
    pub fn new(host: Host) -> Self {
        Self {
            program: host.program().to_string(),
        }
    }
}

impl HostApi for CliApi {
    // REQ: LLR-0047
    fn get(&self, path: &str) -> Result<Value, String> {
        let out = Command::new(&self.program)
            .args(["api", path])
            .output()
            .map_err(|e| format!("cannot run `{}`: {e}", self.program))?;
        if !out.status.success() {
            return Err(format!(
                "`{} api {path}` failed: {}",
                self.program,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("`{} api {path}`: invalid JSON: {e}", self.program))
    }
}

/// Repository path (`owner/name`, `group/sub/project`) from a remote URL
/// (`https://host/a/b.git`, `git@host:a/b.git`, `ssh://git@host/a/b`).
// REQ: LLR-0047
pub fn repository_from_url(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let rest = if let Some((_, rest)) = url.split_once("://") {
        rest.split_once('/')?.1
    } else {
        url.split_once(':')?.1
    };
    let path = rest.trim_end_matches(".git").trim_matches('/');
    (path.split('/').count() >= 2 && path.split('/').all(|p| !p.is_empty()))
        .then(|| path.to_string())
}

/// Repository path of the `origin` remote of the project at `base`.
pub fn detect_repository(base: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(base)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    repository_from_url(&String::from_utf8_lossy(&out.stdout))
}

fn text(v: &Value, path: &[&str]) -> Option<String> {
    let mut cur = v;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_str().map(str::to_string)
}

fn array(v: Value, what: &str) -> Result<Vec<Value>, String> {
    match v {
        Value::Array(items) => Ok(items),
        _ => Err(format!("unexpected response for {what}: not a list")),
    }
}

/// The merged request among `requests` for `commit`: the one whose merge or
/// squash commit it is; otherwise a merged one whose commits contain it. A
/// merged request that does not contain the commit is never taken (code
/// review 2026-12-07, finding 20).
///
/// A rebase merge of several commits creates new commits on the target
/// branch that are not in the request's own commit list; they are then
/// reported as unreviewed. This errs on the safe side (follow-up review B15).
fn pick_merged(
    requests: Vec<Value>,
    commit: &str,
    merged: impl Fn(&Value) -> bool,
    mut contains: impl FnMut(&Value) -> Result<bool, String>,
) -> Result<Option<Value>, String> {
    let merged: Vec<Value> = requests.into_iter().filter(|r| merged(r)).collect();
    if let Some(exact) = merged.iter().find(|r| {
        ["merge_commit_sha", "squash_commit_sha"]
            .iter()
            .any(|k| r.get(*k).and_then(Value::as_str) == Some(commit))
    }) {
        return Ok(Some(exact.clone()));
    }
    for candidate in merged {
        if contains(&candidate)? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// All items of a paginated list endpoint (`path` without query).
fn all_pages(api: &dyn HostApi, path: &str, what: &str) -> Result<Vec<Value>, String> {
    const PER_PAGE: usize = 100;
    let mut items = Vec::new();
    for page in 1..=100 {
        let batch = array(
            api.get(&format!("{path}?per_page={PER_PAGE}&page={page}"))?,
            what,
        )?;
        let last = batch.len() < PER_PAGE;
        items.extend(batch);
        if last {
            return Ok(items);
        }
    }
    Err(format!("too many pages for {what}"))
}

/// How often to look up a commit again when the host reports no merged
/// request for it. Hosts link a freshly merged commit to its request
/// asynchronously (seen with GitHub after a rebase merge), so a commit
/// merged seconds ago can briefly look like a direct push.
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    /// Lookups in total (at least one).
    pub attempts: u32,
    /// Pause between lookups.
    pub delay: std::time::Duration,
}

impl Default for Retry {
    /// Four lookups, five seconds apart.
    fn default() -> Self {
        Self {
            attempts: 4,
            delay: std::time::Duration::from_secs(5),
        }
    }
}

/// Fetch, for every commit of `range`, its merged request and reviews.
// REQ: LLR-0047
pub fn fetch(
    api: &dyn HostApi,
    host: Host,
    repository: &str,
    range: &ApprovalRange,
    retry: Retry,
) -> Result<Vec<HostChange>, String> {
    range
        .commits
        .iter()
        .map(|c| {
            let mut found = None;
            for attempt in 0..retry.attempts.max(1) {
                if attempt > 0 {
                    std::thread::sleep(retry.delay);
                }
                found = match host {
                    Host::GitHub => github_change(api, repository, &c.commit)?,
                    Host::GitLab => gitlab_change(api, repository, &c.commit)?,
                };
                if found.is_some() {
                    break;
                }
            }
            Ok(found.unwrap_or_else(|| HostChange {
                commit: c.commit.clone(),
                change: None,
                title: c.subject.clone(),
                author: Some(c.author.clone()),
                reviews: Vec::new(),
                merged_by: None,
                merged_at: None,
            }))
        })
        .collect()
}

// REQ: LLR-0047
fn github_change(
    api: &dyn HostApi,
    repo: &str,
    commit: &str,
) -> Result<Option<HostChange>, String> {
    let pulls = array(
        api.get(&format!("repos/{repo}/commits/{commit}/pulls"))?,
        "pull requests of a commit",
    )?;
    let Some(pr) = pick_merged(
        pulls,
        commit,
        |p| p.get("merged_at").is_some_and(|m| !m.is_null()),
        |p| {
            let n = p.get("number").and_then(Value::as_u64).unwrap_or(0);
            Ok(
                all_pages(api, &format!("repos/{repo}/pulls/{n}/commits"), "commits")?
                    .iter()
                    .any(|c| c.get("sha").and_then(Value::as_str) == Some(commit)),
            )
        },
    )?
    else {
        return Ok(None);
    };
    let number = pr
        .get("number")
        .and_then(Value::as_u64)
        .ok_or("pull request without number")?;
    let detail = api.get(&format!("repos/{repo}/pulls/{number}"))?;
    let reviews = all_pages(
        api,
        &format!("repos/{repo}/pulls/{number}/reviews"),
        "reviews",
    )?
    .iter()
    .filter_map(|r| {
        Some(Review {
            user: text(r, &["user", "login"])?,
            state: text(r, &["state"])?,
        })
    })
    .collect();
    Ok(Some(HostChange {
        commit: commit.to_string(),
        change: Some(format!("#{number}")),
        title: text(&pr, &["title"]).unwrap_or_default(),
        author: text(&pr, &["user", "login"]),
        reviews,
        merged_by: text(&detail, &["merged_by", "login"]),
        merged_at: text(&pr, &["merged_at"]),
    }))
}

// REQ: LLR-0047
fn gitlab_change(
    api: &dyn HostApi,
    repo: &str,
    commit: &str,
) -> Result<Option<HostChange>, String> {
    let project = repo.replace('/', "%2F");
    let mrs = array(
        api.get(&format!(
            "projects/{project}/repository/commits/{commit}/merge_requests"
        ))?,
        "merge requests of a commit",
    )?;
    let Some(mr) = pick_merged(
        mrs,
        commit,
        |m| m.get("state").and_then(Value::as_str) == Some("merged"),
        |m| {
            let iid = m.get("iid").and_then(Value::as_u64).unwrap_or(0);
            Ok(all_pages(
                api,
                &format!("projects/{project}/merge_requests/{iid}/commits"),
                "commits",
            )?
            .iter()
            .any(|c| c.get("id").and_then(Value::as_str) == Some(commit)))
        },
    )?
    else {
        return Ok(None);
    };
    let iid = mr
        .get("iid")
        .and_then(Value::as_u64)
        .ok_or("merge request without iid")?;
    let approvals = api.get(&format!(
        "projects/{project}/merge_requests/{iid}/approvals"
    ))?;
    let reviews = approvals
        .get("approved_by")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(Review {
                user: text(a, &["user", "username"])?,
                state: "APPROVED".to_string(),
            })
        })
        .collect();
    Ok(Some(HostChange {
        commit: commit.to_string(),
        change: Some(format!("!{iid}")),
        title: text(&mr, &["title"]).unwrap_or_default(),
        author: text(&mr, &["author", "username"]),
        reviews,
        merged_by: text(&mr, &["merge_user", "username"])
            .or_else(|| text(&mr, &["merged_by", "username"])),
        merged_at: text(&mr, &["merged_at"]),
    }))
}
