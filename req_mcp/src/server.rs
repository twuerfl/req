//! MCP server handler for `req` engine operations.
//!
//! Exposes all `ReqEngine` operations as Model Context Protocol tools and
//! resources using the `rmcp` v1.3 SDK.

use crate::error::engine_err;
use req_engine::ai_import::ImportOptions;
use req_engine::{ReqEngine, RequirementStatus};
use rmcp::model::{CallToolResult, Content, ErrorData};
use rmcp::{
    RoleServer, ServerHandler,
    handler::server::router::tool::ToolRouter,
    handler::server::wrapper::Parameters,
    model::{
        Annotated, Implementation, ListResourceTemplatesResult, ListResourcesResult,
        PaginatedRequestParams, RawResource, RawResourceTemplate, ReadResourceRequestParams,
        ReadResourceResult, ResourceContents, ServerCapabilities, ServerInfo,
    },
    schemars::{self, JsonSchema},
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// ── Input parameter structs ────────────────────────────────────────────────

/// Input for `req_scan`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ScanInput {
    /// Clear the cache before scanning (default: false)
    #[serde(default)]
    pub clear: bool,
}

/// Input for `req_trace` and `req_impact`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct IdInput {
    /// Requirement ID to operate on (e.g. `"LLR-0001"`)
    pub id: String,
}

/// Input for `req_list`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ListInput {
    /// Filter by requirement type: `"hlr"`, `"llr"`, or `"tst"`
    pub r#type: Option<String>,
    /// Filter by status: `"draft"`, `"approved"`, `"deprecated"`, `"rejected"`
    pub status: Option<String>,
}

/// Input for `req_export`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ExportInput {
    /// Export format: `"json"` (default), `"ai-context"`, or `"markdown"`
    #[serde(default = "default_format")]
    pub format: String,
    /// Export a single requirement by ID (optional). If omitted, all are exported.
    #[serde(default)]
    pub id: Option<String>,
}

fn default_format() -> String {
    "json".to_string()
}

/// Input for `req_audit_coverage` and `req_audit_mutation`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AuditCoverageInput {
    /// Path to the `cargo llvm-cov --json` report file
    pub report: String,
}

/// Input for `req_create_requirement`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CreateRequirementInput {
    /// Requirement type: `"hlr"`, `"llr"`, or `"tst"`
    pub r#type: String,
    /// Requirement title
    pub title: String,
    /// Parent requirement ID (required for LLR; optional otherwise)
    #[serde(default)]
    pub parent: Option<String>,
    /// Status: only `"draft"` (default) is accepted via MCP (LLR-0048)
    #[serde(default = "default_status")]
    pub status: String,
}

fn default_status() -> String {
    "draft".to_string()
}

/// Input for `req_diff`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DiffInput {
    /// Git reference to compare the requirement files with (e.g. `"origin/main"`)
    pub git_ref: String,
}

/// Input for `req_pull`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct PullInput {
    /// Upstream ID to pull (default: all configured upstreams)
    #[serde(default)]
    pub id: Option<String>,
    /// Pull even if the upstream has uncommitted changes
    #[serde(default)]
    pub allow_dirty: bool,
}

/// Input for `req_collect`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CollectInput {
    /// Downstream ID to collect (default: all configured downstreams)
    #[serde(default)]
    pub id: Option<String>,
}

/// Input for `req_remove`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RemoveInput {
    /// Requirement ID to remove (e.g. `"LLR-0042"`)
    pub id: String,
    /// Purge cache entries only — do not delete the `.md` file
    #[serde(default)]
    pub cache_only: bool,
    /// Skip dependency check (remove even if children or code refs exist)
    #[serde(default)]
    pub force: bool,
}

