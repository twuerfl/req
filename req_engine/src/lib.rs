//! # req_engine — Business logic for the req traceability tool.
//!
//! This crate contains all qualified engine logic:
//! - SQLite cache
//! - Code scanner
//! - Markdown parser
//! - Traceability graph
//! - Format adapters (Markdown, JSON, ReqIF)
//! - Provenance tracking
//! - AI import
//!
//! ## Qualification boundary
//!
//! Together with `req_lib`, this crate forms the qualifiable software
//! component under ISO 26262 / DO-178C tool qualification.
//! No presentation logic (colors, interactive I/O) lives here.
//!
//! ## Usage
//!
//! All operations go through [`ReqEngine`]:
//!
//! ```no_run
//! use req_engine::ReqEngine;
//! use std::path::Path;
//!
//! let engine = ReqEngine::open(Path::new(".")).unwrap();
//! let coverage = engine.coverage().unwrap();
//! println!("LLR implementation: {:.1}%", coverage.llr_implementation_percent());
//! ```

// REQ: LLR-0022
pub mod adapter;
pub mod ai_import;
pub mod approvals;
pub mod audit;
pub mod bundle;
pub mod cache;
pub mod config;
pub mod diff;
pub mod downstream;
pub mod engine;
pub mod error;
pub mod parser;
pub mod proposals;
pub mod provenance;
pub mod scanner;
pub mod suspect;
pub mod trace;
pub mod upstream;

pub use engine::{
    DeepSummary, Fulfilment, FulfilmentState, MigrateResult, ReqEngine, RequirementUpdate,
    ScanResult,
};
pub use error::{Error, Result};
pub use trace::{ImpactResult, OutdatedLink, Severity, TraceGaps, ValidationIssue};

// Re-export req_lib types so dependents need only one import
/// Namespace and ID helpers of the kernel (LLR-0043, LLR-0049).
pub use req_lib::namespace;
pub use req_lib::{
    AiExport, ApprovalEvidence, ApprovalFinding, ApprovalRange, ApprovedChange, AuditBundle,
    CodeRef, Coverage, CriteriaReport, DeepCoverage, FindingSeverity, HostChange,
    IndependenceResult, KindDef, KindRole, KindSet, KindSpec, KindSpecRole, LineCoverageScore,
    Link, LinkType, MissingPath, MissingReason, MutationReport, RangeCommit, Requirement,
    RequirementStatus, RequirementType, Review, SCHEMA_VERSION, TraceBundle, TrivialityReport,
};
