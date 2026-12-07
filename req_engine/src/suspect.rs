//! Suspect-link detection (LLR-0041).
//!
//! A child records, per parent, a hash of the parent's normative content
//! (title, text, status) in its `parent_hashes` frontmatter. When the parent
//! changes, the stored hash no longer matches and the link is *suspect* until
//! it is re-confirmed.

use req_lib::Requirement;
use std::collections::BTreeMap;

/// Hash of a requirement's normative content: title, text and status.
///
/// Line endings are normalised and surrounding whitespace is trimmed, so a
/// CRLF checkout or a trailing newline does not change the hash. Task-list
/// checkboxes count as unticked, so ticking an acceptance criterion does not
/// make the children suspect. The result is the first 16 hex digits of a
/// BLAKE3 hash.
// REQ: LLR-0041
pub fn content_hash(req: &Requirement) -> String {
    let normalise = |s: &str| {
        s.replace("\r\n", "\n")
            .replace('\r', "\n")
            .lines()
            .map(untick)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    };
    let canonical = format!(
        "title:{}\ntext:{}\nstatus:{}",
        normalise(&req.title),
        normalise(&req.text),
        req.status.as_str()
    );
    blake3::hash(canonical.as_bytes()).to_hex()[..16].to_string()
}

/// A task-list item with its checkbox reset (`- [x] a` → `- [ ] a`).
fn untick(line: &str) -> String {
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = body
            .strip_prefix(bullet)
            .and_then(|r| r.strip_prefix("[x]").or_else(|| r.strip_prefix("[X]")))
        {
            return format!("{indent}{bullet}[ ]{rest}");
        }
    }
    line.to_string()
}

/// Record the current hash of every existing parent of `req`.
///
/// `lookup` resolves a parent ID; parents it cannot resolve get no entry.
/// Entries for IDs that are no longer parents are dropped.
// REQ: LLR-0041
pub fn stamp_parent_hashes(
    req: &mut Requirement,
    mut lookup: impl FnMut(&str) -> Option<Requirement>,
) {
    let hashes: BTreeMap<String, String> = req
        .parents()
        .into_iter()
        .filter_map(|p| lookup(p).map(|parent| (p.to_string(), content_hash(&parent))))
        .collect();
    req.parent_hashes = hashes;
}

/// State of one parent link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Stored hash matches the parent's current content.
    Confirmed,
    /// Stored hash differs: the parent changed since confirmation.
    Suspect,
    /// No stored hash (created before LLR-0041 or never confirmed).
    Unconfirmed,
}

/// Compare the stored hash for `parent` with its current content.
// REQ: LLR-0041
pub fn link_state(child: &Requirement, parent: &Requirement) -> LinkState {
    match child.parent_hashes.get(&parent.id) {
        None => LinkState::Unconfirmed,
        Some(stored) if *stored == content_hash(parent) => LinkState::Confirmed,
        Some(_) => LinkState::Suspect,
    }
}
