//! Trace bundles: `req publish` (LLR-0045).
//!
//! A bundle reports a node's requirements, code references and evidence to
//! the level above. Rendering is deterministic: equal repository state yields
//! byte-identical output. Git is used only through local, read-only commands.

use crate::error::{Error, Result};
use req_lib::{BUNDLE_VERSION, TraceBundle};
use std::fs;
use std::path::{Path, PathBuf};

/// Default output path of the bundle of namespace `ns`.
pub fn default_path(base: &Path, ns: &str) -> PathBuf {
    base.join(".req").join("bundle").join(format!("{ns}.json"))
}

/// Serialise a bundle: pretty JSON in schema field order, one final newline.
// REQ: LLR-0045
pub fn render(bundle: &TraceBundle) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(bundle)?))
}

/// Read a bundle file; returns the bundle and the BLAKE3 hash of its bytes.
// REQ: LLR-0045
pub fn read_bundle(path: &Path) -> Result<(TraceBundle, String)> {
    let bytes = fs::read(path)
        .map_err(|e| Error::Config(format!("cannot read trace bundle {}: {e}", path.display())))?;
    Ok((
        parse_bundle(&bytes, path)?,
        crate::upstream::file_hash(&bytes),
    ))
}

/// Parse the bytes of a bundle file (`path` is used in messages only).
// REQ: LLR-0045
pub fn parse_bundle(bytes: &[u8], path: &Path) -> Result<TraceBundle> {
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| Error::Parse(format!("trace bundle {}: {e}", path.display())))?;
    let version = value.get("bundle_version").and_then(|v| v.as_u64());
    if version != Some(u64::from(BUNDLE_VERSION)) {
        return Err(Error::Parse(format!(
            "trace bundle {}: unsupported bundle_version {} (expected {BUNDLE_VERSION}; re-publish it)",
            path.display(),
            version.map_or("missing".to_string(), |v| v.to_string())
        )));
    }
    serde_json::from_value(value)
        .map_err(|e| Error::Parse(format!("trace bundle {}: {e}", path.display())))
}

/// Title or text with normalised line endings and trimmed whitespace, so the
/// bundle does not depend on the checkout's line-ending conversion.
pub fn normalise_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string()
}

/// `path` with `.` and `..` components resolved lexically (no file system
/// access), so `a/b/../c` and `a/c` compare equal (LLR-0049).
pub fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The real location of `path`: absolute, `.`/`..` resolved, and symbolic
/// links resolved for every part that exists (the rest is appended), so a
/// link inside the project that points elsewhere is followed (LLR-0049).
pub fn resolve_real(path: &Path) -> PathBuf {
    let full = lexical(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    let mut existing = full.clone();
    let mut rest = Vec::new();
    while !existing.exists() {
        match (
            existing.file_name().map(|n| n.to_owned()),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return full,
        }
    }
    let mut real = existing.canonicalize().unwrap_or(existing);
    for name in rest.into_iter().rev() {
        real.push(name);
    }
    real
}

/// `true` if `path` lies inside `dir` once both are resolved with
/// [`resolve_real`]; case-insensitive on Windows and macOS, whose file
/// systems usually are (LLR-0049).
pub fn is_within(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (resolve_real(path), resolve_real(dir));
    if cfg!(any(windows, target_os = "macos")) {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(&path).starts_with(lower(&dir))
    } else {
        path.starts_with(&dir)
    }
}

/// `path` relative to `base` with `/` separators, or `None` if it lies
/// outside `base`.
pub fn relative_to(base: &Path, path: &Path) -> Option<String> {
    let base = std::path::absolute(base).ok()?;
    let path = std::path::absolute(path).ok()?;
    let rel = path.strip_prefix(&base).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Commit and dirty state of the project at `base`, ignoring `exclude` (the
/// bundle file, relative to `base`).
///
/// `commit` is the latest commit along `--first-parent` that changed
/// anything below `base` other than `exclude`, so committing the bundle does
/// not make it outdated. `--first-parent` keeps it on the current branch:
/// after a merge it is the merge commit, not a commit of the merged branch.
/// Outside Git the result is `(None, false)`.
// REQ: LLR-0045
pub fn git_state(base: &Path, exclude: Option<&str>) -> Result<(Option<String>, bool)> {
    if crate::diff::git(base, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Ok((None, false));
    }
    let exclude = exclude.map(|e| format!(":(exclude){e}"));
    let mut pathspec = vec!["."];
    pathspec.extend(exclude.as_deref());

    let mut status_args = vec!["status", "--porcelain", "--untracked-files=all", "--"];
    status_args.extend(&pathspec);
    let dirty = !crate::diff::git(base, &status_args)?.is_empty();

    let mut log_args = vec!["log", "-1", "--first-parent", "--format=%H", "--"];
    log_args.extend(&pathspec);
    let commit = crate::diff::git(base, &log_args)
        .ok()
        .map(|out| String::from_utf8_lossy(&out).trim().to_string())
        .filter(|c| !c.is_empty());
    Ok((commit, dirty))
}

/// Options of `req publish`.
#[derive(Debug, Clone, Default)]
pub struct PublishOptions {
    /// Output file; default [`default_path`].
    pub output: Option<PathBuf>,
    /// Evidence files referenced by hash (e.g. test reports).
    pub evidence: Vec<PathBuf>,
    /// Publish despite uncommitted changes (recorded as `dirty`).
    pub allow_dirty: bool,
    /// Approval data fetched by a host adapter (LLR-0047).
    pub approvals: Option<ApprovalInput>,
}

/// Approval data for `req publish` (LLR-0047): the range from
/// [`crate::ReqEngine::approval_range`] and what the host reported for it.
#[derive(Debug, Clone)]
pub struct ApprovalInput {
    /// Host kind (`github`, `gitlab`).
    pub host: String,
    /// Repository path on the host.
    pub repository: String,
    /// The commit range.
    pub range: req_lib::ApprovalRange,
    /// One entry per commit of the range.
    pub changes: Vec<req_lib::HostChange>,
}

/// Outcome of `req publish`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PublishResult {
    /// Written file.
    pub path: PathBuf,
    /// BLAKE3 hash of the written bundle.
    pub hash: String,
    /// `true` if the file already had exactly this content.
    pub unchanged: bool,
    /// Namespace of the bundle.
    pub project_id: String,
    /// Recorded commit.
    pub commit: Option<String>,
    /// Recorded dirty flag.
    pub dirty: bool,
    /// Number of requirements in the bundle.
    pub requirements: usize,
    /// Upstream namespaces in the hash chain.
    pub upstream: Vec<String>,
    /// Downstream namespaces referenced by hash.
    pub downstream: Vec<String>,
    /// Number of evidence files.
    pub evidence: usize,
    /// Approval findings (LLR-0047), one line each.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub approval_findings: Vec<String>,
    /// Further remarks, e.g. a gap before the approval range.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}
