//! AI suggestion import with safety guarantees.
//!
//! Provides structured import of AI-generated requirement suggestions,
//! with validation, duplicate detection, and forced-draft status.
//!
//! The `provenance` field records the origin system (e.g. "claude-3-7",
//! "gpt-4o", "doors-export") for audit trails.

use crate::Result;
use req_lib::{Requirement, RequirementStatus};
use std::collections::HashSet;
use std::path::Path;

/// A single AI-generated requirement suggestion
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AiSuggestion {
    /// Optional suggested ID — validated if provided
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Requirement type (hlr, llr, tst)
    #[serde(rename = "type")]
    pub req_type: String,
    /// Requirement title
    pub title: String,
    /// Requirement text/description
    #[serde(default)]
    pub text: String,
    /// Parent requirement ID (required for LLR)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Rationale for the suggestion (stored as attribute)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Container for a batch of AI suggestions
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AiSuggestions {
    /// Source/model identifier (stored as provenance on each requirement)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Generation timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    /// The suggestions
    pub suggestions: Vec<AiSuggestion>,
}

/// Result of importing AI suggestions
#[derive(Debug, Default, serde::Serialize)]
pub struct ImportResult {
    /// Successfully imported requirements (all forced to `draft`)
    pub imported: Vec<Requirement>,
    /// Skipped items: (id/title, reason)
    pub skipped: Vec<(String, String)>,
    /// Errors encountered
    pub errors: Vec<String>,
}

/// Options controlling the import behaviour
#[derive(Debug, Default)]
pub struct ImportOptions {
    /// If true, validate but do not write to cache or disk
    pub dry_run: bool,
    /// Origin identifier stored as `source` attribute (replaces REQ_TOKEN concept)
    pub provenance: Option<String>,
    /// Path of the source file being imported (used for staleness tracking)
    pub source_path: Option<std::path::PathBuf>,
}

// REQ: LLR-0012
/// Load suggestions from a JSON file
pub fn load_suggestions(path: &Path) -> Result<AiSuggestions> {
    let content = std::fs::read_to_string(path)?;
    let suggestions: AiSuggestions = serde_json::from_str(&content)?;
    Ok(suggestions)
}

/// What a batch of suggestions is checked against (LLR-0012).
pub struct ImportContext<'a> {
    /// The project's requirement kinds.
    pub kinds: &'a req_lib::KindSet,
    /// Existing local requirements by canonical ID: the requirement files
    /// together with the cache.
    pub local: &'a std::collections::HashMap<String, Requirement>,
    /// Pulled upstream requirements (`<NS>:<ID>`, LLR-0044).
    pub external: &'a [Requirement],
}

/// Check a batch of AI suggestions and plan the requirements to create.
///
/// Pure: reads only `ctx`, writes nothing. Safety rules enforced here:
/// - every planned requirement is `draft`;
/// - IDs are unique against `ctx` and within the batch (provided IDs are
///   rejected if used, generated IDs skip every used ID);
/// - a given parent exists locally, upstream or earlier in the batch, kinds
///   that require a parent have one, and project-defined kinds only accept
///   parents of permitted kinds.
// REQ: LLR-0012
pub fn plan_import(
    suggestions: AiSuggestions,
    ctx: &ImportContext,
    provenance: Option<&str>,
) -> ImportResult {
    let mut result = ImportResult::default();
    let mut taken: HashSet<String> = ctx.local.keys().cloned().collect();
    // Kinds of the requirements a suggestion may name as parent.
    let mut parent_kinds: std::collections::HashMap<String, req_lib::RequirementType> = ctx
        .local
        .values()
        .chain(ctx.external)
        .map(|r| (r.id.clone(), r.req_type))
        .collect();
    let provenance = provenance.or(suggestions.source.as_deref());

    for suggestion in suggestions.suggestions {
        let Some(req_type) = ctx.kinds.parse(&suggestion.req_type) else {
            result.errors.push(format!(
                "Invalid type '{}' for '{}'",
                suggestion.req_type, suggestion.title
            ));
            continue;
        };

        let id = match &suggestion.id {
            Some(provided) => {
                if !is_valid_id_format(ctx.kinds, provided)
                    || ctx.kinds.parse_id(provided).map(|(t, _)| t) != Some(req_type)
                {
                    result
                        .errors
                        .push(format!("Invalid ID format: '{}'", provided));
                    continue;
                }
                if taken.contains(provided) {
                    result
                        .skipped
                        .push((provided.clone(), "ID already exists".to_string()));
                    continue;
                }
                provided.clone()
            }
            None => {
                let ids: Vec<String> = taken.iter().cloned().collect();
                Requirement::generate_id(req_type, &ids)
            }
        };

        let def = req_type.def();
        match &suggestion.parent {
            Some(parent) => {
                let Some(parent_type) = parent_kinds.get(parent) else {
                    result.errors.push(format!(
                        "Parent '{}' not found for '{}'",
                        parent, suggestion.title
                    ));
                    continue;
                };
                let local_parent = req_lib::namespace::split_namespace(parent).0.is_none();
                if def.enforce_parent_kind
                    && local_parent
                    && !def.parents.contains(&parent_type.id_prefix())
                {
                    result.errors.push(format!(
                        "Parent '{}' of '{}' has kind {}, permitted: {}",
                        parent,
                        suggestion.title,
                        parent_type.id_prefix(),
                        def.parents.join(", ")
                    ));
                    continue;
                }
            }
            None if def.requires_parent() => {
                result.skipped.push((
                    id.clone(),
                    format!("{} without parent — specify a parent", def.prefix),
                ));
                continue;
            }
            None => {}
        }

        let mut req = Requirement::new(id.clone(), req_type, suggestion.title.clone());
        req.text = suggestion.text.clone();
        req.parent = suggestion.parent.clone();
        req.status = RequirementStatus::Draft; // ALWAYS draft — safety invariant
        req.attributes
            .insert("source".to_string(), "ai-suggestion".to_string());
        if let Some(p) = provenance {
            req.attributes
                .insert("provenance".to_string(), p.to_string());
        }
        if let Some(ref rationale) = suggestion.rationale {
            req.attributes
                .insert("ai_rationale".to_string(), rationale.clone());
        }

        taken.insert(id.clone());
        parent_kinds.insert(id, req_type);
        result.imported.push(req);
    }
    result
}

// REQ: LLR-0038
fn is_valid_id_format(kinds: &req_lib::KindSet, id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    if parts.len() != 2 {
        return false;
    }
    kinds.from_prefix(parts[0]).is_some() && parts[1].chars().all(|c| c.is_ascii_digit())
}
