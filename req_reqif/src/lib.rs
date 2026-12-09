//! ReqIF import and export for req (LLR-0009, LLR-0063).
//!
//! Not part of the qualified core (HLR-0013): the adapter talks to Python
//! (`reqif` package) through PyO3, only with the `reqif` feature. It stores
//! and lists requirements through the engine's general functions; the CLI
//! and `req-gui` both use this crate, so they import and export alike.

pub mod adapter;

pub use adapter::{ReqIfAdapter, ReqIfMapping};

use req_engine::adapter::RequirementAdapter;
use req_engine::{Error, ReqEngine, Requirement, Result};
use std::path::Path;

/// The attribute mapping in `path` (YAML), or the default mapping.
// REQ: LLR-0063
pub fn load_mapping(path: Option<&Path>) -> Result<ReqIfMapping> {
    match path {
        None => Ok(ReqIfMapping::default()),
        Some(p) => {
            let content = std::fs::read_to_string(p)?;
            serde_yaml::from_str(&content)
                .map_err(|e| Error::Parse(format!("Mapping parse error: {}", e)))
        }
    }
}

fn adapter(engine: &ReqEngine, mapping: Option<&Path>) -> Result<ReqIfAdapter> {
    Ok(ReqIfAdapter::with_mapping(load_mapping(mapping)?).with_kinds(engine.kinds().clone()))
}

/// What an import would do: requirements that are new and that would
/// change, by local ID (sorted).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ImportPreview {
    pub new: Vec<String>,
    pub changed: Vec<String>,
    pub unchanged: Vec<String>,
}

/// The preview of importing `file`, without writing anything (LLR-0063).
// REQ: LLR-0063
pub fn preview(engine: &ReqEngine, file: &Path, mapping: Option<&Path>) -> Result<ImportPreview> {
    let read = adapter(engine, mapping)?.read(file)?;
    engine.scan(None, false)?;
    let mut p = ImportPreview::default();
    for r in read {
        let id = engine.local_id(&r.id);
        match engine.cache().get_requirement(&id)? {
            None => p.new.push(id),
            Some(old) if same(&old, &r, engine) => p.unchanged.push(id),
            Some(_) => p.changed.push(id),
        }
    }
    for list in [&mut p.new, &mut p.changed, &mut p.unchanged] {
        list.sort();
    }
    Ok(p)
}

fn same(old: &Requirement, new: &Requirement, engine: &ReqEngine) -> bool {
    let parents: Vec<String> = new.parents().iter().map(|p| engine.local_id(p)).collect();
    old.title == new.title
        && old.text.trim() == new.text.trim()
        && old.status == new.status
        && old.parents() == parents.iter().map(String::as_str).collect::<Vec<_>>()
}

/// Import `file` like `req import`, recording its source for staleness
/// (LLR-0037, LLR-0063).
// REQ: LLR-0063
pub fn import(
    engine: &ReqEngine,
    file: &Path,
    mapping: Option<&Path>,
    provenance: Option<&str>,
) -> Result<Vec<Requirement>> {
    let read = adapter(engine, mapping)?.read(file)?;
    engine.import_read(read, file, provenance)
}

/// Export every local requirement to `file`; returns how many (LLR-0063).
// REQ: LLR-0063
pub fn export(engine: &ReqEngine, file: &Path, mapping: Option<&Path>) -> Result<usize> {
    let mut requirements = engine.list_requirements(None)?;
    engine.qualify_for_export(&mut requirements);
    adapter(engine, mapping)?.write(&requirements, file)?;
    Ok(requirements.len())
}