/// Input for `req_check` (LLR-0061).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct CheckInput {
    /// Optional rules as in `req check --fail-on`: `"suspect"`,
    /// `"outdated"`, `"unapproved"`, `"approval-with-code"` (needs `diff`).
    /// With rules, the result is `{ "issues": [...], "violations": [...] }`;
    /// without, the list of issues.
    #[serde(default)]
    pub fail_on: Option<Vec<String>>,
    /// Git reference to compare with, as in `req check --diff`.
    #[serde(default)]
    pub diff: Option<String>,
}

/// Input for `req_propose_change` (LLR-0061).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ProposeInput {
    /// The requirement to change, e.g. `"LLR-0007"`.
    pub id: String,
    /// Proposed title.
    #[serde(default)]
    pub title: Option<String>,
    /// Proposed text (everything after the frontmatter).
    #[serde(default)]
    pub text: Option<String>,
    /// Proposed status: `"approved"`, `"deprecated"` or `"rejected"`.
    #[serde(default)]
    pub status: Option<String>,
    /// Proposed list of parents (replaces the current one).
    #[serde(default)]
    pub parents: Option<Vec<String>>,
    /// Why the change is proposed; required.
    pub rationale: String,
}

/// Input for `req_publish`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct PublishInput {
    /// Bundle file name in `.req/bundle/` (default: `<project_id>.json`)
    #[serde(default)]
    pub output: Option<String>,
    /// Evidence files (e.g. test reports) to reference by hash, relative to the project root
    #[serde(default)]
    pub evidence: Vec<String>,
    /// Publish despite uncommitted changes (recorded in the bundle)
    #[serde(default)]
    pub allow_dirty: bool,
}

/// Input for `req_import`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ImportInput {
    /// Path to the file to import
    pub input: String,
    /// Import format: `"markdown"` (default) or `"json"`
    #[serde(default = "default_import_format")]
    pub format: String,
    /// Origin identifier for audit trail (e.g. `"DOORS-project-X"`)
    #[serde(default)]
    pub provenance: Option<String>,
}

fn default_import_format() -> String {
    "markdown".to_string()
}

/// Input for `req_import_ai`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ImportAiInput {
    /// Path to the AI suggestions JSON file
    pub input: String,
    /// Preview without writing to disk/cache (dry run)
    #[serde(default)]
    pub dry_run: bool,
    /// Origin identifier stored as provenance attribute
    #[serde(default)]
    pub provenance: Option<String>,
}

/// Input for `req_migrate`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct MigrateInput {
    /// Ignored: via MCP, migrate is always a preview (LLR-0048)
    #[serde(default)]
    pub dry_run: bool,
}

/// Input for `req_audit_triviality` and `req_audit_independence`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct OptionalIdInput {
    /// Restrict to a single LLR ID (optional; default: all)
    #[serde(default)]
    pub id: Option<String>,
}

/// Input for `req_audit_mutation`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AuditMutationInput {
    /// Path to the `cargo mutants --json` report file
    pub report: String,
}

/// Input for `req_audit_export_context`
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct AuditExportContextInput {
    /// LLR ID to bundle
    pub id: String,
    /// Path to a `cargo mutants --json` report (optional)
    #[serde(default)]
    pub mutation: Option<String>,
    /// Path to a `cargo llvm-cov --json` report (optional)
    #[serde(default)]
    pub coverage: Option<String>,
}

// ── Server struct ──────────────────────────────────────────────────────────

/// MCP server exposing `req` engine operations as tools and resources.
#[derive(Clone)]
pub struct ReqServer {
    engine: Arc<Mutex<ReqEngine>>,
    tool_router: ToolRouter<Self>,
}

impl ReqServer {
    /// Construct a new server wrapping the given engine.
    pub fn new(engine: ReqEngine) -> Self {
        Self {
            engine: Arc::new(Mutex::new(engine)),
            tool_router: Self::tool_router(),
        }
    }

