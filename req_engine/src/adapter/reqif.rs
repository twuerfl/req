//! ReqIF adapter using PyO3 and the reqif Python library.
//!
//! This adapter provides import/export functionality for ReqIF files,
//! enabling interoperability with DOORS, Polarion, and other tools.
//!
//! Requires the `reqif` feature and Python with the `reqif` package installed:
//! ```bash
//! pip install "reqif==0.1.1"
//! cargo build --features reqif
//! ```
//!
//! All calls into the `reqif` package go through the embedded bridge module
//! `reqif_bridge.py`, which exchanges only plain data (identifier, type name,
//! attribute map). Mapping to requirement fields stays in this Rust module.

use crate::adapter::RequirementAdapter;
use crate::{Error, Result};
use req_lib::{KindSet, Requirement, RequirementStatus, RequirementType};
use std::collections::HashMap;
use std::path::Path;

/// ReqIF attribute mapping configuration.
///
/// Defines how ReqIF attribute names map to internal requirement fields.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReqIfMapping {
    /// Attribute name for requirement ID
    pub id_attribute: String,
    /// Attribute name for requirement text
    pub text_attribute: String,
    /// Attribute name for requirement title
    pub title_attribute: Option<String>,
    /// Attribute name for status
    pub status_attribute: Option<String>,
    /// Attribute name for parent reference (several parents are written
    /// comma-separated)
    pub parent_attribute: Option<String>,
    /// LONG-NAME of the SPEC-RELATION-TYPE used for parent links
    /// (source = child, target = parent); `null` disables relations.
    #[serde(default = "default_parent_relation")]
    pub parent_relation: Option<String>,
    /// Mapping from ReqIF status values to internal status
    #[serde(default)]
    pub status_mapping: HashMap<String, String>,
    /// Type name for HLR requirements
    pub hlr_type: Option<String>,
    /// Type name for LLR requirements
    pub llr_type: Option<String>,
    /// Type name for Test requirements
    pub tst_type: Option<String>,
}

fn default_parent_relation() -> Option<String> {
    Some("Parent".to_string())
}

impl Default for ReqIfMapping {
    fn default() -> Self {
        let mut status_mapping = HashMap::new();
        status_mapping.insert("approved".to_string(), "approved".to_string());
        status_mapping.insert("draft".to_string(), "draft".to_string());
        status_mapping.insert("deprecated".to_string(), "deprecated".to_string());
        status_mapping.insert("rejected".to_string(), "rejected".to_string());

        Self {
            id_attribute: "ReqIF.ForeignID".to_string(),
            text_attribute: "ReqIF.Content".to_string(),
            title_attribute: Some("ReqIF.Name".to_string()),
            status_attribute: Some("ReqIF.Status".to_string()),
            parent_attribute: None,
            parent_relation: default_parent_relation(),
            status_mapping,
            hlr_type: Some("HLR".to_string()),
            llr_type: Some("LLR".to_string()),
            tst_type: Some("TST".to_string()),
        }
    }
}

/// A ReqIF SPEC-OBJECT reduced to plain data, as exchanged with the Python bridge.
#[cfg(feature = "reqif")]
struct ReqIfItem {
    /// ReqIF IDENTIFIER of the SPEC-OBJECT
    identifier: String,
    /// LONG-NAME of its SPEC-OBJECT-TYPE
    type_name: String,
    /// Attribute values keyed by attribute definition LONG-NAME
    attributes: std::collections::BTreeMap<String, String>,
    /// IDENTIFIERs of parent SPEC-OBJECTs (from parent SPEC-RELATIONs)
    parents: Vec<String>,
}

/// Python bridge to the `reqif` package (see `reqif_bridge.py`).
#[cfg(feature = "reqif")]
const BRIDGE_SOURCE: &str = include_str!("reqif_bridge.py");

#[cfg(feature = "reqif")]
// REQ: LLR-0009
fn load_bridge(py: pyo3::Python<'_>) -> pyo3::PyResult<pyo3::Bound<'_, pyo3::types::PyModule>> {
    use std::ffi::CString;
    let code = CString::new(BRIDGE_SOURCE).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("invalid bridge source: {e}"))
    })?;
    pyo3::types::PyModule::from_code(py, &code, c"reqif_bridge.py", c"req_reqif_bridge")
}

