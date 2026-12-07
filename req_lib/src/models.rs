//! Core data models for the requirement traceability system.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub use crate::kinds::{KindDef, KindRole, KindSet, KindSpec, KindSpecRole, RequirementType};

/// Requirement status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RequirementStatus {
    /// Work in progress; not yet reviewed. The default: a missing status is
    /// never read as a decision (code review 2026-12-07, finding 16).
    #[default]
    Draft,
    /// Reviewed and accepted
    Approved,
    /// No longer valid; superseded or removed
    Deprecated,
    /// Reviewed and explicitly not accepted
    Rejected,
}

impl RequirementStatus {
    /// Returns the lowercase string representation (e.g., `"draft"`)
    pub fn as_str(&self) -> &'static str {
        match self {
            RequirementStatus::Draft => "draft",
            RequirementStatus::Approved => "approved",
            RequirementStatus::Deprecated => "deprecated",
            RequirementStatus::Rejected => "rejected",
        }
    }

    /// Parses a string into a `RequirementStatus`; returns `None` for unknown values
    // Intentionally not `std::str::FromStr`: returns `Option` and is part of the
    // qualified public API; changing the signature requires its own LLR.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "draft" => Some(RequirementStatus::Draft),
            "approved" => Some(RequirementStatus::Approved),
            "deprecated" => Some(RequirementStatus::Deprecated),
            "rejected" => Some(RequirementStatus::Rejected),
            _ => None,
        }
    }
}

impl std::fmt::Display for RequirementStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Link type between requirements
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkType {
    /// LLR refines HLR
    Refines,
    /// Code implements LLR
    Implements,
    /// Test verifies LLR
    Verifies,
    /// Generic reference
    References,
}

impl LinkType {
    /// Returns the lowercase string representation (e.g., `"refines"`)
    pub fn as_str(&self) -> &'static str {
        match self {
            LinkType::Refines => "refines",
            LinkType::Implements => "implements",
            LinkType::Verifies => "verifies",
            LinkType::References => "references",
        }
    }
}

impl std::fmt::Display for LinkType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl LinkType {
    /// Parses a string into a `LinkType`; returns `None` for unknown values
    // Intentionally not `std::str::FromStr`: returns `Option` and is part of the
    // qualified public API; changing the signature requires its own LLR.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "refines" => Some(LinkType::Refines),
            "implements" => Some(LinkType::Implements),
            "verifies" => Some(LinkType::Verifies),
            "references" => Some(LinkType::References),
            _ => None,
        }
    }
}

/// A link between requirements or between requirement and code
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    /// Source requirement ID
    pub source: String,
    /// Target requirement ID or code reference
    pub target: String,
    /// Type of link
    pub link_type: LinkType,
}

/// Reference to code implementing a requirement
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeRef {
    /// The requirement ID
    pub req_id: String,
    /// Source file path
    pub file: PathBuf,
    /// Line number where the tag was found
    pub line: usize,
    /// Optional end line (for blocks)
    pub line_end: Option<usize>,
    /// Hash of the code content for change detection
    pub hash: Option<String>,
    /// Optional function/symbol name
    pub symbol: Option<String>,
}

/// The core requirement structure
///
/// This is the universal data format that flows through the "USB bus"
/// architecture. It is format-agnostic and can be converted to/from
/// Markdown, ReqIF, JSON, etc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Requirement {
    /// Unique requirement ID (e.g., "HLR-0001", "LLR-0123")
    pub id: String,
    /// Type of requirement
    #[serde(rename = "type")]
    pub req_type: RequirementType,
    /// Short title/summary
    pub title: String,
    /// Full requirement text
    pub text: String,
    /// Current status
    #[serde(default)]
    pub status: RequirementStatus,
    /// Parent requirement ID (for LLR referencing HLR); the first parent
    /// when a requirement has several (see [`Requirement::parents`]).
    pub parent: Option<String>,
    /// Further parents beyond `parent` (LLR-0040). Serialised only when
    /// non-empty, so single-parent output is unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_parents: Vec<String>,
    /// Content hash of each parent at the time the link was confirmed,
    /// keyed by parent ID (LLR-0041). Serialised only when non-empty.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub parent_hashes: std::collections::BTreeMap<String, String>,
    /// External UUIDs (for ReqIF round-trip)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Additional metadata/attributes (serialised in key order, so exports
    /// are deterministic)
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        serialize_with = "sorted_map"
    )]
    pub attributes: HashMap<String, String>,
    /// Source file where this requirement is stored
    #[serde(skip)]
    pub source_file: Option<PathBuf>,
    /// Creation timestamp
    #[serde(default = "Utc::now", skip_serializing)]
    pub created: DateTime<Utc>,
    /// Last modification timestamp
    #[serde(default = "Utc::now", skip_serializing)]
    pub modified: DateTime<Utc>,
}