    /// Lock the engine and run a closure, converting errors to `ErrorData`.
    fn with_engine<T, F>(&self, f: F) -> Result<T, ErrorData>
    where
        F: FnOnce(&ReqEngine) -> req_engine::Result<T>,
    {
        let guard = self
            .engine
            .lock()
            .map_err(|_| ErrorData::internal_error("engine mutex poisoned", None))?;
        f(&guard).map_err(engine_err)
    }

    /// Resolve an MCP path parameter: relative paths are taken from the
    /// project root, and the result must lie inside the project (LLR-0049).
    // REQ: LLR-0049
    fn project_path(&self, path: &str) -> Result<PathBuf, ErrorData> {
        let base = self.with_engine(|e| Ok(e.base.clone()))?;
        let joined = base.join(path);
        // Resolved with symbolic links: a link inside the project that points
        // elsewhere is outside the project.
        if !req_engine::bundle::is_within(&joined, &base) {
            return Err(ErrorData::invalid_params(
                format!("refused: '{path}' is outside the project"),
                None,
            ));
        }
        Ok(req_engine::bundle::resolve_real(&joined))
    }

    /// A proposal with the diff of `req_view` (or why there is none).
    fn proposal_entry(
        e: &ReqEngine,
        p: req_engine::proposals::Proposal,
    ) -> req_engine::Result<serde_json::Value> {
        let diff = match e.proposal_preview(&p.name) {
            Ok((old, new)) => serde_json::to_value(req_view::diff(&old, &new))?,
            Err(err) => serde_json::json!({ "error": err.to_string() }),
        };
        let mut v = serde_json::to_value(&p)?;
        v["diff"] = diff;
        Ok(v)
    }

    /// Serialize a value to pretty JSON, mapping errors to ErrorData.
    fn to_json<T: Serialize>(value: &T) -> Result<String, ErrorData> {
        serde_json::to_string_pretty(value)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }
}

// ── Tool implementations ───────────────────────────────────────────────────