/// True if `s` is usable as a ReqIF IDENTIFIER (xsd:ID / NCName subset).
#[cfg(feature = "reqif")]
// REQ: LLR-0009
fn is_xml_id(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Replace every character that is not valid in a ReqIF IDENTIFIER.
#[cfg(feature = "reqif")]
// REQ: LLR-0009
fn sanitize_xml_id(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `true` for `.reqif` / `.reqifz` paths, ignoring ASCII case (`EXPORT.REQIFZ`).
// REQ: LLR-0009
fn has_reqif_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("reqif") || e.eq_ignore_ascii_case("reqifz"))
        .unwrap_or(false)
}

/// Timestamp written to the ReqIF header and to every LAST-CHANGE.
///
/// `SOURCE_DATE_EPOCH` (reproducible-builds convention) wins when set;
/// otherwise the newest `modified` of the exported requirements is used, so
/// exporting the same requirement files twice yields byte-identical output.
#[cfg(feature = "reqif")]
// REQ: LLR-0009
fn export_timestamp(requirements: &[Requirement]) -> chrono::DateTime<chrono::Utc> {
    if let Some(ts) = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
    {
        return ts;
    }
    requirements
        .iter()
        .map(|r| r.modified)
        .max()
        .unwrap_or_default()
}

/// ReqIF adapter for importing and exporting requirements
pub struct ReqIfAdapter {
    mapping: ReqIfMapping,
    /// Kinds of the target project (default: the built-in kinds).
    kinds: KindSet,
}

impl ReqIfAdapter {
    /// Create with default mapping
    // REQ: LLR-0009
    pub fn new() -> Self {
        Self::with_mapping(ReqIfMapping::default())
    }

    /// Create with custom mapping
    // REQ: LLR-0009
    pub fn with_mapping(mapping: ReqIfMapping) -> Self {
        Self {
            mapping,
            kinds: KindSet::builtin(),
        }
    }

    /// Use the target project's kinds (default: the built-in kinds).
    // REQ: LLR-0039
    pub fn with_kinds(mut self, kinds: KindSet) -> Self {
        self.kinds = kinds;
        self
    }

