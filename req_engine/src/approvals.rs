//! Approval evidence (LLR-0047).
//!
//! The qualified core never talks to a Git host. It determines the commit
//! range from local Git, reduces the reviews a host adapter (`req_host`)
//! reported to approvers, evaluates every change and checks that the
//! evidence covers exactly the published range.

use crate::error::{Error, Result};
use req_lib::{
    ApprovalEvidence, ApprovalFinding, ApprovalRange, ApprovedChange, HostChange, RangeCommit,
    Review,
};
use std::collections::BTreeMap;
use std::path::Path;

/// Approvers that stand after all reviews, sorted: per reviewer the latest
/// `APPROVED`, `CHANGES_REQUESTED` or `DISMISSED` review counts; other states
/// (comments) leave it unchanged.
// REQ: LLR-0047
pub fn approvers(reviews: &[Review]) -> Vec<String> {
    let mut state: BTreeMap<&str, bool> = BTreeMap::new();
    for r in reviews {
        match r.state.to_ascii_uppercase().as_str() {
            "APPROVED" => {
                state.insert(&r.user, true);
            }
            "CHANGES_REQUESTED" | "DISMISSED" => {
                state.insert(&r.user, false);
            }
            _ => {}
        }
    }
    state
        .into_iter()
        .filter(|(_, approved)| *approved)
        .map(|(user, _)| user.to_string())
        .collect()
}

/// Evaluate one change: its standing approvers and findings.
// REQ: LLR-0047
pub fn evaluate(change: &HostChange) -> ApprovedChange {
    let approvers = approvers(&change.reviews);
    let mut findings = Vec::new();
    if change.change.is_none() {
        findings.push(ApprovalFinding::NoReview);
    } else {
        let independent = approvers
            .iter()
            .any(|a| Some(a.as_str()) != change.author.as_deref());
        if !independent {
            findings.push(if approvers.is_empty() {
                ApprovalFinding::NotApproved
            } else {
                ApprovalFinding::SelfApproved
            });
        }
    }
    ApprovedChange {
        commit: change.commit.clone(),
        change: change.change.clone(),
        title: crate::bundle::normalise_text(&change.title),
        author: change.author.clone(),
        approvers,
        merged_by: change.merged_by.clone(),
        merged_at: change.merged_at.clone(),
        findings,
    }
}

/// Build the evidence for `range` from the adapter's `changes`, which must
/// cover exactly the commits of the range, in order.
// REQ: LLR-0047
pub fn evidence(
    host: &str,
    repository: &str,
    range: &ApprovalRange,
    changes: &[HostChange],
) -> Result<ApprovalEvidence> {
    let expected: Vec<&str> = range.commits.iter().map(|c| c.commit.as_str()).collect();
    let got: Vec<&str> = changes.iter().map(|c| c.commit.as_str()).collect();
    if expected != got {
        return Err(Error::Config(format!(
            "approval evidence does not cover the commit range: expected {} commit(s), got {}",
            expected.len(),
            got.len()
        )));
    }
    Ok(ApprovalEvidence {
        host: host.to_string(),
        repository: repository.to_string(),
        from: range.from.clone(),
        to: range.to.clone(),
        changes: changes.iter().map(evaluate).collect(),
    })
}

/// The `commit` recorded in the bundle file `rel` (relative to `base`) as
/// committed at `HEAD`, if any.
pub fn previous_bundle_commit(base: &Path, rel: &str) -> Option<String> {
    let spec = format!("HEAD:./{rel}");
    let bytes = crate::diff::git(base, &["show", &spec]).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("commit")?.as_str().map(str::to_string)
}

/// Resolve a user-given reference to a full commit hash.
fn resolve(base: &Path, git_ref: &str) -> Result<String> {
    crate::diff::validate_ref(git_ref)?;
    let spec = format!("{git_ref}^{{commit}}");
    let out = crate::diff::git(base, &["rev-parse", "--verify", "--quiet", &spec])
        .map_err(|_| Error::Git(format!("unknown commit '{git_ref}'")))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// The first-parent commits from `from` (excluded) to `to`, oldest first,
/// that change anything below `base` other than `exclude` (the bundle file),
/// so the commit that only adds the bundle is not a change of its own.
// REQ: LLR-0047
pub fn range(
    base: &Path,
    from: Option<&str>,
    to: &str,
    exclude: Option<&str>,
) -> Result<ApprovalRange> {
    let to = resolve(base, to)?;
    let from = from.map(|f| resolve(base, f)).transpose()?;
    if let Some(from) = &from
        && crate::diff::git(base, &["merge-base", "--is-ancestor", from, &to]).is_err()
    {
        return Err(Error::Git(format!(
            "{} is not an ancestor of {}",
            short(from),
            short(&to)
        )));
    }
    let spec = match &from {
        Some(from) => format!("{from}..{to}"),
        None => to.clone(),
    };
    let exclude = exclude.map(|e| format!(":(exclude){e}"));
    let mut args = vec![
        "log",
        "--first-parent",
        "--reverse",
        "--format=%H%x1f%s%x1f%an%x1e",
        &spec,
        "--",
        ".",
    ];
    args.extend(exclude.as_deref());
    let out = crate::diff::git(base, &args)?;
    let commits = String::from_utf8_lossy(&out)
        .split('\u{1e}')
        .filter_map(|rec| {
            let mut parts = rec.trim_start_matches('\n').split('\u{1f}');
            let commit = parts.next()?.trim();
            if commit.is_empty() {
                return None;
            }
            Some(RangeCommit {
                commit: commit.to_string(),
                subject: parts.next().unwrap_or_default().to_string(),
                author: parts.next().unwrap_or_default().trim().to_string(),
            })
        })
        .collect();
    Ok(ApprovalRange { from, to, commits })
}

/// The first 12 characters of a commit hash, for messages.
// REQ: LLR-0049
pub fn short(commit: &str) -> &str {
    commit
        .char_indices()
        .nth(12)
        .map_or(commit, |(i, _)| &commit[..i])
}

/// Readable findings of an evidence section, one line per finding.
pub fn finding_messages(evidence: &ApprovalEvidence) -> Vec<String> {
    let mut out = Vec::new();
    for c in &evidence.changes {
        for f in &c.findings {
            out.push(format!(
                "change {} ({}): {}",
                c.change.as_deref().unwrap_or("-"),
                short(&c.commit),
                f.as_str()
            ));
        }
    }
    out
}