// REQ: LLR-0025
#[tool_router]
impl ReqServer {
    /// Scan source directories for REQ tags and update the traceability cache.
    #[tool(description = "Scan source directories for REQ tags and update the traceability cache")]
    pub fn req_scan(
        &self,
        Parameters(input): Parameters<ScanInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| e.scan(None, input.clear))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Get requirement coverage statistics.
    #[tool(
        description = "Get coverage statistics: HLR→LLR coverage, LLR implementation and test coverage percentages"
    )]
    pub fn req_coverage(&self) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| {
            e.scan(None, false)?;
            e.coverage()
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Find all traceability gaps (including import staleness).
    #[tool(
        description = "Find all traceability gaps: HLRs without LLRs, LLRs without code refs, undefined IDs, import staleness, etc."
    )]
    pub fn req_gaps(&self) -> Result<CallToolResult, ErrorData> {
        let (gaps, without_tests) = self.with_engine(|e| {
            e.scan(None, false)?;
            Ok((e.gaps_full()?, e.requirements_without_tests()?))
        })?;
        // As `req gaps -f json` (LLR-0053, LLR-0061).
        let mut json = serde_json::to_value(&gaps)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        json["llr_without_tests"] = serde_json::json!(without_tests);
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &json,
        )?)]))
    }

    /// Validate all traceability links and return any issues.
    #[tool(
        description = "Validate all requirement links and return a list of errors and warnings. With fail_on rules (suspect, outdated, unapproved, approval-with-code), also return their violations, as req check --fail-on does"
    )]
    // REQ: LLR-0050
    // REQ: LLR-0061
    pub fn req_check(
        &self,
        Parameters(input): Parameters<CheckInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let rules: Vec<req_engine::engine::FailOnRule> = input
            .fail_on
            .iter()
            .flatten()
            .map(|r| {
                serde_json::from_value(serde_json::Value::String(r.clone())).map_err(|_| {
                    ErrorData::invalid_params(format!("unknown fail_on rule '{r}'"), None)
                })
            })
            .collect::<Result<_, _>>()?;
        // Check the repository, not a possibly stale cache (LLR-0050).
        let (issues, violations) = self.with_engine(|e| {
            e.scan(None, false)?;
            let issues = e.validate()?;
            let diff = input
                .diff
                .as_deref()
                .map(|r| e.diff_against(r))
                .transpose()?;
            let violations = e.rule_violations(&rules, diff.as_ref())?;
            Ok((issues, violations))
        })?;
        let json = if input.fail_on.is_some() {
            Self::to_json(&serde_json::json!({ "issues": issues, "violations": violations }))?
        } else {
            Self::to_json(&issues)?
        };
        Ok(CallToolResult::success(vec![Content::text(json)]))
    }

    /// Propose a change to an existing requirement (LLR-0060, LLR-0061).
    #[tool(
        description = "Propose a change (title, text, status, parents) to an existing requirement. The requirement does not change: a proposal is stored for a person to review and accept or reject in the CLI or GUI. Returns the proposal and its diff."
    )]
    // REQ: LLR-0061
    pub fn req_propose_change(
        &self,
        Parameters(input): Parameters<ProposeInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let status = input
            .status
            .as_deref()
            .map(|s| {
                RequirementStatus::from_str(s)
                    .ok_or_else(|| ErrorData::invalid_params(format!("unknown status '{s}'"), None))
            })
            .transpose()?;
        let change = req_engine::proposals::ProposedChange {
            title: input.title,
            text: input.text,
            status,
            parents: input.parents,
        };
        let entry = self.with_engine(|e| {
            let p = e.propose_change(&input.id, &change, &input.rationale, "mcp")?;
            Self::proposal_entry(e, p)
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &entry,
        )?)]))
    }

    /// The open proposals with their diffs (LLR-0061).
    #[tool(
        description = "List the open change proposals with their diffs and whether they are stale. Accepting or rejecting is a person's decision and not offered here."
    )]
    // REQ: LLR-0061
    pub fn req_proposals(&self) -> Result<CallToolResult, ErrorData> {
        let list = self.with_engine(|e| {
            e.proposals()?
                .into_iter()
                .map(|p| Self::proposal_entry(e, p))
                .collect::<req_engine::Result<Vec<_>>>()
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &list,
        )?)]))
    }

    /// Pull upstream baselines (LLR-0044).
    #[tool(
        description = "Pull the configured upstream baselines (local paths, no network) into requirements/external/ and update .req/upstream.lock"
    )]
    // REQ: LLR-0044
    pub fn req_pull(
        &self,
        Parameters(input): Parameters<PullInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| e.pull(input.id.as_deref(), input.allow_dirty))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Collect downstream trace bundles (LLR-0046).
    #[tool(
        description = "Collect the trace bundles of the configured downstream projects (local paths, no network) into .req/downstream/, verify their hash chain and update .req/downstream.lock; reports outdated baselines and links"
    )]
    // REQ: LLR-0046
    pub fn req_collect(
        &self,
        Parameters(input): Parameters<CollectInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| e.collect(input.id.as_deref()))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Write the trace bundle (LLR-0045).
    #[tool(
        description = "Write this project's trace bundle (requirements, upstream links, code refs, coverage, commit, upstream baseline hashes, downstream bundle hashes) to .req/bundle/<project_id>.json; deterministic, no network"
    )]
    // REQ: LLR-0045
    pub fn req_publish(
        &self,
        Parameters(input): Parameters<PublishInput>,
    ) -> Result<CallToolResult, ErrorData> {
        // `.req/bundle` may be a symbolic link: it must still lead into the
        // project, also for the default name (follow-up review 2, R2).
        let base = self.with_engine(|e| Ok(e.base.clone()))?;
        if !req_engine::bundle::is_within(&base.join(".req").join("bundle"), &base) {
            return Err(ErrorData::invalid_params(
                "refused: .req/bundle leads outside the project".to_string(),
                None,
            ));
        }
        // Via MCP a bundle goes to `.req/bundle/<name>.json` only (LLR-0049).
        let output = match input.output.as_deref() {
            None => None,
            Some(name) => {
                let stem = name.strip_suffix(".json").unwrap_or(name);
                if !req_engine::namespace::is_safe_id(stem) {
                    return Err(ErrorData::invalid_params(
                        format!(
                            "refused: '{name}' is not a bundle file name \
                             (via MCP bundles are written to .req/bundle/<name>.json)"
                        ),
                        None,
                    ));
                }
                Some(
                    base.join(".req")
                        .join("bundle")
                        .join(format!("{stem}.json")),
                )
            }
        };
        let evidence = input
            .evidence
            .iter()
            .map(|p| self.project_path(p))
            .collect::<Result<Vec<_>, _>>()?;
        let result = self.with_engine(|e| {
            let opts = req_engine::bundle::PublishOptions {
                output,
                evidence,
                allow_dirty: input.allow_dirty,
                // Approval evidence needs network access; not offered via MCP.
                approvals: None,
            };
            e.publish(&opts)
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Requirement changes since a Git reference (LLR-0042).
    #[tool(
        description = "Compare requirement files with a Git reference: status transitions, added/removed requirements, changed approved requirements, approvals and changed source files (read-only, local git)"
    )]
    // REQ: LLR-0042
    pub fn req_diff(
        &self,
        Parameters(input): Parameters<DiffInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| e.diff_against(&input.git_ref))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Get the full trace tree for a single requirement.
    #[tool(
        description = "Get the full trace tree (parents, children, code refs, tests) for a requirement ID"
    )]
    pub fn req_trace(
        &self,
        Parameters(input): Parameters<IdInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| {
            e.scan(None, false)?;
            e.trace_tree(&input.id)
        })?;
        Ok(CallToolResult::success(vec![Content::text(result)]))
    }

    /// Run impact analysis for a requirement.
    #[tool(
        description = "Impact analysis: given a requirement ID, return all affected requirements, files, and tests"
    )]
    pub fn req_impact(
        &self,
        Parameters(input): Parameters<IdInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| {
            e.scan(None, false)?;
            e.impact(&input.id)
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// List requirements, optionally filtered by type and/or status.
    #[tool(
        description = "List requirements filtered by type (hlr/llr/tst) and/or status (draft/approved/deprecated/rejected)"
    )]
    pub fn req_list(
        &self,
        Parameters(input): Parameters<ListInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let (mut reqs, fulfilment) = self.with_engine(|e| {
            e.scan(None, false)?;
            let type_filter = input.r#type.as_deref().and_then(|t| e.kinds().parse(t));
            Ok((e.list_requirements(type_filter)?, e.fulfilment()?))
        })?;
        if let Some(status_str) = &input.status {
            let s = status_str.to_lowercase();
            reqs.retain(|r| r.status.as_str() == s);
        }
        // Each requirement with its fulfilment state (LLR-0058, LLR-0061).
        let list: Vec<serde_json::Value> = reqs
            .iter()
            .map(|r| {
                let mut v = serde_json::to_value(r).unwrap_or_default();
                if let Some(f) = fulfilment.get(&r.id) {
                    v["fulfilment"] = serde_json::to_value(f).unwrap_or_default();
                }
                v
            })
            .collect();
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &list,
        )?)]))
    }

    /// Export requirements in the requested format.
    #[tool(
        description = "Export requirements as JSON, ai-context, or markdown. Optional `id` exports a single requirement."
    )]
    pub fn req_export(
        &self,
        Parameters(input): Parameters<ExportInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| e.export(&input.format, input.id.as_deref()))?;
        Ok(CallToolResult::success(vec![Content::text(result)]))
    }

    // REQ: LLR-0025
    /// Parse a `cargo llvm-cov --json` report and return per-LLR line-hit scores.
    #[tool(
        description = "Parse a cargo llvm-cov --json report and return per-LLR/TST line-hit percentages. Pass the path to the JSON file produced by `cargo llvm-cov --json --output-path <file>`."
    )]
    pub fn req_audit_coverage(
        &self,
        Parameters(input): Parameters<AuditCoverageInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let report_path = self.project_path(&input.report)?;
        let scores = self.with_engine(|e| e.audit_coverage(&report_path))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &scores,
        )?)]))
    }

    /// Create a new requirement (HLR/LLR/TST) on disk and in the cache.
    #[tool(
        description = "Propose a new requirement as draft. Requires type (hlr/llr/tst), title and optional parent ID; `status` must be draft (approving is a decision for a person). Returns the created Requirement as JSON."
    )]
    // REQ: LLR-0048
    pub fn req_create_requirement(
        &self,
        Parameters(input): Parameters<CreateRequirementInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let kinds = self.with_engine(|e| Ok(e.kinds().clone()))?;
        let req_type = kinds.parse(&input.r#type).ok_or_else(|| {
            ErrorData::invalid_params(format!("unknown requirement type: {}", input.r#type), None)
        })?;
        let status = RequirementStatus::from_str(&input.status).ok_or_else(|| {
            ErrorData::invalid_params(format!("unknown status: {}", input.status), None)
        })?;
        // AI assistants propose; status decisions are a person's.
        if status != RequirementStatus::Draft {
            return Err(ErrorData::invalid_params(
                format!(
                    "refused: requirements created via MCP are draft; setting '{}' is a decision for a person",
                    input.status
                ),
                None,
            ));
        }
        let req = self.with_engine(|e| {
            e.create_requirement(req_type, &input.title, input.parent.as_deref(), status)
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &req,
        )?)]))
    }

    /// Remove a requirement from disk and/or the cache.
    #[tool(
        description = "Remove a draft requirement by ID (requirements that are not draft can only be removed by a person). `cache_only` purges cache entries without deleting the .md file; the next scan reloads it while the file exists. `force` skips the dependent-check. Returns the RemoveResult as JSON."
    )]
    // REQ: LLR-0048
    pub fn req_remove(
        &self,
        Parameters(input): Parameters<RemoveInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result =
            self.with_engine(|e| e.remove_draft(&input.id, input.cache_only, input.force))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Import requirements from a Markdown or JSON file.
    #[tool(
        description = "Import requirements from a file as drafts. Creates new requirements and updates existing draft ones; an import touching a requirement that is not draft is refused as a whole. `format` is markdown (default) or json. Optional `provenance` records the origin for audit trails. Returns the imported requirements as JSON."
    )]
    // REQ: LLR-0048
    pub fn req_import(
        &self,
        Parameters(input): Parameters<ImportInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = self.project_path(&input.input)?;
        let reqs = self
            .with_engine(|e| e.import_drafts(&path, &input.format, input.provenance.as_deref()))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &reqs,
        )?)]))
    }

    /// Import AI-generated requirement suggestions (forced to draft status).
    #[tool(
        description = "Import AI-generated requirement suggestions from a JSON file. All imported requirements are forced to draft status. `dry_run` validates without writing. Returns the ImportResult as JSON."
    )]
    pub fn req_import_ai(
        &self,
        Parameters(input): Parameters<ImportAiInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = self.project_path(&input.input)?;
        let suggestions = req_engine::ai_import::load_suggestions(&path).map_err(engine_err)?;
        let options = ImportOptions {
            dry_run: input.dry_run,
            provenance: input.provenance.clone(),
            source_path: Some(path),
        };
        let result = self.with_engine(|e| e.import_ai(suggestions, options))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Upgrade requirement files to the current schema format.
    #[tool(
        description = "Preview which requirement files `req migrate` would rewrite to the current schema format (always a dry run via MCP: rewriting files, including approved ones, is done by a person with the CLI). Returns the MigrateResult as JSON."
    )]
    // REQ: LLR-0048
    pub fn req_migrate(
        &self,
        Parameters(input): Parameters<MigrateInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let _ = input.dry_run; // MCP proposes: preview only (LLR-0048)
        let result = self.with_engine(|e| e.migrate(true))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Run static triviality detection across all code refs for one LLR, or all LLRs.
    #[tool(
        description = "Detect hollow/trivial implementations via static analysis. Optional `id` restricts to a single LLR. Returns an array of TrivialityReport as JSON."
    )]
    pub fn req_audit_triviality(
        &self,
        Parameters(input): Parameters<OptionalIdInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let reports = self.with_engine(|e| e.audit_triviality(input.id.as_deref()))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &reports,
        )?)]))
    }

    /// Build an acceptance-criterion linkage report for a single LLR.
    #[tool(
        description = "Check acceptance criterion linkage for an LLR. Returns a CriteriaReport with each criterion's linked status and test location as JSON."
    )]
    pub fn req_audit_criteria(
        &self,
        Parameters(input): Parameters<IdInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let report = self.with_engine(|e| e.audit_criteria(&input.id))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &report,
        )?)]))
    }

    /// Parse a `cargo mutants --json` report and return per-LLR mutation scores.
    #[tool(
        description = "Parse a cargo mutants --json report and return per-LLR mutation scores (caught/missed/score_percent). Pass the path to the JSON file."
    )]
    pub fn req_audit_mutation(
        &self,
        Parameters(input): Parameters<AuditMutationInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let report_path = self.project_path(&input.report)?;
        let report = self.with_engine(|e| e.audit_mutation(&report_path))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &report,
        )?)]))
    }

    /// Export a full audit bundle for one LLR for LLM review.
    #[tool(
        description = "Build a full AuditBundle for one LLR containing implementation/test spans, triviality findings, optional mutation and coverage scores, and a prompt hint for an external LLM reviewer. Returns the AuditBundle as JSON."
    )]
    pub fn req_audit_export_context(
        &self,
        Parameters(input): Parameters<AuditExportContextInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let mutation_path = input
            .mutation
            .as_deref()
            .map(|p| self.project_path(p))
            .transpose()?;
        let coverage_path = input
            .coverage
            .as_deref()
            .map(|p| self.project_path(p))
            .transpose()?;
        let bundle = self.with_engine(|e| {
            e.audit_export(
                &input.id,
                mutation_path.as_deref(),
                coverage_path.as_deref(),
            )
        })?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &bundle,
        )?)]))
    }

    /// Check author independence between implementation and test spans.
    #[tool(
        description = "Check author independence between implementation (REQ:) and test (VERIFIES:) spans for one LLR (optional `id`) or all. Requires the git feature for blame data. Returns the IndependenceResult as JSON."
    )]
    pub fn req_audit_independence(
        &self,
        Parameters(input): Parameters<OptionalIdInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let result = self.with_engine(|e| e.audit_independence(input.id.as_deref()))?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &result,
        )?)]))
    }

    /// Validate that all requirements have valid provenance.
    #[tool(
        description = "List requirement files without tool provenance (no `tool_version` in the frontmatter, i.e. created or rewritten outside the tool). Returns an array of provenance violations (req_id, file, reason) as JSON."
    )]
    pub fn req_check_provenance(&self) -> Result<CallToolResult, ErrorData> {
        let violations = self.with_engine(|e| e.check_provenance())?;
        Ok(CallToolResult::success(vec![Content::text(Self::to_json(
            &violations,
        )?)]))
    }

    /// Initialise a new requirements project structure (no-op if already initialised).
    #[tool(
        description = "Initialise a new requirements project in the configured base directory. Creates .req/ and requirements/ structure. Returns a status message; no-op if already initialised."
    )]
    pub fn req_init(&self) -> Result<CallToolResult, ErrorData> {
        let base = {
            let guard = self
                .engine
                .lock()
                .map_err(|_| ErrorData::internal_error("engine mutex poisoned", None))?;
            guard.base.clone()
        };
        if req_engine::config::is_initialized(&base) {
            return Ok(CallToolResult::success(vec![Content::text(
                serde_json::json!({
                    "initialized": true,
                    "base": base.to_string_lossy(),
                    "message": "Project already initialized"
                })
                .to_string(),
            )]));
        }
        ReqEngine::init(&base, None).map_err(engine_err)?;
        Ok(CallToolResult::success(vec![Content::text(
            serde_json::json!({
                "initialized": true,
                "base": base.to_string_lossy(),
                "message": "Project initialized"
            })
            .to_string(),
        )]))
    }
}

