//! Trace bundle schema (LLR-0045, experimental).
//!
//! A trace bundle reports a node's requirements and verification evidence to
//! the level above. Field order is the serialisation order; every list is
//! sorted by the producer, so equal content serialises to equal bytes.

use crate::models::{Coverage, KindSpec};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Current trace bundle format version.
pub const BUNDLE_VERSION: u32 = 2;

/// A node's trace bundle as written by `req publish`.
// REQ: LLR-0045
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceBundle {
    /// Format version ([`BUNDLE_VERSION`]).
    pub bundle_version: u32,
    /// Namespace of the publishing node.
    pub project_id: String,
    /// Version of the tool that wrote the bundle.
    pub tool_version: String,
    /// Requirement kinds of the node (empty: built-in kinds).
    #[serde(default)]
    pub kinds: Vec<KindSpec>,
    /// Latest commit that changed the repository apart from the bundle file;
    /// `None` outside Git.
    pub commit: Option<String>,
    /// `true` if published with uncommitted changes.
    pub dirty: bool,
    /// Upstream baselines the node traces to, sorted by `id`.
    #[serde(default)]
    pub upstream: Vec<BundleUpstream>,
    /// Bundles of downstream nodes, referenced by hash, sorted by `id`.
    #[serde(default)]
    pub downstream: Vec<BundleDownstream>,
    /// External evidence files referenced by hash, sorted by `path`.
    #[serde(default)]
    pub evidence: Vec<BundleEvidence>,
    /// The node's own requirements, sorted by `id`.
    #[serde(default)]
    pub requirements: Vec<BundleRequirement>,
    /// Coverage figures of the node.
    pub coverage: Coverage,
}

/// One upstream baseline (from `.req/upstream.lock`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleUpstream {
    /// Namespace of the upstream.
    pub id: String,
    /// Upstream commit the baseline was pulled from.
    pub commit: Option<String>,
    /// `true` if the baseline was pulled from uncommitted changes.
    pub dirty: bool,
    /// Baseline hash over all pulled files.
    pub baseline: String,
}

/// One downstream bundle, referenced by the hash of its file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleDownstream {
    /// Namespace of the downstream node.
    pub id: String,
    /// BLAKE3 hash of the downstream bundle file.
    pub bundle: String,
    /// Commit recorded in the downstream bundle.
    pub commit: Option<String>,
}

/// One evidence file (e.g. a test report), referenced by hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleEvidence {
    /// Path relative to the project root (`/`-separated), or the file name
    /// for a file outside the project.
    pub path: String,
    /// BLAKE3 hash of the file.
    pub hash: String,
}

/// One requirement of the publishing node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleRequirement {
    /// Qualified ID (`<project_id>:<ID>`).
    pub id: String,
    /// Kind prefix (e.g. `LLR`).
    pub kind: String,
    /// Lifecycle status.
    pub status: String,
    /// Title.
    pub title: String,
    /// Full text.
    pub text: String,
    /// Content hash (title, text, status) as used for suspect links.
    pub hash: String,
    /// Qualified parent ID → parent hash recorded by the child (`None` if
    /// the link was never confirmed).
    #[serde(default)]
    pub parents: BTreeMap<String, Option<String>>,
    /// Code locations tagged with this requirement, sorted.
    #[serde(default)]
    pub code_refs: Vec<BundleCodeRef>,
    /// Files whose `VERIFIES` tags point at this requirement, sorted.
    #[serde(default)]
    pub verified_in: Vec<String>,
    /// Coverage across this and all lower levels (LLR-0046); `None` for
    /// verification kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep: Option<DeepCoverage>,
}

/// Coverage of a requirement across all levels below it (LLR-0046).
// REQ: LLR-0046
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeepCoverage {
    /// `true` if every refinement path is implemented and verified.
    pub covered: bool,
    /// The paths where coverage is missing, sorted.
    #[serde(default)]
    pub missing: Vec<MissingPath>,
}

/// A refinement path that ends in a node without coverage.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissingPath {
    /// IDs from the reporting requirement down to the failing node.
    pub path: Vec<String>,
    /// Why the last node is not covered.
    pub reason: MissingReason,
}

/// Why a node on a refinement path is not covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingReason {
    /// Neither refined nor implemented in code.
    NotRefined,
    /// Implemented-in-code kind without a code reference.
    NotImplemented,
    /// Implemented but without a `VERIFIES` tag.
    NotVerified,
}

impl MissingReason {
    /// Human-readable form (`"not verified"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            MissingReason::NotRefined => "not refined",
            MissingReason::NotImplemented => "not implemented",
            MissingReason::NotVerified => "not verified",
        }
    }
}

/// One tagged code location.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleCodeRef {
    /// File path relative to the project root (`/`-separated).
    pub file: String,
    /// Line of the tagged item.
    pub line: usize,
    /// End line, if known.
    pub line_end: Option<usize>,
    /// Function or symbol name, if known.
    pub symbol: Option<String>,
}
