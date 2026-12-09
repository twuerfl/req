//! Change proposals (LLR-0060): a proposed change to an existing
//! requirement, kept as a file in `.req/proposals/` until a person accepts
//! or rejects it. The diff that shows what it would change is presentation
//! and lives outside the qualified core, in `req_view`.

use crate::{Error, Result};
use req_lib::RequirementStatus;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Directory of the open proposals, relative to the project.
pub const PROPOSALS_DIR: &str = ".req/proposals";

/// What a proposal changes; fields left `None` stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RequirementStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parents: Option<Vec<String>>,
}

/// An open proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposal {
    /// File stem, e.g. `LLR-0007-1`; names the proposal in CLI, MCP and GUI.
    pub name: String,
    pub target: String,
    #[serde(flatten)]
    pub change: ProposedChange,
    pub rationale: String,
    /// Who proposed it, e.g. `mcp`, `cli`, `gui`.
    pub origin: String,
    /// Content hash of the target when the change was proposed.
    pub base_hash: String,
    /// The target changed since: accepting needs an explicit override.
    pub stale: bool,
}

/// The frontmatter of a proposal file; a proposed text is the file's body.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposalHeader {
    target: String,
    base_hash: String,
    origin: String,
    rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<RequirementStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parents: Option<Vec<String>>,
    /// `true` if the body is a proposed text (an empty text is a proposal
    /// too).
    #[serde(default)]
    proposes_text: bool,
}

/// `true` for a valid proposal name: a safe requirement ID, `-`, a number.
pub fn is_valid_name(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(id, n)| {
        req_lib::namespace::is_safe_id(id) && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// The path of proposal `name` below `base`, if the name is valid.
pub fn path_of(base: &Path, name: &str) -> Result<PathBuf> {
    if !is_valid_name(name) {
        return Err(Error::InvalidIdFormat(format!(
            "{name} (not a proposal name)"
        )));
    }
    Ok(base.join(PROPOSALS_DIR).join(format!("{name}.md")))
}

/// Write a new proposal for `target` and return its name (`<target>-<n>`
/// with the next free `n`).
// REQ: LLR-0060
pub fn write(
    base: &Path,
    target: &str,
    change: &ProposedChange,
    rationale: &str,
    origin: &str,
    base_hash: &str,
) -> Result<String> {
    let dir = base.join(PROPOSALS_DIR);
    std::fs::create_dir_all(&dir)?;
    let mut n = 1;
    let name = loop {
        let name = format!("{target}-{n}");
        if !dir.join(format!("{name}.md")).exists() {
            break name;
        }
        n += 1;
    };
    let header = ProposalHeader {
        target: target.to_string(),
        base_hash: base_hash.to_string(),
        origin: origin.to_string(),
        rationale: rationale.trim().to_string(),
        title: change.title.clone(),
        status: change.status,
        parents: change.parents.clone(),
        proposes_text: change.text.is_some(),
    };
    let yaml = serde_yaml::to_string(&header)?;
    let mut content = format!("---\n{yaml}---\n");
    if let Some(text) = &change.text {
        content.push('\n');
        content.push_str(text.trim());
        content.push('\n');
    }
    std::fs::write(path_of(base, &name)?, content)?;
    Ok(name)
}

/// Read proposal `name`; `stale` is left `false` (the engine sets it).
// REQ: LLR-0060
pub fn read(base: &Path, name: &str) -> Result<Proposal> {
    let path = path_of(base, name)?;
    let content = std::fs::read_to_string(&path)
        .map_err(|_| Error::Config(format!("no open proposal {name}")))?;
    let rest = content
        .strip_prefix("---\n")
        .ok_or_else(|| Error::Parse(format!("{name}: no frontmatter")))?;
    let (yaml, body) = rest
        .split_once("\n---\n")
        .or_else(|| rest.strip_suffix("\n---").map(|y| (y, "")))
        .ok_or_else(|| Error::Parse(format!("{name}: unclosed frontmatter")))?;
    let header: ProposalHeader = serde_yaml::from_str(yaml)?;
    Ok(Proposal {
        name: name.to_string(),
        target: header.target,
        change: ProposedChange {
            title: header.title,
            text: header.proposes_text.then(|| body.trim().to_string()),
            status: header.status,
            parents: header.parents,
        },
        rationale: header.rationale,
        origin: header.origin,
        base_hash: header.base_hash,
        stale: false,
    })
}

/// Names of the open proposals, sorted.
pub fn names(base: &Path) -> Result<Vec<String>> {
    let dir = base.join(PROPOSALS_DIR);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".md")
                .filter(|n| is_valid_name(n))
                .map(str::to_string)
        })
        .collect();
    names.sort();
    Ok(names)
}