// ── ServerHandler + resource dispatch ─────────────────────────────────────

#[tool_handler]
impl ServerHandler for ReqServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(
            "req-mcp-server",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "req MCP server: full requirement lifecycle and traceability. \
             Create, list, remove, import, and export requirements; scan code tags; \
             query coverage, gaps, trace trees, and impact analysis; run AI-output \
             integrity audits (triviality, criteria, mutation, coverage, independence, \
             export-context); check provenance; and migrate schema. \
             The project must be initialized with `req init` in the working directory.",
        )
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let resources = vec![
            Annotated::new(RawResource::new("req://coverage", "coverage"), None),
            Annotated::new(RawResource::new("req://gaps", "gaps"), None),
            Annotated::new(
                RawResource::new("req://requirements/hlr", "requirements/hlr"),
                None,
            ),
            Annotated::new(
                RawResource::new("req://requirements/llr", "requirements/llr"),
                None,
            ),
            Annotated::new(
                RawResource::new("req://requirements/tst", "requirements/tst"),
                None,
            ),
        ];
        Ok(ListResourcesResult {
            resources,
            meta: None,
            next_cursor: None,
        })
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        let templates = vec![Annotated::new(
            RawResourceTemplate::new("req://requirements/{type}/{id}", "requirements/{type}/{id}"),
            None,
        )];
        Ok(ListResourceTemplatesResult {
            resource_templates: templates,
            meta: None,
            next_cursor: None,
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResult, ErrorData> {
        let uri = request.uri.as_str();
        let json = self.dispatch_resource_pub(uri)?;
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(json, uri).with_mime_type("application/json"),
        ]))
    }
}

