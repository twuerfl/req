//! Namespaced requirement IDs (`<project_id>:<ID>`, LLR-0043).
//!
//! Pure string functions; the local namespace is always passed explicitly.

use crate::models::Requirement;

/// `true` if `ns` is a valid namespace: an uppercase ASCII letter followed by
/// uppercase letters, digits or `_`.
// REQ: LLR-0043
pub fn is_valid_namespace(ns: &str) -> bool {
    let mut chars = ns.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// `true` if `id` is safe as a local requirement ID that names a file: ASCII
/// letters, digits, `_`, `-` and `.`, starting with a letter or digit, no
/// `..` (LLR-0049).
// REQ: LLR-0049
pub fn is_safe_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !id.contains("..")
        && id.len() <= 128
        && !is_windows_device_name(id)
}

/// `true` for names Windows reserves for devices (`CON`, `NUL`, `COM1`, …),
/// also with an extension: they cannot be used as file names there.
// REQ: LLR-0049
pub fn is_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0')
}

/// `true` if `id` is a safe reference: a safe local ID, optionally qualified
/// with a valid namespace (`NS:ID`) (LLR-0049).
// REQ: LLR-0049
pub fn is_safe_reference(id: &str) -> bool {
    match id.split_once(':') {
        Some((ns, local)) => is_valid_namespace(ns) && is_safe_id(local),
        None => is_safe_id(id),
    }
}

/// Split `NS:ID` into `(Some("NS"), "ID")`; anything else is `(None, id)`.
// REQ: LLR-0043
pub fn split_namespace(id: &str) -> (Option<&str>, &str) {
    match id.split_once(':') {
        Some((ns, local)) if is_valid_namespace(ns) && !local.is_empty() => (Some(ns), local),
        _ => (None, id),
    }
}

/// The namespace of `id` if it is qualified with a namespace other than `local`.
// REQ: LLR-0043
pub fn foreign_namespace<'a>(id: &'a str, local: Option<&str>) -> Option<&'a str> {
    match split_namespace(id) {
        (Some(ns), _) if Some(ns) != local => Some(ns),
        _ => None,
    }
}

/// Reduce an ID qualified with the local namespace to the plain local ID.
/// Unqualified IDs and foreign namespaces are returned unchanged.
// REQ: LLR-0043
pub fn canonical_id(id: &str, local: Option<&str>) -> String {
    match split_namespace(id) {
        (Some(ns), rest) if Some(ns) == local => rest.to_string(),
        _ => id.to_string(),
    }
}

/// Qualify an unqualified ID with the local namespace (if any).
// REQ: LLR-0043
pub fn qualify_id(id: &str, local: Option<&str>) -> String {
    match (local, split_namespace(id)) {
        (Some(ns), (None, _)) => format!("{ns}:{id}"),
        _ => id.to_string(),
    }
}

fn map_ids(req: &mut Requirement, f: impl Fn(&str) -> String) {
    req.id = f(&req.id);
    let parents: Vec<String> = req.parents().into_iter().map(&f).collect();
    req.set_parents(parents);
    req.parent_hashes = std::mem::take(&mut req.parent_hashes)
        .into_iter()
        .map(|(k, v)| (f(&k), v))
        .collect();
}

/// Apply [`canonical_id`] to the ID, parents and `parent_hashes` keys.
// REQ: LLR-0043
pub fn canonicalize_requirement(req: &mut Requirement, local: Option<&str>) {
    if local.is_some() {
        map_ids(req, |id| canonical_id(id, local));
    }
}

/// Apply [`qualify_id`] to the ID, parents and `parent_hashes` keys.
// REQ: LLR-0043
pub fn qualify_requirement(req: &mut Requirement, local: Option<&str>) {
    if local.is_some() {
        map_ids(req, |id| qualify_id(id, local));
    }
}
