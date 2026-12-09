//! Presentation helpers shared by the req clients (CLI, MCP server, GUI).
//!
//! Not part of the qualified core (HLR-0013): what is shown here is derived
//! from what the engine returns and decides nothing. A diff of a requirement
//! change (LLR-0060) is computed here once, so every client shows the same.

pub mod history;
pub mod setup;

use req_engine::{ReqEngine, Requirement};
use serde::Serialize;
use std::path::Path;

/// One changed field, e.g. `status: draft → approved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldChange {
    pub field: String,
    pub old: String,
    pub new: String,
}

/// The kind of a line in a text diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LineKind {
    Context,
    Removed,
    Added,
}

/// One line of a text diff; `segments` are `(changed, text)` pieces, where
/// `changed` marks the words that differ within the line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub segments: Vec<(bool, String)>,
}

/// What a change would do to a requirement (LLR-0060).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RequirementChangeDiff {
    pub fields: Vec<FieldChange>,
    /// Text diff in hunks of changed lines with up to three lines of
    /// context; empty if the text does not change.
    pub text: Vec<Vec<DiffLine>>,
}

/// The diff from `old` to `new`, e.g. from `ReqEngine::proposal_preview`.
// REQ: LLR-0060
pub fn diff(old: &Requirement, new: &Requirement) -> RequirementChangeDiff {
    let mut fields = Vec::new();
    if old.title != new.title {
        fields.push(FieldChange {
            field: "title".into(),
            old: old.title.clone(),
            new: new.title.clone(),
        });
    }
    if old.status != new.status {
        fields.push(FieldChange {
            field: "status".into(),
            old: old.status.as_str().into(),
            new: new.status.as_str().into(),
        });
    }
    let (op, np) = (old.parents(), new.parents());
    if op != np {
        let removed: Vec<&str> = op.iter().filter(|p| !np.contains(p)).copied().collect();
        let added: Vec<&str> = np.iter().filter(|p| !op.contains(p)).copied().collect();
        fields.push(FieldChange {
            field: "parents".into(),
            old: removed.join(", "),
            new: added.join(", "),
        });
    }
    RequirementChangeDiff {
        fields,
        text: text_diff(old.text.trim(), new.text.trim()),
    }
}

/// Line diff of two texts with word emphasis, in hunks with 3 lines of
/// context.
// REQ: LLR-0060
pub fn text_diff(old: &str, new: &str) -> Vec<Vec<DiffLine>> {
    use similar::{ChangeTag, TextDiff};
    if old == new {
        return Vec::new();
    }
    let (old, new) = (format!("{old}\n"), format!("{new}\n"));
    let diff = TextDiff::from_lines(&old, &new);
    diff.grouped_ops(3)
        .iter()
        .map(|group| {
            group
                .iter()
                .flat_map(|op| diff.iter_inline_changes(op))
                .map(|change| DiffLine {
                    kind: match change.tag() {
                        ChangeTag::Equal => LineKind::Context,
                        ChangeTag::Delete => LineKind::Removed,
                        ChangeTag::Insert => LineKind::Added,
                    },
                    segments: change
                        .iter_strings_lossy()
                        .map(|(emph, s)| (emph, s.trim_end_matches('\n').to_string()))
                        .filter(|(_, s)| !s.is_empty())
                        .collect(),
                })
                .collect()
        })
        .collect()
}

/// What an import would do, by local ID (sorted) (LLR-0066).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportPreview {
    pub new: Vec<String>,
    pub changed: Vec<String>,
    pub unchanged: Vec<String>,
}

/// The preview of importing `file` (`json` or `markdown`) without writing:
/// the file is read with the engine's adapters and compared with the
/// project (LLR-0066).
// REQ: LLR-0066
pub fn import_preview(
    engine: &ReqEngine,
    file: &Path,
    format: &str,
) -> req_engine::Result<ImportPreview> {
    use req_engine::adapter::{JsonAdapter, MarkdownAdapter, RequirementAdapter};
    let read = match format {
        "json" => JsonAdapter::with_kinds(engine.kinds().clone()).read(file)?,
        "markdown" | "md" => MarkdownAdapter::with_kinds(engine.kinds().clone()).read(file)?,
        other => {
            return Err(req_engine::Error::Config(format!(
                "Unknown import format: {other}"
            )));
        }
    };
    engine.scan(None, false)?;
    let mut p = ImportPreview::default();
    for r in read {
        let id = engine.local_id(&r.id);
        let parents: Vec<String> = r.parents().iter().map(|p| engine.local_id(p)).collect();
        match engine.cache().get_requirement(&id)? {
            None => p.new.push(id),
            Some(old)
                if old.title == r.title
                    && old.text.trim() == r.text.trim()
                    && old.status == r.status
                    && old.parents() == parents.iter().map(String::as_str).collect::<Vec<_>>() =>
            {
                p.unchanged.push(id)
            }
            Some(_) => p.changed.push(id),
        }
    }
    for list in [&mut p.new, &mut p.changed, &mut p.unchanged] {
        list.sort();
    }
    Ok(p)
}