impl ReqServer {
    /// Dispatch a resource URI to the appropriate engine call, returning JSON.
    pub fn dispatch_resource_pub(&self, uri: &str) -> Result<String, ErrorData> {
        match uri {
            "req://coverage" => {
                let cov = self.with_engine(|e| {
                    e.scan(None, false)?;
                    e.coverage()
                })?;
                Self::to_json(&cov)
            }
            "req://gaps" => {
                let gaps = self.with_engine(|e| {
                    e.scan(None, false)?;
                    e.gaps_full()
                })?;
                Self::to_json(&gaps)
            }
            _ if uri.starts_with("req://requirements/") => {
                let rest = &uri["req://requirements/".len()..];
                let parts: Vec<&str> = rest.splitn(2, '/').collect();
                let kinds = self.with_engine(|e| Ok(e.kinds().clone()))?;
                let type_filter = kinds.parse(parts[0]).ok_or_else(|| {
                    ErrorData::invalid_params(
                        format!("unknown requirement type: {}", parts[0]),
                        None,
                    )
                })?;
                let reqs = self.with_engine(|e| e.list_requirements(Some(type_filter)))?;
                if parts.len() == 2 {
                    let id = parts[1];
                    let req = reqs.into_iter().find(|r| r.id == id).ok_or_else(|| {
                        ErrorData::invalid_params(format!("requirement not found: {id}"), None)
                    })?;
                    Self::to_json(&req)
                } else {
                    Self::to_json(&reqs)
                }
            }
            _ => Err(ErrorData::invalid_params(
                format!("unknown resource URI: {uri}"),
                None,
            )),
        }
    }
}