impl Requirement {
    // REQ: LLR-0001
    // REQ: LLR-0015
    /// Create a new requirement with the given ID and type
    pub fn new(id: String, req_type: RequirementType, title: String) -> Self {
        Self {
            id,
            req_type,
            title,
            text: String::new(),
            status: RequirementStatus::Draft,
            parent: None,
            additional_parents: Vec::new(),
            parent_hashes: std::collections::BTreeMap::new(),
            aliases: Vec::new(),
            attributes: HashMap::new(),
            source_file: None,
            created: Utc::now(),
            modified: Utc::now(),
        }
    }

    /// All parents in order: `parent` first, then `additional_parents`.
    // REQ: LLR-0040
    pub fn parents(&self) -> Vec<&str> {
        self.parent
            .iter()
            .chain(self.additional_parents.iter())
            .map(String::as_str)
            .collect()
    }

    /// Replace all parents; duplicates are dropped, order is kept.
    // REQ: LLR-0040
    pub fn set_parents(&mut self, parents: Vec<String>) {
        let mut unique: Vec<String> = Vec::new();
        for p in parents {
            if !unique.contains(&p) {
                unique.push(p);
            }
        }
        let mut iter = unique.into_iter();
        self.parent = iter.next();
        self.additional_parents = iter.collect();
    }

    /// Parse requirement ID and extract type and number
    pub fn parse_id(id: &str) -> Option<(RequirementType, u32)> {
        let parts: Vec<&str> = id.split('-').collect();
        if parts.len() != 2 {
            return None;
        }

        let req_type = RequirementType::from_str(parts[0])?;
        let number: u32 = parts[1].parse().ok()?;

        Some((req_type, number))
    }

    /// Generate a new requirement ID with the next available number
    // REQ: LLR-0039
    pub fn generate_id(req_type: RequirementType, existing_ids: &[String]) -> String {
        let prefix = req_type.id_prefix();
        // Match `<prefix>-` exactly, so kind `S` does not count `SW-0003`.
        let max_num = existing_ids
            .iter()
            .filter_map(|id| {
                id.strip_prefix(prefix)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .and_then(|n| n.parse::<u32>().ok())
            })
            .max()
            .unwrap_or(0);

        format!("{}-{:04}", prefix, max_num + 1)
    }
}

impl std::fmt::Display for Requirement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.id, self.title)
    }
}

/// Coverage statistics for a set of requirements
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    /// Total HLR count
    pub hlr_total: usize,
    /// HLR with at least one LLR child
    pub hlr_with_llr: usize,
    /// Total LLR count
    pub llr_total: usize,
    /// LLR with code implementation
    pub llr_implemented: usize,
    /// LLR with tests
    pub llr_tested: usize,
    /// Code files without any requirement tag
    pub orphan_code: usize,
}

impl Coverage {
    /// Percentage of HLRs that have at least one LLR child
    pub fn hlr_coverage_percent(&self) -> f64 {
        if self.hlr_total == 0 {
            return 100.0;
        }
        (self.hlr_with_llr as f64 / self.hlr_total as f64) * 100.0
    }

    /// Percentage of LLRs that have at least one code reference
    pub fn llr_implementation_percent(&self) -> f64 {
        if self.llr_total == 0 {
            return 100.0;
        }
        (self.llr_implemented as f64 / self.llr_total as f64) * 100.0
    }

    /// Percentage of LLRs that have at least one test reference
    pub fn llr_test_percent(&self) -> f64 {
        if self.llr_total == 0 {
            return 100.0;
        }
        (self.llr_tested as f64 / self.llr_total as f64) * 100.0
    }
}

// BEGIN-REQ: LLR-0014
/// Current schema version for exports
pub const SCHEMA_VERSION: &str = "1.0.0";

/// AI Export format for LLM consumption
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiExport {
    /// Schema version for migration support
    pub schema_version: String,
    /// Tool version that created this export
    pub tool_version: String,
    /// All requirements
    pub requirements: Vec<Requirement>,
    /// All trace links
    pub links: Vec<Link>,
    /// All code references
    pub code_refs: Vec<CodeRef>,
    /// Coverage summary
    pub coverage: Coverage,
    /// Export timestamp (not serialised — wall-clock value breaks determinism)
    #[serde(skip_serializing)]
    pub exported_at: DateTime<Utc>,
}

impl AiExport {
    /// Constructs a new `AiExport` snapshot with the current timestamp
    pub fn new(
        requirements: Vec<Requirement>,
        links: Vec<Link>,
        code_refs: Vec<CodeRef>,
        coverage: Coverage,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION.to_string(),
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            requirements,
            links,
            code_refs,
            coverage,
            exported_at: Utc::now(),
        }
    }
}
// END-REQ: LLR-0014

/// Serialise a map in key order (deterministic output, LLR-0045 / HLR-0016).
// REQ: LLR-0051
fn sorted_map<S: serde::Serializer>(
    map: &HashMap<String, String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let sorted: std::collections::BTreeMap<&String, &String> = map.iter().collect();
    sorted.serialize(serializer)
}