    /// Convert plain ReqIF spec objects into requirements using the mapping.
    #[cfg(feature = "reqif")]
    // REQ: LLR-0009
    // REQ: LLR-0040
    fn items_to_requirements(&self, items: Vec<ReqIfItem>) -> Result<Vec<Requirement>> {
        // Parent relations reference SPEC-OBJECT identifiers; resolve them to
        // requirement IDs once all objects are known. An object without an
        // ID is an error, not a made-up `REQ-<n>` (follow-up review B14).
        let mut ids_by_identifier: HashMap<&str, String> = HashMap::new();
        for item in &items {
            let id = item
                .attributes
                .get(&self.mapping.id_attribute)
                .filter(|v| !v.is_empty())
                .cloned()
                .ok_or_else(|| {
                    Error::Parse(format!(
                        "ReqIF object '{}' has no '{}' value",
                        item.identifier, self.mapping.id_attribute
                    ))
                })?;
            ids_by_identifier.insert(item.identifier.as_str(), id);
        }

        let mut requirements = Vec::with_capacity(items.len());
        for item in &items {
            let attr = |name: &Option<String>| {
                name.as_ref()
                    .and_then(|n| item.attributes.get(n))
                    .filter(|v| !v.is_empty())
                    .cloned()
            };

            let id = ids_by_identifier[item.identifier.as_str()].clone();
            let title = attr(&self.mapping.title_attribute).unwrap_or_else(|| id.clone());
            let status = attr(&self.mapping.status_attribute)
                .map(|s| self.map_status(&s))
                .unwrap_or(RequirementStatus::Draft);

            let mut req = Requirement::new(id, self.map_type(&item.type_name), title);
            req.text = item
                .attributes
                .get(&self.mapping.text_attribute)
                .cloned()
                .unwrap_or_default();
            req.status = status;
            let mut parents: Vec<String> = attr(&self.mapping.parent_attribute)
                .map(|v| {
                    v.split(',')
                        .map(|p| p.trim().to_string())
                        .filter(|p| !p.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            parents.extend(
                item.parents
                    .iter()
                    .filter_map(|ident| ids_by_identifier.get(ident.as_str()).cloned()),
            );
            req.set_parents(parents);
            // Preserve the external ReqIF identifier for round-trips.
            req.aliases.push(item.identifier.clone());
            requirements.push(req);
        }
        Ok(requirements)
    }

    /// Convert requirements into plain ReqIF spec objects using the mapping.
    #[cfg(feature = "reqif")]
    // REQ: LLR-0009
    // REQ: LLR-0040
    fn requirements_to_items(&self, requirements: &[Requirement]) -> Vec<ReqIfItem> {
        // Reuse an imported ReqIF identifier when present so that re-exports
        // update the same objects in the source tool.
        let identifiers: HashMap<&str, String> = requirements
            .iter()
            .map(|req| {
                let identifier = req
                    .aliases
                    .iter()
                    .find(|a| is_xml_id(a))
                    .cloned()
                    .unwrap_or_else(|| format!("_req_{}", sanitize_xml_id(&req.id)));
                (req.id.as_str(), identifier)
            })
            .collect();

        requirements
            .iter()
            .map(|req| {
                let mut attributes = std::collections::BTreeMap::new();
                attributes.insert(self.mapping.id_attribute.clone(), req.id.clone());
                if let Some(a) = &self.mapping.title_attribute {
                    attributes.insert(a.clone(), req.title.clone());
                }
                attributes.insert(self.mapping.text_attribute.clone(), req.text.clone());
                if let Some(a) = &self.mapping.status_attribute {
                    attributes.insert(a.clone(), req.status.as_str().to_string());
                }
                if let Some(a) = &self.mapping.parent_attribute
                    && !req.parents().is_empty()
                {
                    attributes.insert(a.clone(), req.parents().join(", "));
                }

                // One SPEC-RELATION per parent that is part of the export.
                let parents = if self.mapping.parent_relation.is_some() {
                    req.parents()
                        .into_iter()
                        .filter_map(|p| identifiers.get(p).cloned())
                        .collect()
                } else {
                    Vec::new()
                };

                ReqIfItem {
                    identifier: identifiers[req.id.as_str()].clone(),
                    type_name: self.type_name(req.req_type),
                    attributes,
                    parents,
                }
            })
            .collect()
    }

    /// ReqIF SPEC-OBJECT-TYPE name used on export for a requirement type.
    #[cfg(feature = "reqif")]
    // REQ: LLR-0009
    // REQ: LLR-0038
    fn type_name(&self, req_type: RequirementType) -> String {
        // The mapping file has one field per built-in kind; project-defined
        // kinds are exported under their ID prefix.
        let configured = if req_type == RequirementType::Hlr {
            &self.mapping.hlr_type
        } else if req_type == RequirementType::Llr {
            &self.mapping.llr_type
        } else if req_type == RequirementType::Tst {
            &self.mapping.tst_type
        } else {
            &None
        };
        configured
            .clone()
            .unwrap_or_else(|| req_type.id_prefix().to_string())
    }

    #[cfg(feature = "reqif")]
    // REQ: LLR-0009
    fn import_reqif(&self, path: &Path) -> Result<Vec<Requirement>> {
        use pyo3::prelude::*;

        let path_str = path.to_string_lossy().to_string();
        let items = Python::with_gil(|py| -> PyResult<Vec<ReqIfItem>> {
            let raw = load_bridge(py)?
                .getattr("read")?
                .call1((path_str, self.mapping.parent_relation.clone()))?;
            let mut items = Vec::new();
            for obj in raw.try_iter()? {
                let obj = obj?;
                items.push(ReqIfItem {
                    identifier: obj.get_item("identifier")?.extract()?,
                    type_name: obj.get_item("type_name")?.extract()?,
                    attributes: obj.get_item("attributes")?.extract()?,
                    parents: obj.get_item("parents")?.extract()?,
                });
            }
            Ok(items)
        })
        .map_err(|e| Error::Parse(format!("ReqIF import failed: {e}")))?;

        self.items_to_requirements(items)
    }

    #[cfg(feature = "reqif")]
    // REQ: LLR-0009
    fn export_reqif(&self, requirements: &[Requirement], path: &Path) -> Result<()> {
        use pyo3::prelude::*;
        use pyo3::types::PyDict;

        let items = self.requirements_to_items(requirements);
        let path_str = path.to_string_lossy().to_string();
        let timestamp = export_timestamp(requirements).to_rfc3339();

        Python::with_gil(|py| -> PyResult<()> {
            let py_items = items
                .iter()
                .map(|item| {
                    let dict = PyDict::new(py);
                    dict.set_item("identifier", &item.identifier)?;
                    dict.set_item("type_name", &item.type_name)?;
                    dict.set_item("attributes", &item.attributes)?;
                    dict.set_item("parents", &item.parents)?;
                    Ok(dict)
                })
                .collect::<PyResult<Vec<_>>>()?;
            load_bridge(py)?.getattr("write")?.call1((
                path_str,
                py_items,
                "Requirements",
                timestamp,
                self.mapping.parent_relation.clone(),
            ))?;
            Ok(())
        })
        .map_err(|e| Error::Parse(format!("ReqIF export failed: {e}")))
    }

    /// Map a ReqIF status string to an internal `RequirementStatus`.
    // REQ: LLR-0009
    pub fn map_status(&self, status: &str) -> RequirementStatus {
        let lower = status.to_lowercase();
        if let Some(mapped) = self.mapping.status_mapping.get(&lower) {
            RequirementStatus::from_str(mapped).unwrap_or(RequirementStatus::Draft)
        } else {
            RequirementStatus::from_str(status).unwrap_or(RequirementStatus::Draft)
        }
    }

    /// Map a ReqIF spec-type string to an internal `RequirementType`.
    // REQ: LLR-0009
    ///
    /// A spec type equal to a project kind's prefix or name maps to that kind.
    /// Otherwise the built-in heuristics apply; a result outside the project's
    /// kinds falls back to the project's first implementation kind.
    // REQ: LLR-0039
    pub fn map_type(&self, spec_type: &str) -> RequirementType {
        let upper = spec_type.trim().to_uppercase();
        if let Some(kind) = self
            .kinds
            .kinds()
            .iter()
            .copied()
            .find(|k| k.id_prefix() == upper || k.name().to_uppercase() == upper)
        {
            return kind;
        }
        let guess = self.map_builtin_type(&upper);
        if self.kinds.contains(guess) {
            return guess;
        }
        self.kinds
            .kinds()
            .iter()
            .copied()
            .find(|k| k.def().expects_code())
            .or_else(|| self.kinds.kinds().first().copied())
            .unwrap_or(guess)
    }

    /// Heuristic mapping onto the built-in kinds (mapping file + keywords).
    fn map_builtin_type(&self, upper: &str) -> RequirementType {
        if let Some(t) = &self.mapping.hlr_type
            && upper.contains(&t.to_uppercase())
        {
            return RequirementType::Hlr;
        }
        if let Some(t) = &self.mapping.llr_type
            && upper.contains(&t.to_uppercase())
        {
            return RequirementType::Llr;
        }
        if let Some(t) = &self.mapping.tst_type
            && upper.contains(&t.to_uppercase())
        {
            return RequirementType::Tst;
        }
        if upper.contains("HLR") || upper.contains("HIGH") {
            RequirementType::Hlr
        } else if upper.contains("TST") || upper.contains("TEST") {
            RequirementType::Tst
        } else {
            RequirementType::Llr
        }
    }
}

impl Default for ReqIfAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl RequirementAdapter for ReqIfAdapter {
    fn name(&self) -> &'static str {
        "reqif"
    }

    // REQ: LLR-0009
    fn read(&self, source: &Path) -> Result<Vec<Requirement>> {
        #[cfg(feature = "reqif")]
        {
            if has_reqif_extension(source) {
                return self.import_reqif(source);
            }
            Err(Error::Parse(
                "Source must be a .reqif or .reqifz file".to_string(),
            ))
        }
        #[cfg(not(feature = "reqif"))]
        {
            let _ = source;
            Err(Error::Config(
                "ReqIF support not enabled. Recompile with --features reqif".to_string(),
            ))
        }
    }

    // REQ: LLR-0009
    fn write(&self, requirements: &[Requirement], target: &Path) -> Result<()> {
        #[cfg(feature = "reqif")]
        {
            if !has_reqif_extension(target) {
                return Err(Error::Parse(
                    "Target must be a .reqif or .reqifz file".to_string(),
                ));
            }
            self.export_reqif(requirements, target)
        }
        #[cfg(not(feature = "reqif"))]
        {
            let _ = (requirements, target);
            Err(Error::Config(
                "ReqIF support not enabled. Recompile with --features reqif".to_string(),
            ))
        }
    }

    // REQ: LLR-0009
    fn can_handle(&self, path: &Path) -> bool {
        has_reqif_extension(path)
    }
}
