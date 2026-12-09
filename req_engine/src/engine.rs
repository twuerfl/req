//! The `ReqEngine` — single public API surface for all engine operations.
//!
//! This is the qualification boundary: all business logic passes through
//! this struct. The CLI and MCP server are thin shells over this API.

use crate::adapter::{JsonAdapter, MarkdownAdapter, RequirementAdapter};
use crate::ai_import::{AiSuggestions, ImportOptions, ImportResult};
use crate::audit::{coverage_map, independence, mutation, triviality};
use crate::cache::Cache;
use crate::config::{self, Config};
use crate::scanner::CodeScanner;
use crate::trace::{ImpactResult, TraceGaps, TraceGraph, ValidationIssue};
use crate::{Error, Result};
use req_lib::{
    AUDIT_PROMPT_HINT, AUDIT_SCHEMA_VERSION, AiExport, AuditBundle, AuditCriterion, CodeRef,
    Coverage, CriteriaReport, CriterionStatus, IndependenceResult, LineCoverageScore, Link,
    LinkType, MutationReport, Requirement, RequirementStatus, RequirementType, SourceSpan,
    TrivialityReport,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Central engine for all req operations.
///
/// Construct with [`ReqEngine::open`] for an initialized project,
/// or use [`ReqEngine::init`] to create a new one.
pub struct ReqEngine {
    /// Project root directory
    pub base: PathBuf,
    /// Loaded configuration
    pub config: Config,
    /// SQLite cache
    cache: Cache,
}

impl ReqEngine {
    /// Open an existing project. Returns `Err(NotInitialized)` if not initialized.
    ///
    /// If `cache.db` is locked by another process (e.g. the MCP server) this
    /// returns `Err(Error::DatabaseLocked)` immediately.  Use
    /// [`ReqEngine::open_with_wait`] to retry for a given number of seconds.
    pub fn open(base: &Path) -> Result<Self> {
        Self::open_impl(base, 0)
    }

    /// Like [`ReqEngine::open`] but retries for up to `wait_secs` seconds when
    /// the database is locked before returning `Err(Error::DatabaseLocked)`.
    // REQ: LLR-0036
    pub fn open_with_wait(base: &Path, wait_secs: u64) -> Result<Self> {
        Self::open_impl(base, (wait_secs * 1000) as u32)
    }

    fn open_impl(base: &Path, busy_timeout_ms: u32) -> Result<Self> {
        if !config::is_initialized(base) {
            return Err(Error::NotInitialized);
        }

        let config = Config::load(&Config::config_path(base))?;
        let kinds = config.kind_set()?;
        config.namespace()?;
        config.upstreams()?;
        config.downstreams()?;
        let mut cache = Cache::open(&config.cache_path(base), busy_timeout_ms)?;
        cache.set_kinds(kinds);

        // Absolute, so stored source paths do not depend on how the base was
        // spelled (`-b p` vs. an absolute path; follow-up review 2, R1).
        let base = crate::bundle::lexical(
            &std::path::absolute(base).unwrap_or_else(|_| base.to_path_buf()),
        );
        Ok(Self {
            base,
            config,
            cache,
        })
    }

    /// Initialize a new project in `base`, then open it.
    pub fn init(base: &Path, name: Option<&str>) -> Result<()> {
        config::init_project(base, name)
    }

    /// The local namespace (`project_id`), validated when the engine was opened.
    // REQ: LLR-0043
    pub fn namespace(&self) -> Option<&str> {
        self.config.project_id.as_deref()
    }

    /// Reduce a (possibly qualified) ID given by a caller to the local form.
    // REQ: LLR-0043
    pub fn local_id(&self, id: &str) -> String {
        req_lib::namespace::canonical_id(id, self.namespace())
    }

    /// Bring requirements read from files or imports into canonical form.
    fn canonicalize(&self, reqs: &mut [Requirement]) {
        for r in reqs {
            req_lib::namespace::canonicalize_requirement(r, self.namespace());
        }
    }

    /// Qualify requirements for export when a `project_id` is configured.
    // REQ: LLR-0043
    pub fn qualify_for_export(&self, reqs: &mut [Requirement]) {
        for r in reqs {
            req_lib::namespace::qualify_requirement(r, self.namespace());
        }
    }

    /// The requirement kinds active in this project.
    pub fn kinds(&self) -> &req_lib::KindSet {
        self.cache.kinds()
    }

    /// Markdown adapter that understands this project's kinds.
    fn markdown(&self) -> MarkdownAdapter {
        MarkdownAdapter::with_kinds(self.kinds().clone())
    }

    /// Expose the cache for commands that need direct access.
    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// Build the traceability graph from cache.
    pub fn graph(&self) -> Result<TraceGraph> {
        let graph = TraceGraph::from_cache(&self.cache)?;
        let lock = self.upstream_lock()?;
        let collected = self.collected()?;
        if lock.upstream.is_empty() && collected.is_empty() {
            return Ok(graph);
        }
        let mut known: std::collections::BTreeSet<String> =
            lock.upstream.iter().map(|u| u.id.clone()).collect();
        let mut external = self.external_requirements()?;
        // REQ: LLR-0046
        if let Some(ns) = self.namespace() {
            external.extend(crate::downstream::to_requirements(&collected, ns));
            known.extend(collected.iter().map(|c| c.id.clone()));
        }
        Ok(graph.with_external(external, known))
    }

    /// The collected downstream bundles that match `.req/downstream.lock`
    /// (LLR-0046); empty without a `project_id`.
    // REQ: LLR-0046
    pub fn collected(&self) -> Result<Vec<crate::downstream::Collected>> {
        if self.namespace().is_none() {
            return Ok(Vec::new());
        }
        crate::downstream::load(&self.base)
    }

    /// Local requirements by canonical ID, read from the files.
    fn local_requirement_map(&self) -> HashMap<String, Requirement> {
        let mut reqs = self.read_local_requirements();
        self.canonicalize(&mut reqs);
        reqs.into_iter().map(|r| (r.id.clone(), r)).collect()
    }

    /// Collect the configured downstream bundles (all, or only `id`) into
    /// `.req/downstream/` and update `.req/downstream.lock` (LLR-0046).
    // REQ: LLR-0046
    pub fn collect(&self, id: Option<&str>) -> Result<Vec<crate::downstream::CollectResult>> {
        let ns = self.namespace().ok_or_else(|| {
            Error::Config("req collect needs a project_id in .req/config.toml".to_string())
        })?;
        let specs = self.config.downstreams()?;
        if let Some(id) = id
            && !specs.iter().any(|s| s.id == id)
        {
            return Err(Error::Config(format!(
                "no [[downstream]] with id '{id}' in .req/config.toml"
            )));
        }
        let requirements = self.local_requirement_map();
        let baseline = crate::upstream::current_baseline(&self.base, &self.config)?;
        let verifier = |b: &req_lib::TraceBundle| self.verify_baseline_claim(ns, b);
        let local = crate::downstream::LocalNode {
            ns,
            requirements: &requirements,
            baseline: &baseline,
            verify_claim: Some(&verifier),
        };
        specs
            .iter()
            .filter(|s| id.is_none_or(|i| s.id == i))
            .map(|s| crate::downstream::collect(&self.base, s, &local))
            .collect()
    }

    /// Check a downstream bundle's claim about this project's baseline
    /// (LLR-0046): the content hash it records for this namespace must equal
    /// the content hash of this project's requirements at the commit it
    /// names. A mismatch or an unknown commit is a broken hash chain.
    // REQ: LLR-0046
    fn verify_baseline_claim(
        &self,
        ns: &str,
        bundle: &req_lib::TraceBundle,
    ) -> Result<crate::downstream::ClaimCheck> {
        use crate::downstream::ClaimCheck::{Unverifiable, Verified};
        let id = &bundle.project_id;
        let Some(claim) = bundle.upstream.iter().find(|u| u.id == ns) else {
            return Ok(Verified); // check_chain reports a missing entry
        };
        let Some(commit) = claim.commit.as_deref().filter(|_| !claim.dirty) else {
            return Ok(Unverifiable(format!(
                "downstream '{id}' pulled '{ns}' without a commit or from uncommitted changes; \
                 its baseline cannot be verified"
            )));
        };
        if crate::diff::git(&self.base, &["rev-parse", "--is-inside-work-tree"]).is_err() {
            return Ok(Unverifiable(format!(
                "this project is not a Git repository; the baseline of downstream '{id}' \
                 cannot be verified"
            )));
        }
        let short = crate::approvals::short(commit);
        let req_dir = self.config.requirements_path(&self.base);
        let (reqs, _) = crate::diff::requirements_at_ref(&req_dir, commit, &self.markdown())
            .map_err(|_| {
                Error::Config(format!(
                    "downstream '{id}': its baseline of '{ns}' names commit {short}, which is \
                     not in this repository (broken hash chain)"
                ))
            })?;
        let pulled: Vec<Requirement> = reqs
            .into_iter()
            .filter(|r| {
                matches!(
                    r.status,
                    RequirementStatus::Approved | RequirementStatus::Deprecated
                )
            })
            .collect();
        if crate::upstream::content_baseline(&pulled, Some(ns)) != claim.content {
            return Err(Error::Config(format!(
                "downstream '{id}': its content hash of '{ns}' does not match commit {short} \
                 (broken hash chain)"
            )));
        }
        Ok(Verified)
    }

    /// Coverage across levels of every local requirement (LLR-0046).
    // REQ: LLR-0046
    pub fn deep_coverage(
        &self,
    ) -> Result<std::collections::BTreeMap<String, req_lib::DeepCoverage>> {
        let graph = self.graph()?;
        let recorded = crate::downstream::recorded_deep(&self.collected()?);
        Ok(crate::downstream::deep_coverage(&graph, &recorded))
    }

    /// Top-level requirements (no local parent) covered across levels;
    /// `None` without collected downstreams (LLR-0046).
    // REQ: LLR-0046
    pub fn deep_summary(&self) -> Result<Option<DeepSummary>> {
        if self.collected()?.is_empty() {
            return Ok(None);
        }
        let graph = self.graph()?;
        let deep = self.deep_coverage()?;
        let roots: Vec<&String> = deep
            .keys()
            .filter(|id| {
                graph.get_requirement(id).is_some_and(|r| {
                    r.parents()
                        .iter()
                        .all(|p| req_lib::namespace::split_namespace(p).0.is_some())
                })
            })
            .collect();
        Ok(Some(DeepSummary {
            top_level: roots.len(),
            covered: roots.iter().filter(|id| deep[id.as_str()].covered).count(),
            downstream: self.collected()?.into_iter().map(|c| c.id).collect(),
        }))
    }

    /// The local requirement files, without the pulled baselines below
    /// `requirements/external/` (LLR-0044).
    // REQ: LLR-0044
    fn read_local_requirements(&self) -> Vec<Requirement> {
        let req_dir = self.config.requirements_path(&self.base);
        self.markdown()
            .read_tree(&req_dir, Some(&req_dir.join(crate::upstream::EXTERNAL_DIR)))
    }

    /// The local requirement files and those that cannot be parsed (LLR-0016).
    fn read_local_requirements_checked(
        &self,
    ) -> (Vec<Requirement>, Vec<(std::path::PathBuf, String)>) {
        let req_dir = self.config.requirements_path(&self.base);
        self.markdown()
            .read_tree_checked(&req_dir, Some(&req_dir.join(crate::upstream::EXTERNAL_DIR)))
    }

    /// The upstream lock; empty when the project has no upstreams.
    fn upstream_lock(&self) -> Result<crate::upstream::UpstreamLock> {
        crate::upstream::read_lock(&self.base)
    }

    /// The pulled upstream requirements as `<namespace>:<ID>` (LLR-0044).
    // REQ: LLR-0044
    pub fn external_requirements(&self) -> Result<Vec<Requirement>> {
        let lock = self.upstream_lock()?;
        if lock.upstream.is_empty() {
            return Ok(Vec::new());
        }
        crate::upstream::load_external(&self.config.requirements_path(&self.base), &lock)
    }

    /// Pull the configured upstreams (all, or only `id`) into
    /// `requirements/external/` and update `.req/upstream.lock`.
    // REQ: LLR-0044
    pub fn pull(
        &self,
        id: Option<&str>,
        allow_dirty: bool,
    ) -> Result<Vec<crate::upstream::PullResult>> {
        let specs = self.config.upstreams()?;
        if let Some(id) = id
            && !specs.iter().any(|s| s.id == id)
        {
            return Err(Error::Config(format!(
                "no [[upstream]] with id '{id}' in .req/config.toml"
            )));
        }
        let req_dir = self.config.requirements_path(&self.base);
        specs
            .iter()
            .filter(|s| id.is_none_or(|i| s.id == i))
            .map(|s| {
                crate::upstream::pull(
                    &self.base,
                    &req_dir,
                    s,
                    allow_dirty,
                    specs,
                    self.namespace(),
                )
            })
            .collect()
    }

    /// Refuse requirements whose ID or parents are unsafe to write (LLR-0049).
    // REQ: LLR-0049
    fn ensure_safe(&self, requirements: &[Requirement]) -> Result<()> {
        for req in requirements {
            if !req_lib::namespace::is_safe_id(&req.id) {
                return Err(Error::InvalidIdFormat(req.id.clone()));
            }
            if let Some(bad) = req
                .parents()
                .into_iter()
                .chain(req.parent_hashes.keys().map(String::as_str))
                .find(|p| !req_lib::namespace::is_safe_reference(p))
            {
                return Err(Error::InvalidIdFormat(format!(
                    "{bad} (parent of {})",
                    req.id
                )));
            }
        }
        Ok(())
    }

    /// `req publish` never writes into the requirements directory or into
    /// `.req/` outside `.req/bundle/` (LLR-0049).
    // REQ: LLR-0049
    fn ensure_bundle_target(&self, output: &Path) -> Result<()> {
        use crate::bundle::is_within;
        let req_dir = self.config.requirements_path(&self.base);
        let dot_req = self.base.join(".req");
        let refused = is_within(output, &req_dir)
            || is_within(output, &self.base.join(".git"))
            || (is_within(output, &dot_req) && !is_within(output, &dot_req.join("bundle")))
            || std::fs::symlink_metadata(output).is_ok_and(|m| m.file_type().is_symlink());
        if refused {
            return Err(Error::Config(format!(
                "refused: {} is inside the requirements directory, .git/ or .req/, or a \
                 symbolic link (bundles go to .req/bundle/ or outside these directories)",
                output.display()
            )));
        }
        Ok(())
    }

    /// Refuse new IDs that differ from an existing (or another new) ID only
    /// in letter case: on case-insensitive file systems they name the same
    /// file (LLR-0049).
    // REQ: LLR-0049
    fn ensure_no_case_collision(&self, requirements: &[Requirement]) -> Result<()> {
        let mut known: HashMap<String, String> = HashMap::new();
        let existing = self
            .local_requirement_map()
            .into_keys()
            .chain(self.cache.get_all_ids()?);
        for id in existing {
            known.insert(id.to_ascii_lowercase(), id);
        }
        let mut batch: HashMap<String, &str> = HashMap::new();
        for req in requirements {
            let lower = req.id.to_ascii_lowercase();
            let clash = known
                .get(&lower)
                .map(String::as_str)
                .or_else(|| batch.get(&lower).copied())
                .filter(|other| *other != req.id);
            if let Some(other) = clash {
                return Err(Error::DuplicateId(format!(
                    "{} (differs from {other} only in letter case)",
                    req.id
                )));
            }
            if batch
                .insert(lower, &req.id)
                .is_some_and(|prev| prev == req.id)
            {
                return Err(Error::DuplicateId(format!(
                    "{} (twice in one batch)",
                    req.id
                )));
            }
        }
        Ok(())
    }

    /// Reject IDs of pulled upstream requirements for write operations.
    fn ensure_local(&self, id: &str) -> Result<()> {
        if req_lib::namespace::foreign_namespace(id, self.namespace()).is_some() {
            return Err(Error::ReadOnly(id.to_string()));
        }
        Ok(())
    }

    // ── Requirements ──────────────────────────────────────────────────────────

    /// Create a new requirement and write it to disk + cache.
    ///
    /// The requirement files are loaded first, so the new ID never collides
    /// with a file that is not yet in the cache (e.g. a fresh clone before the
    /// first `req scan`). An existing file is never overwritten.
    // REQ: LLR-0006
    // REQ: LLR-0041
    pub fn create_requirement(
        &self,
        req_type: RequirementType,
        title: &str,
        parent: Option<&str>,
        status: RequirementStatus,
    ) -> Result<Requirement> {
        if !self.kinds().contains(req_type) {
            return Err(Error::InvalidRequirementType(format!(
                "{} is not a kind of this project",
                req_type.id_prefix()
            )));
        }
        self.load_requirements_from_disk()?;
        let existing_ids = self.cache.get_all_ids()?;
        let id = Requirement::generate_id(req_type, &existing_ids);
        let parent = parent.map(|p| self.local_id(p));
        let parent = parent.as_deref();

        let parent_exists = |pid: &str| -> Result<bool> {
            if req_lib::namespace::split_namespace(pid).0.is_some() {
                return Ok(self.external_requirements()?.iter().any(|e| e.id == pid));
            }
            self.cache.requirement_exists(pid)
        };
        if let Some(pid) = parent
            && !parent_exists(pid)?
        {
            return Err(Error::ParentNotFound(pid.to_string()));
        }

        let mut req = Requirement::new(id, req_type, title.to_string());
        req.parent = parent.map(str::to_string);
        req.status = status;

        let path = self.requirement_path(&req);
        if path.exists() {
            return Err(Error::DuplicateId(format!(
                "{} ({} already exists)",
                req.id,
                path.display()
            )));
        }

        let req = self
            .with_parent_hashes(std::slice::from_ref(&req))?
            .remove(0);
        self.write_requirement_files(std::slice::from_ref(&req))?;
        self.cache.upsert_requirement(&req)?;

        Ok(req)
    }

    /// Path of a requirement's file below the configured `requirements_dir`.
    pub fn requirement_path(&self, req: &Requirement) -> PathBuf {
        MarkdownAdapter::path_in_requirements_dir(&self.config.requirements_path(&self.base), req)
    }

    /// Write requirement files below the configured `requirements_dir`.
    // REQ: LLR-0008
    // REQ: LLR-0049
    pub fn write_requirement_files(&self, requirements: &[Requirement]) -> Result<()> {
        for req in requirements {
            self.ensure_local(&req.id)?;
        }
        self.ensure_safe(requirements)?;
        self.markdown()
            .write_to_requirements_dir(requirements, &self.config.requirements_path(&self.base))
    }

    /// Write requirement files and upsert them into the cache.
    ///
    /// Parent links are (re-)confirmed: every requirement records the
    /// current hash of its parents, which may be part of the same batch.
    // REQ: LLR-0041
    // REQ: LLR-0049
    pub fn store_requirements(&self, requirements: &[Requirement]) -> Result<()> {
        self.store_requirements_keeping(requirements, &HashMap::new())
    }

    /// Like [`ReqEngine::store_requirements`], but parent links listed in
    /// `keep` (requirement → parent → recorded hash) keep their recorded hash
    /// instead of being re-confirmed (LLR-0048).
    fn store_requirements_keeping(
        &self,
        requirements: &[Requirement],
        keep: &HashMap<String, std::collections::BTreeMap<String, String>>,
    ) -> Result<()> {
        let mut requirements = requirements.to_vec();
        self.canonicalize(&mut requirements);
        let requirements = requirements.as_slice();
        for req in requirements {
            self.ensure_local(&req.id)?;
        }
        self.ensure_safe(requirements)?;
        self.ensure_no_case_collision(requirements)?;
        for req in requirements {
            self.cache.upsert_requirement(req)?;
        }
        let mut stamped = self.with_parent_hashes(requirements)?;
        for req in &mut stamped {
            if let Some(kept) = keep.get(&req.id) {
                for (parent, hash) in kept {
                    if req.parent_hashes.contains_key(parent) {
                        req.parent_hashes.insert(parent.clone(), hash.clone());
                    }
                }
            }
        }
        for req in &stamped {
            self.cache.upsert_requirement(req)?;
        }
        self.write_requirement_files(&stamped)
    }

    /// Copies of `requirements` with the current hashes of their parents.
    fn with_parent_hashes(&self, requirements: &[Requirement]) -> Result<Vec<Requirement>> {
        let external = self.external_requirements()?;
        requirements
            .iter()
            .map(|req| {
                let mut req = req.clone();
                let mut lookup_err = None;
                crate::suspect::stamp_parent_hashes(&mut req, |id| {
                    if req_lib::namespace::split_namespace(id).0.is_some() {
                        return external.iter().find(|e| e.id == id).cloned();
                    }
                    self.cache.get_requirement(id).unwrap_or_else(|e| {
                        lookup_err = Some(e);
                        None
                    })
                });
                match lookup_err {
                    Some(e) => Err(e),
                    None => Ok(req),
                }
            })
            .collect()
    }

    /// Change title, text, status and/or parents of an existing local
    /// requirement (LLR-0052). Only the changed fields of its file are
    /// rewritten; new parents get their hash recorded, kept parents keep
    /// theirs (a suspect link stays suspect), removed parents lose theirs.
    /// Status changes follow the lifecycle `draft → approved | rejected`,
    /// `approved → deprecated | rejected`. Not offered through MCP: it is
    /// meant for people (LLR-0048).
    // REQ: LLR-0052
    pub fn update_requirement(&self, id: &str, update: &RequirementUpdate) -> Result<Requirement> {
        use crate::adapter::markdown::{
            set_parent_hashes_in_content, set_tool_version_in_content, update_fields_in_content,
        };
        let (old, new, changed) = self.plan_update(id, update)?;
        let path = old
            .source_file
            .clone()
            .unwrap_or_else(|| self.requirement_path(&old));
        let original = std::fs::read_to_string(&path)?;
        let mut content = update_fields_in_content(&original, &new, changed)?;
        if changed.parents {
            content = set_parent_hashes_in_content(&content, &new)?;
        }
        // A file the tool changes carries the tool's version (LLR-0013).
        let content = set_tool_version_in_content(&content)?;
        std::fs::write(&path, content)?;
        self.load_requirements_from_disk()?;
        self.cache
            .get_requirement(&new.id)?
            .ok_or_else(|| Error::RequirementNotFound(new.id.clone()))
    }

    /// Parent `parent` of `child` as it was when their link was last
    /// confirmed: the newest committed version of the parent's file whose
    /// content hash equals the hash `child` recorded. `None` without a
    /// recorded hash, outside Git, or if no such version exists. Read-only
    /// (LLR-0055).
    // REQ: LLR-0055
    pub fn parent_at_confirmation(&self, child: &str, parent: &str) -> Result<Option<Requirement>> {
        let graph = self.graph()?;
        let child = self.local_id(child);
        let Some(recorded) = graph
            .get_requirement(&child)
            .and_then(|c| c.parent_hashes.get(parent))
            .cloned()
        else {
            return Ok(None);
        };
        let Some(file) = graph
            .get_requirement(parent)
            .and_then(|p| p.source_file.clone())
        else {
            return Ok(None);
        };
        let rel = normalize_path(&file, &self.base)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(log) = crate::diff::git(&self.base, &["log", "--format=%H", "--", &rel]) else {
            return Ok(None);
        };
        let adapter = self.markdown();
        for commit in String::from_utf8_lossy(&log).lines() {
            let Ok(bytes) = crate::diff::git(&self.base, &["show", &format!("{commit}:./{rel}")])
            else {
                continue;
            };
            let Ok(mut old) = adapter.parse_content(&String::from_utf8_lossy(&bytes), None) else {
                continue;
            };
            if crate::suspect::content_hash(&old) == recorded {
                old.id = parent.to_string();
                return Ok(Some(old));
            }
        }
        Ok(None)
    }

    /// Propose a change to an existing local requirement (LLR-0060): checked
    /// like [`Self::update_requirement`], but only written as a proposal in
    /// `.req/proposals/`; the requirement does not change.
    // REQ: LLR-0060
    pub fn propose_change(
        &self,
        id: &str,
        change: &crate::proposals::ProposedChange,
        rationale: &str,
        origin: &str,
    ) -> Result<crate::proposals::Proposal> {
        if rationale.trim().is_empty() {
            return Err(Error::Config("a proposal needs a rationale".to_string()));
        }
        let (old, _, _) = self.plan_update(id, &Self::as_update(change))?;
        let name = crate::proposals::write(
            &self.base,
            &old.id,
            change,
            rationale,
            origin,
            &crate::suspect::content_hash(&old),
        )?;
        self.proposal(&name)
    }

    fn as_update(change: &crate::proposals::ProposedChange) -> RequirementUpdate {
        RequirementUpdate {
            title: change.title.clone(),
            text: change.text.clone(),
            status: change.status,
            parents: change.parents.clone(),
        }
    }

    /// Proposal `name`, marked stale if its target changed since (LLR-0060).
    // REQ: LLR-0060
    pub fn proposal(&self, name: &str) -> Result<crate::proposals::Proposal> {
        let mut p = crate::proposals::read(&self.base, name)?;
        self.load_requirements_from_disk()?;
        p.stale = match self.cache.get_requirement(&p.target)? {
            Some(target) => crate::suspect::content_hash(&target) != p.base_hash,
            None => true,
        };
        Ok(p)
    }

    /// The open proposals, sorted by name (LLR-0060).
    pub fn proposals(&self) -> Result<Vec<crate::proposals::Proposal>> {
        crate::proposals::names(&self.base)?
            .iter()
            .map(|n| self.proposal(n))
            .collect()
    }

    /// The target of proposal `name` as it is and as it would be after
    /// accepting, checked like accepting (LLR-0060). Clients turn this into
    /// a diff (`req_view`).
    // REQ: LLR-0060
    pub fn proposal_preview(&self, name: &str) -> Result<(Requirement, Requirement)> {
        let p = self.proposal(name)?;
        let (old, new, _) = self.plan_update(&p.target, &Self::as_update(&p.change))?;
        Ok((old, new))
    }

    /// Accept proposal `name`: apply it through
    /// [`Self::update_requirement`] and remove it. A stale proposal needs
    /// `force` (LLR-0060).
    // REQ: LLR-0060
    pub fn accept_proposal(&self, name: &str, force: bool) -> Result<Requirement> {
        let p = self.proposal(name)?;
        if p.stale && !force {
            return Err(Error::Config(format!(
                "proposal {name} is stale: {} changed since it was proposed \
                 (review the diff, then accept with force)",
                p.target
            )));
        }
        let updated = self.update_requirement(&p.target, &Self::as_update(&p.change))?;
        std::fs::remove_file(crate::proposals::path_of(&self.base, name)?)?;
        Ok(updated)
    }

    /// Reject proposal `name`: remove it; nothing else changes (LLR-0060).
    // REQ: LLR-0060
    pub fn reject_proposal(&self, name: &str) -> Result<crate::proposals::Proposal> {
        let p = self.proposal(name)?;
        std::fs::remove_file(crate::proposals::path_of(&self.base, name)?)?;
        Ok(p)
    }

    /// Check an update and compute the requirement after it, without writing
    /// anything: (before, after, changed fields). Used by
    /// [`Self::update_requirement`] and for proposals (LLR-0060).
    // REQ: LLR-0052
    fn plan_update(
        &self,
        id: &str,
        update: &RequirementUpdate,
    ) -> Result<(
        Requirement,
        Requirement,
        crate::adapter::markdown::ChangedFields,
    )> {
        use crate::adapter::markdown::ChangedFields;
        let id = self.local_id(id);
        self.ensure_local(&id)?;
        self.load_requirements_from_disk()?;
        let old = self
            .cache
            .get_requirement(&id)?
            .ok_or_else(|| Error::RequirementNotFound(id.clone()))?;
        let mut new = old.clone();
        let mut changed = ChangedFields::default();

        if let Some(title) = update.title.as_deref().map(str::trim)
            && title != old.title
        {
            if title.is_empty() {
                return Err(Error::Config(format!("{id}: the title must not be empty")));
            }
            new.title = title.to_string();
            changed.title = true;
        }
        if let Some(text) = update.text.as_deref().map(str::trim)
            && text != old.text.trim()
        {
            new.text = text.to_string();
            changed.text = true;
        }
        if let Some(status) = update.status
            && status != old.status
        {
            use RequirementStatus::{Approved, Deprecated, Draft, Rejected};
            let allowed = matches!(
                (old.status, status),
                (Draft, Approved)
                    | (Draft, Rejected)
                    | (Approved, Deprecated)
                    | (Approved, Rejected)
            );
            if !allowed {
                return Err(Error::Config(format!(
                    "{id}: status change {} → {} is not part of the lifecycle \
                     (draft → approved | rejected, approved → deprecated | rejected)",
                    old.status, status
                )));
            }
            new.status = status;
            changed.status = true;
        }
        if let Some(parents) = &update.parents {
            let mut list: Vec<String> = Vec::new();
            for p in parents {
                let p = self.local_id(p.trim());
                if !list.contains(&p) {
                    list.push(p);
                }
            }
            let old_parents: Vec<String> = old.parents().iter().map(|p| p.to_string()).collect();
            if list != old_parents {
                let external = self.external_requirements()?;
                for p in list.iter().filter(|p| !old_parents.contains(p)) {
                    if *p == id {
                        return Err(Error::Config(format!("{id} cannot be its own parent")));
                    }
                    if !req_lib::namespace::is_safe_reference(p) {
                        return Err(Error::InvalidIdFormat(format!("{p} (parent of {id})")));
                    }
                    let exists = if req_lib::namespace::split_namespace(p).0.is_some() {
                        external.iter().any(|e| e.id == *p)
                    } else {
                        self.cache.requirement_exists(p)?
                    };
                    if !exists {
                        return Err(Error::ParentNotFound(p.clone()));
                    }
                }
                new.set_parents(list);
                // New parents: current hash; kept parents: the recorded one
                // (or none); removed parents: dropped.
                let stamped = self
                    .with_parent_hashes(std::slice::from_ref(&new))?
                    .remove(0);
                new.parent_hashes = new
                    .parents()
                    .iter()
                    .filter_map(|p| {
                        let hash = if old_parents.iter().any(|o| o == p) {
                            old.parent_hashes.get(*p)
                        } else {
                            stamped.parent_hashes.get(*p)
                        };
                        hash.map(|h| (p.to_string(), h.clone()))
                    })
                    .collect();
                changed.parents = true;
            }
        }
        if !(changed.title || changed.text || changed.status || changed.parents) {
            return Err(Error::Config(format!("{id}: the update changes nothing")));
        }
        self.ensure_safe(std::slice::from_ref(&new))?;
        Ok((old, new, changed))
    }

    /// Re-confirm the parent links of `id`: record the current hash of each
    /// parent in its file (only the `parent_hashes` block changes) and cache.
    ///
    /// Returns `true` when the file changed.
    // REQ: LLR-0041
    pub fn confirm(&self, id: &str) -> Result<bool> {
        let id = self.local_id(id);
        self.ensure_local(&id)?;
        self.load_requirements_from_disk()?;
        self.confirm_loaded(&id)
    }

    /// Re-confirm every requirement that has parents; returns the IDs whose
    /// file changed, sorted.
    // REQ: LLR-0041
    pub fn confirm_all(&self) -> Result<Vec<String>> {
        self.load_requirements_from_disk()?;
        let mut changed = Vec::new();
        for req in self.list_requirements(None)? {
            if !req.parents().is_empty() && self.confirm_loaded(&req.id)? {
                changed.push(req.id);
            }
        }
        Ok(changed)
    }

    // REQ: LLR-0013
    // REQ: LLR-0041
    fn confirm_loaded(&self, id: &str) -> Result<bool> {
        let req = self
            .cache
            .get_requirement(id)?
            .ok_or_else(|| Error::RequirementNotFound(id.to_string()))?;
        let stamped = self
            .with_parent_hashes(std::slice::from_ref(&req))?
            .remove(0);
        let path = req
            .source_file
            .clone()
            .unwrap_or_else(|| self.requirement_path(&req));
        let original = std::fs::read_to_string(&path)?;
        let mut updated =
            crate::adapter::markdown::set_parent_hashes_in_content(&original, &stamped)?;
        let changed = updated != original;
        if changed {
            // A file the tool changes carries the tool's version (LLR-0013).
            updated = crate::adapter::markdown::set_tool_version_in_content(&updated)?;
            std::fs::write(&path, updated)?;
        }
        self.cache.upsert_requirement(&stamped)?;
        Ok(changed)
    }

    /// Remove a requirement from disk and/or the cache.
    ///
    /// * `cache_only` — purge cache entries without deleting the `.md` file
    ///   (repair scenario). Because the file is authoritative, the next `scan`
    ///   loads the requirement again while the file exists.
    /// * `force`      — skip the dependent-check; remove even if children or
    ///   code references exist.
    ///
    /// Returns `Err(RequirementNotFound)` if the ID is unknown.
    // REQ: LLR-0035
    /// Requirement files without `tool_version` (LLR-0013), from the files on
    /// disk, sorted by ID.
    // REQ: LLR-0013
    pub fn check_provenance(&self) -> Result<Vec<crate::provenance::ProvenanceViolation>> {
        let (mut reqs, unreadable) = self.read_local_requirements_checked();
        self.canonicalize(&mut reqs);
        let files = reqs.into_iter().map(|r| {
            let path = r
                .source_file
                .clone()
                .unwrap_or_else(|| self.requirement_path(&r));
            (r.id, path)
        });
        let mut violations = crate::provenance::check_files(&self.base, files)?;
        // A file that cannot be parsed is no evidence either (follow-up
        // review, finding 8).
        for (path, e) in unreadable {
            violations.push(crate::provenance::ProvenanceViolation {
                req_id: String::new(),
                file: normalize_path(&path, &self.base)
                    .to_string_lossy()
                    .replace('\\', "/"),
                reason: format!("file cannot be parsed: {e}"),
            });
        }
        Ok(violations)
    }

    /// Remove for an AI assistant (LLR-0048): only `draft` requirements;
    /// `force` skips the dependency check but not this rule.
    // REQ: LLR-0048
    pub fn remove_draft(&self, id: &str, cache_only: bool, force: bool) -> Result<RemoveResult> {
        let local = self.local_id(id);
        let status = match self.local_requirement_map().get(&local) {
            Some(r) => Some(r.status),
            None => self.cache.get_requirement(&local)?.map(|r| r.status),
        };
        if let Some(status) = status.filter(|s| *s != RequirementStatus::Draft) {
            return Err(Error::Config(format!(
                "refused: {local} is {status}; only a person may remove it"
            )));
        }
        self.remove_requirement(id, cache_only, force)
    }

    pub fn remove_requirement(
        &self,
        id: &str,
        cache_only: bool,
        force: bool,
    ) -> Result<RemoveResult> {
        let id = self.local_id(id);
        let id = id.as_str();
        self.ensure_local(id)?;
        let req = self
            .cache
            .get_requirement(id)?
            .ok_or_else(|| Error::RequirementNotFound(id.to_string()))?;

        let dependents = if force {
            Vec::new()
        } else {
            self.cache.get_dependents(id)?
        };

        self.cache.purge_requirement(id)?;

        let mut file_deleted = false;
        if !cache_only {
            if let Some(source) = &req.source_file {
                if source.exists() {
                    std::fs::remove_file(source)?;
                    file_deleted = true;
                }
            } else {
                // Derive path from the configured layout when source_file is absent
                let derived = self.requirement_path(&req);
                if derived.exists() {
                    std::fs::remove_file(&derived)?;
                    file_deleted = true;
                }
            }
        }

        Ok(RemoveResult {
            id: id.to_string(),
            file_deleted,
            dependents_warned: dependents,
        })
    }

    /// List requirements, optionally filtered by type.
    // REQ: LLR-0034
    pub fn list_requirements(&self, filter: Option<RequirementType>) -> Result<Vec<Requirement>> {
        let mut reqs = match filter {
            Some(t) => self.cache.get_requirements_by_type(t),
            None => self.cache.get_all_requirements(),
        }?;
        reqs.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(reqs)
    }

    // ── Scanning ──────────────────────────────────────────────────────────────

    /// Scan source directories for requirement tags.
    ///
    /// Returns a `ScanResult` with counts — no I/O to the terminal.
    ///
    /// Every scan rebuilds code references and links from the current sources
    /// in one transaction (LLR-0050); `clear` is kept for compatibility.
    // REQ: LLR-0050
    pub fn scan(&self, source_override: Option<&Path>, clear: bool) -> Result<ScanResult> {
        let _ = clear;
        self.cache.begin()?;
        // Every exit path ends the transaction: a failed COMMIT (e.g. a locked
        // database) is rolled back instead of leaving it open (follow-up
        // review 2026-12-07, B1).
        let outcome = self
            .scan_in_transaction(source_override)
            .and_then(|result| self.cache.commit().map(|()| result));
        if outcome.is_err() {
            let _ = self.cache.rollback();
        }
        outcome
    }

    fn scan_in_transaction(&self, source_override: Option<&Path>) -> Result<ScanResult> {
        // A scan of one directory replaces only what was found below it;
        // otherwise everything is rebuilt (LLR-0050, follow-up review B6).
        // Absolute, so the stored paths match those of a configured scan.
        let source_override = source_override.map(|d| {
            crate::bundle::lexical(&std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()))
        });
        let source_override = source_override.as_deref();
        match source_override {
            Some(dir) => self.cache.clear_code_refs_below(dir)?,
            None => self.cache.clear_code_refs()?,
        }
        self.load_requirements_from_disk()?;

        let source_dirs: Vec<PathBuf> = if let Some(s) = source_override {
            vec![s.to_path_buf()]
        } else {
            self.config
                .source_dirs
                .iter()
                .map(|d| self.base.join(d))
                .collect()
        };

        // Pulled upstream and collected downstream requirements are known
        // too: a tag on them is not undefined (follow-up review, B4). A
        // broken lock is reported by `check`, not here.
        let mut foreign: HashSet<String> = self
            .external_requirements()
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.id)
            .collect();
        if let (Some(ns), Ok(collected)) = (self.namespace(), self.collected()) {
            foreign.extend(
                crate::downstream::to_requirements(&collected, ns)
                    .into_iter()
                    .map(|r| r.id),
            );
        }

        let scanner = CodeScanner::with_kinds(self.kinds());
        let mut total_refs = 0usize;
        let mut total_files = 0usize;
        let mut undefined_refs: Vec<String> = Vec::new();
        let mut missing_dirs: Vec<PathBuf> = Vec::new();

        for dir in &source_dirs {
            if !dir.exists() {
                missing_dirs.push(dir.clone());
                continue;
            }

            for (file, mut tags) in scanner.scan_directory(dir)? {
                total_files += 1;
                for tag in &mut tags {
                    tag.req_id = self.local_id(&tag.req_id);
                }

                let refs = CodeScanner::tags_to_code_refs(&file, &tags);

                // Recorded at the line of the tag itself (LLR-0050, B11).
                for tag in tags
                    .iter()
                    .filter(|t| t.tag_type == crate::scanner::TagType::Req)
                {
                    if !foreign.contains(&tag.req_id)
                        && !self.cache.requirement_exists(&tag.req_id)?
                    {
                        undefined_refs.push(tag.req_id.clone());
                        self.cache
                            .insert_undefined_ref(&tag.req_id, &file, tag.line)?;
                    }
                }

                for code_ref in &refs {
                    self.cache.insert_code_ref(code_ref)?;
                }

                for tag in &tags {
                    if tag.tag_type == crate::scanner::TagType::Verifies {
                        let link = Link {
                            source: file.to_string_lossy().to_string(),
                            target: tag.req_id.clone(),
                            link_type: LinkType::Verifies,
                        };
                        self.cache.insert_link(&link)?;
                    }
                }

                self.cache.delete_criterion_links_for_file(&file)?;
                for tag in &tags {
                    if tag.tag_type == crate::scanner::TagType::Criterion
                        && let Some(index) = tag.criterion_index
                    {
                        self.cache
                            .insert_criterion_link(&tag.req_id, index, &file, tag.line)?;
                    }
                }

                if let Ok(hash) = CodeScanner::hash_file(&file) {
                    self.cache.update_file_hash(&file, &hash)?;
                }

                total_refs += refs.len();
            }
        }

        // REQ: LLR-0037
        // Staleness check: compare each tracked import source against its
        // current on-disk state and update the import_status flag accordingly.
        for src in self.cache.get_all_import_sources()? {
            let status = if !src.source_path.exists() {
                Some("orphaned")
            } else {
                match sha256_file(&src.source_path) {
                    Ok(current_hash) if current_hash == src.sha256 => None,
                    _ => Some("stale"),
                }
            };
            self.cache.set_import_status(&src.req_id, status)?;
        }

        Ok(ScanResult {
            files_scanned: total_files,
            refs_found: total_refs,
            undefined_refs,
            missing_dirs,
        })
    }

    /// Synchronise the requirement table with the files under `requirements_dir`.
    ///
    /// Requirement files are the authoritative store; this makes `scan` rebuild
    /// the requirement table from disk, e.g. after `cache.db` was deleted or in a
    /// fresh clone. Existing cache rows are updated in place (code refs and
    /// import status are preserved). Cached requirements whose file no longer
    /// exists are purged. A file that exists but fails to parse is left alone
    /// so a typo does not wipe its code references.
    // REQ: LLR-0004
    fn load_requirements_from_disk(&self) -> Result<()> {
        let req_dir = self.config.requirements_path(&self.base);
        if !req_dir.is_dir() {
            return Ok(());
        }
        let mut on_disk = self.read_local_requirements();
        self.canonicalize(&mut on_disk);
        let loaded: std::collections::HashSet<&str> =
            on_disk.iter().map(|r| r.id.as_str()).collect();
        for req in &on_disk {
            self.cache.upsert_requirement(req)?;
        }
        for id in self.cache.get_all_ids()? {
            if loaded.contains(id.as_str()) {
                continue;
            }
            let Some(req) = self.cache.get_requirement(&id)? else {
                continue;
            };
            let file_exists = req.source_file.as_deref().is_some_and(Path::exists)
                || self.requirement_path(&req).exists();
            if !file_exists {
                self.cache.purge_requirement(&id)?;
            }
        }
        Ok(())
    }

    // ── Trace bundles ─────────────────────────────────────────────────────────

    /// Write this node's trace bundle (LLR-0045).
    ///
    /// Requires `project_id`, an upstream baseline that matches the lock, and
    /// (in Git) a clean working tree unless `allow_dirty` is set. The project
    /// is rescanned first, so the bundle depends only on the repository state.
    // REQ: LLR-0045
    pub fn publish(
        &self,
        opts: &crate::bundle::PublishOptions,
    ) -> Result<crate::bundle::PublishResult> {
        use crate::bundle::{normalise_text, relative_to};
        use req_lib::{
            BUNDLE_VERSION, BundleCodeRef, BundleDownstream, BundleEvidence, BundleRequirement,
            BundleUpstream, TraceBundle,
        };

        let ns = self.namespace().ok_or_else(|| {
            Error::Config("req publish needs a project_id in .req/config.toml".to_string())
        })?;
        let ns = ns.to_string();

        // Upstream hash chain: the baseline must match the lock exactly.
        let req_dir = self.config.requirements_path(&self.base);
        let problems: Vec<String> =
            crate::upstream::verify(&self.base, &req_dir, self.config.upstreams()?)
                .into_iter()
                .map(|(_, msg)| msg)
                .collect();
        if !problems.is_empty() {
            return Err(Error::Config(format!(
                "upstream baseline is not consistent (run `req check`): {}",
                problems.join("; ")
            )));
        }
        let lock = self.upstream_lock()?;
        if let Some(old) = lock.upstream.iter().find(|u| u.content.is_empty()) {
            return Err(Error::Config(format!(
                "upstream.lock has no content hash for '{}'; run `req pull` again",
                old.id
            )));
        }
        let mut upstream: Vec<BundleUpstream> = lock
            .upstream
            .into_iter()
            .filter(|u| u.via.is_none()) // ancestors are the upstream's business
            .map(|u| BundleUpstream {
                id: u.id,
                commit: u.commit,
                dirty: u.dirty,
                baseline: u.baseline,
                content: u.content,
            })
            .collect();
        upstream.sort_by(|a, b| a.id.cmp(&b.id));

        // Downstream bundles: the collected copies, referenced by hash (LLR-0046).
        let configured = self.config.downstreams()?;
        let dlock = crate::downstream::read_lock(&self.base)?;
        if let Some(missing) = configured
            .iter()
            .find(|c| !dlock.downstream.iter().any(|d| d.id == c.id))
        {
            return Err(Error::Config(format!(
                "downstream '{}' is configured but not collected (run `req collect`)",
                missing.id
            )));
        }
        let requirements_by_id = self.local_requirement_map();
        let baseline = crate::upstream::current_baseline(&self.base, &self.config)?;
        let verifier = |b: &req_lib::TraceBundle| self.verify_baseline_claim(&ns, b);
        let local = crate::downstream::LocalNode {
            ns: &ns,
            requirements: &requirements_by_id,
            baseline: &baseline,
            verify_claim: Some(&verifier),
        };
        let broken: Vec<String> = crate::downstream::verify(&self.base, configured, &local)
            .into_iter()
            .filter(|(sev, _)| *sev == crate::trace::Severity::Error)
            .map(|(_, msg)| msg)
            .collect();
        if !broken.is_empty() {
            return Err(Error::Config(format!(
                "collected downstream bundles are not consistent (run `req check`): {}",
                broken.join("; ")
            )));
        }
        let mut downstream: Vec<BundleDownstream> = dlock
            .downstream
            .iter()
            .map(|d| BundleDownstream {
                id: d.id.clone(),
                bundle: d.hash.clone(),
                commit: d.commit.clone(),
            })
            .collect();
        downstream.sort_by(|a, b| a.id.cmp(&b.id));

        // Evidence files: referenced, not evaluated.
        let mut evidence = Vec::new();
        for file in &opts.evidence {
            let bytes = std::fs::read(file).map_err(|e| {
                Error::Config(format!("cannot read evidence {}: {e}", file.display()))
            })?;
            let path = relative_to(&self.base, file).unwrap_or_else(|| {
                file.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            evidence.push(BundleEvidence {
                path,
                hash: crate::upstream::file_hash(&bytes),
            });
        }
        evidence.sort_by(|a, b| a.path.cmp(&b.path));
        evidence.dedup();

        let output = opts
            .output
            .clone()
            .unwrap_or_else(|| crate::bundle::default_path(&self.base, &ns));
        self.ensure_bundle_target(&output)?;
        let (commit, dirty) =
            crate::bundle::git_state(&self.base, relative_to(&self.base, &output).as_deref())?;
        if dirty && !opts.allow_dirty {
            return Err(Error::Git(
                "the project has uncommitted changes; commit them or use --allow-dirty".to_string(),
            ));
        }

        // Approval evidence (LLR-0047): exactly the range up to this commit.
        let mut warnings = Vec::new();
        let approvals = match &opts.approvals {
            None => None,
            Some(input) => {
                let Some(commit) = &commit else {
                    return Err(Error::Git(
                        "approval evidence needs a Git repository".to_string(),
                    ));
                };
                if input.range.to != *commit {
                    return Err(Error::Config(format!(
                        "approval range ends at {}, but the bundle is for {}",
                        crate::approvals::short(&input.range.to),
                        crate::approvals::short(commit)
                    )));
                }
                let expected = crate::approvals::range(
                    &self.base,
                    input.range.from.as_deref(),
                    commit,
                    relative_to(&self.base, &output).as_deref(),
                )?;
                if expected.commits != input.range.commits {
                    return Err(Error::Config(
                        "approval range does not match the first-parent history".to_string(),
                    ));
                }
                let previous = crate::approvals::previous_bundle_commit(
                    &self.base,
                    &relative_to(&self.base, &output).unwrap_or_default(),
                );
                if previous.is_some() && previous != input.range.from {
                    warnings.push(format!(
                        "approval range starts at {}, the previous bundle is for {}",
                        input
                            .range
                            .from
                            .as_deref()
                            .map_or("the first commit", |f| { crate::approvals::short(f) }),
                        previous
                            .as_deref()
                            .map(crate::approvals::short)
                            .unwrap_or_default()
                    ));
                }
                Some(crate::approvals::evidence(
                    &input.host,
                    &input.repository,
                    &input.range,
                    &input.changes,
                )?)
            }
        };

        self.scan(None, true)?;
        let graph = self.graph()?;
        let deep = crate::downstream::deep_coverage(
            &graph,
            &crate::downstream::recorded_deep(&self.collected()?),
        );
        let qualify = |id: &str| req_lib::namespace::qualify_id(id, Some(&ns));
        let rel = |p: &Path| normalize_path(p, &self.base).to_string_lossy().into_owned();
        let mut requirements: Vec<BundleRequirement> = local_requirements(&graph)
            .into_iter()
            .map(|req| {
                let hash = crate::suspect::content_hash(&req);
                let mut code_refs: Vec<BundleCodeRef> = graph
                    .code_refs
                    .get(&req.id)
                    .into_iter()
                    .flatten()
                    .map(|c| BundleCodeRef {
                        file: rel(&c.file),
                        line: c.line,
                        line_end: c.line_end,
                        symbol: c.symbol.clone(),
                    })
                    .collect();
                code_refs.sort();
                code_refs.dedup();
                let mut verified_in: Vec<String> = graph
                    .links
                    .iter()
                    .filter(|l| l.link_type == LinkType::Verifies && l.target == req.id)
                    .map(|l| rel(Path::new(&l.source)))
                    .collect();
                verified_in.sort();
                verified_in.dedup();

                let mut q = req.clone();
                req_lib::namespace::qualify_requirement(&mut q, Some(&ns));
                let parents = q
                    .parents()
                    .into_iter()
                    .map(|p| (p.to_string(), q.parent_hashes.get(p).cloned()))
                    .collect();
                BundleRequirement {
                    id: q.id.clone(),
                    kind: req.req_type.def().prefix.to_string(),
                    status: req.status.as_str().to_string(),
                    title: normalise_text(&req.title),
                    text: normalise_text(&req.text),
                    hash,
                    parents,
                    code_refs,
                    verified_in,
                    deep: deep.get(&req.id).map(|d| req_lib::DeepCoverage {
                        covered: d.covered,
                        missing: d
                            .missing
                            .iter()
                            .map(|m| req_lib::MissingPath {
                                path: m.path.iter().map(|p| qualify(p)).collect(),
                                reason: m.reason,
                            })
                            .collect(),
                    }),
                }
            })
            .collect();
        requirements.sort_by(|a, b| a.id.cmp(&b.id));

        let bundle = TraceBundle {
            bundle_version: BUNDLE_VERSION,
            project_id: ns.clone(),
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            kinds: self.config.kinds.clone(),
            commit: commit.clone(),
            dirty,
            upstream,
            downstream,
            evidence,
            requirements,
            coverage: self.coverage()?,
            approvals,
        };
        let content = crate::bundle::render(&bundle)?;
        let unchanged = std::fs::read(&output).is_ok_and(|old| old == content.as_bytes());
        if !unchanged {
            if let Some(parent) = output.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&output, &content)?;
        }
        Ok(crate::bundle::PublishResult {
            path: output,
            hash: crate::upstream::file_hash(content.as_bytes()),
            unchanged,
            project_id: ns,
            commit,
            dirty,
            requirements: bundle.requirements.len(),
            upstream: bundle.upstream.iter().map(|u| u.id.clone()).collect(),
            downstream: bundle.downstream.iter().map(|d| d.id.clone()).collect(),
            evidence: bundle.evidence.len(),
            approval_findings: bundle
                .approvals
                .as_ref()
                .map(crate::approvals::finding_messages)
                .unwrap_or_default(),
            warnings,
        })
    }

    /// The commit range whose approvals `req publish --approvals` records
    /// (LLR-0047): from `since` or the commit of the bundle committed at
    /// `HEAD`, to the commit the bundle will record. Local Git only.
    // REQ: LLR-0047
    pub fn approval_range(
        &self,
        since: Option<&str>,
        output: Option<&Path>,
    ) -> Result<req_lib::ApprovalRange> {
        let ns = self.namespace().ok_or_else(|| {
            Error::Config("approval evidence needs a project_id in .req/config.toml".to_string())
        })?;
        let output = output
            .map(Path::to_path_buf)
            .unwrap_or_else(|| crate::bundle::default_path(&self.base, ns));
        let rel = crate::bundle::relative_to(&self.base, &output);
        let (commit, _) = crate::bundle::git_state(&self.base, rel.as_deref())?;
        let commit = commit
            .ok_or_else(|| Error::Git("approval evidence needs a Git repository".to_string()))?;
        let from = match since {
            Some(since) => Some(since.to_string()),
            None => Some(
                rel.as_deref()
                    .and_then(|rel| crate::approvals::previous_bundle_commit(&self.base, rel))
                    .ok_or_else(|| {
                        Error::Config(
                            "no bundle is committed at HEAD; give the start with --since <ref>"
                                .to_string(),
                        )
                    })?,
            ),
        };
        crate::approvals::range(&self.base, from.as_deref(), &commit, rel.as_deref())
    }

    /// Approval findings recorded in this project's bundle (LLR-0047); empty
    /// without a readable bundle at the default path.
    // REQ: LLR-0047
    pub fn approval_findings(&self) -> Result<Vec<String>> {
        let Some(ns) = self.namespace() else {
            return Ok(Vec::new());
        };
        let path = crate::bundle::default_path(&self.base, ns);
        if !path.is_file() {
            return Ok(Vec::new());
        }
        Ok(crate::bundle::read_bundle(&path)
            .ok()
            .and_then(|(b, _)| b.approvals)
            .map(|a| crate::approvals::finding_messages(&a))
            .unwrap_or_default())
    }

    // ── Analysis ──────────────────────────────────────────────────────────────

    /// Calculate coverage statistics.
    // REQ: LLR-0034
    pub fn coverage(&self) -> Result<Coverage> {
        self.cache.calculate_coverage()
    }

    /// The fulfilment state of every local requirement (LLR-0058): what its
    /// kind expects (children, code and test, or a verifying test) decides
    /// between `missing`, `partial` and `fulfilled`; suspect or unconfirmed
    /// links and `draft` lower `fulfilled` to `partial`; deprecated and
    /// rejected requirements are `retired`.
    // REQ: LLR-0058
    pub fn fulfilment(&self) -> Result<std::collections::BTreeMap<String, FulfilmentState>> {
        use crate::suspect::{LinkState, link_state};
        use req_lib::KindRole;
        use std::collections::BTreeMap;

        let graph = self.graph()?;
        let deep = if self.collected()?.is_empty() {
            BTreeMap::new()
        } else {
            self.deep_coverage()?
        };
        let verified: HashSet<&str> = graph
            .links
            .iter()
            .filter(|l| l.link_type == req_lib::LinkType::Verifies)
            .map(|l| l.target.as_str())
            .collect();
        let local = |id: &str| req_lib::namespace::split_namespace(id).0.is_none();

        fn eval(
            id: &str,
            graph: &TraceGraph,
            deep: &BTreeMap<String, req_lib::DeepCoverage>,
            verified: &HashSet<&str>,
            memo: &mut BTreeMap<String, FulfilmentState>,
            visiting: &mut Vec<String>,
        ) -> FulfilmentState {
            if let Some(done) = memo.get(id) {
                return done.clone();
            }
            let Some(req) = graph.get_requirement(id) else {
                return FulfilmentState {
                    state: Fulfilment::Missing,
                    reasons: vec![format!("{id} does not exist")],
                };
            };
            if matches!(
                req.status,
                RequirementStatus::Deprecated | RequirementStatus::Rejected
            ) {
                let s = FulfilmentState {
                    state: Fulfilment::Retired,
                    reasons: vec![req.status.as_str().to_string()],
                };
                memo.insert(id.to_string(), s.clone());
                return s;
            }
            if visiting.iter().any(|v| v == id) {
                return FulfilmentState {
                    state: Fulfilment::Partial,
                    reasons: vec!["parent cycle".to_string()],
                };
            }
            visiting.push(id.to_string());
            let mut reasons = Vec::new();
            let across_levels = |reasons: &mut Vec<String>| {
                if deep.get(id).is_some_and(|d| d.covered) {
                    Fulfilment::Fulfilled
                } else {
                    reasons.push("not covered across levels".to_string());
                    Fulfilment::Partial
                }
            };
            let mut state = match req.req_type.role() {
                KindRole::TopLevel | KindRole::Intermediate if graph.refined_downstream(id) => {
                    across_levels(&mut reasons)
                }
                KindRole::TopLevel | KindRole::Intermediate => {
                    let children: Vec<String> = graph
                        .get_children(id)
                        .into_iter()
                        .filter(|c| c.req_type.role() != KindRole::Verification)
                        .map(|c| c.id.clone())
                        .collect();
                    let states: Vec<(String, FulfilmentState)> = children
                        .into_iter()
                        .map(|c| {
                            let s = eval(&c, graph, deep, verified, memo, visiting);
                            (c, s)
                        })
                        .filter(|(_, s)| s.state != Fulfilment::Retired)
                        .collect();
                    if states.is_empty() {
                        reasons.push("no children".to_string());
                        Fulfilment::Missing
                    } else {
                        for (c, s) in &states {
                            match s.state {
                                Fulfilment::Missing => reasons.push(format!("child {c} missing")),
                                Fulfilment::Partial => reasons.push(format!("child {c} partial")),
                                _ => {}
                            }
                        }
                        if reasons.is_empty() {
                            Fulfilment::Fulfilled
                        } else {
                            Fulfilment::Partial
                        }
                    }
                }
                KindRole::Implementation if graph.refined_downstream(id) => {
                    across_levels(&mut reasons)
                }
                KindRole::Implementation => {
                    let has_code = graph.code_refs.get(id).is_some_and(|r| !r.is_empty());
                    match (has_code, verified.contains(id)) {
                        (false, _) => {
                            reasons.push("no code".to_string());
                            Fulfilment::Missing
                        }
                        (true, false) => {
                            reasons.push("no verifying test".to_string());
                            Fulfilment::Partial
                        }
                        (true, true) => Fulfilment::Fulfilled,
                    }
                }
                // Tests usually verify the specified requirement, not the
                // test specification itself (CLAUDE.md): either counts.
                KindRole::Verification => {
                    if verified.contains(id) || req.parents().iter().any(|p| verified.contains(p)) {
                        Fulfilment::Fulfilled
                    } else {
                        reasons.push("no verifying test".to_string());
                        Fulfilment::Missing
                    }
                }
            };
            // Links to review and drafts lower `fulfilled` to `partial`.
            for parent in req.parents() {
                if let Some(p) = graph.get_requirement(parent) {
                    match link_state(req, p) {
                        LinkState::Suspect => {
                            reasons.push(format!("parent {parent} changed (suspect)"))
                        }
                        LinkState::Unconfirmed => {
                            reasons.push(format!("link to {parent} unconfirmed"))
                        }
                        _ => continue,
                    }
                    if state == Fulfilment::Fulfilled {
                        state = Fulfilment::Partial;
                    }
                }
            }
            if req.status == RequirementStatus::Draft {
                reasons.push("draft".to_string());
                if state == Fulfilment::Fulfilled {
                    state = Fulfilment::Partial;
                }
            }
            visiting.pop();
            let s = FulfilmentState { state, reasons };
            memo.insert(id.to_string(), s.clone());
            s
        }

        let mut memo = BTreeMap::new();
        let mut ids: Vec<String> = graph
            .requirements
            .values()
            .filter(|r| local(&r.id))
            .map(|r| r.id.clone())
            .collect();
        ids.sort();
        let mut out = BTreeMap::new();
        for id in ids {
            let s = eval(&id, &graph, &deep, &verified, &mut memo, &mut Vec::new());
            out.insert(id, s);
        }
        Ok(out)
    }

    /// Requirements expected to be implemented that have no verifying test,
    /// without those refined (and verified) downstream (LLR-0046, LLR-0053).
    // REQ: LLR-0053
    pub fn requirements_without_tests(&self) -> Result<Vec<String>> {
        let graph = self.graph()?;
        Ok(self
            .cache
            .get_llrs_without_tests()?
            .into_iter()
            .filter(|id| !graph.refined_downstream(id))
            .collect())
    }

    /// The violations of the given `--fail-on` rules, one line each; `diff`
    /// is the comparison of `req check --diff` (needed by
    /// `approval-with-code`) (LLR-0053).
    // REQ: LLR-0053
    pub fn rule_violations(
        &self,
        rules: &[FailOnRule],
        diff: Option<&crate::diff::RequirementDiff>,
    ) -> Result<Vec<String>> {
        let mut violations = Vec::new();
        if rules.contains(&FailOnRule::Suspect) {
            let suspect = self.gaps()?.suspect;
            if !suspect.is_empty() {
                violations.push(format!("suspect links: {}", suspect.join(", ")));
            }
        }
        // REQ: LLR-0047
        if rules.contains(&FailOnRule::Unapproved) {
            let findings = self.approval_findings()?;
            if !findings.is_empty() {
                violations.push(format!("unapproved changes: {}", findings.join("; ")));
            }
        }
        // REQ: LLR-0046
        if rules.contains(&FailOnRule::Outdated) {
            let outdated = self.gaps()?.outdated_link;
            if !outdated.is_empty() {
                let list: Vec<String> = outdated
                    .iter()
                    .map(|l| format!("{} → {}", l.parent, l.child))
                    .collect();
                violations.push(format!("outdated links: {}", list.join(", ")));
            }
        }
        if rules.contains(&FailOnRule::ApprovalWithCode)
            && let Some(d) = diff.filter(|d| d.approval_with_code())
        {
            violations.push(format!(
                "approval with code: {} approved while {} source file(s) changed",
                d.approvals.join(", "),
                d.source_files_changed.len()
            ));
        }
        Ok(violations)
    }

    /// Where each tag on an unknown ID was found, as `file:line` relative to
    /// the project (LLR-0050).
    // REQ: LLR-0050
    pub fn undefined_ref_places(&self) -> Result<HashMap<String, Vec<String>>> {
        let mut places: HashMap<String, Vec<String>> = HashMap::new();
        for (id, file, line) in self.cache.get_undefined_refs()? {
            let file = normalize_path(&file, &self.base);
            places
                .entry(id)
                .or_default()
                .push(format!("{}:{line}", file.display()));
        }
        for list in places.values_mut() {
            list.sort();
            list.dedup();
        }
        Ok(places)
    }

    /// Find all traceability gaps (structural only — no import staleness).
    // REQ: LLR-0050
    pub fn gaps(&self) -> Result<TraceGaps> {
        let graph = self.graph()?;
        let mut gaps = graph.find_gaps();
        // Tags on unknown IDs are kept by the scan (LLR-0050).
        for (id, _, _) in self.cache.get_undefined_refs()? {
            if !gaps.code_refs_undefined.contains(&id) {
                gaps.code_refs_undefined.push(id);
            }
        }
        gaps.code_refs_undefined.sort();
        // REQ: LLR-0046
        let collected = self.collected()?;
        if let (Some(ns), false) = (self.namespace(), collected.is_empty()) {
            let deep = crate::downstream::deep_coverage(
                &graph,
                &crate::downstream::recorded_deep(&collected),
            );
            for (id, d) in &deep {
                let top = graph.get_requirement(id).is_some_and(|r| {
                    r.parents()
                        .iter()
                        .all(|p| req_lib::namespace::split_namespace(p).0.is_some())
                });
                if top {
                    gaps.not_covered.extend(d.missing.iter().cloned());
                }
            }
            gaps.not_covered.sort();
            let requirements = self.local_requirement_map();
            let local = crate::downstream::LocalNode {
                ns,
                requirements: &requirements,
                baseline: "",
                verify_claim: None,
            };
            for c in &collected {
                gaps.outdated_link.extend(
                    crate::downstream::outdated_links(&c.bundle, &local)
                        .into_iter()
                        .map(|(child, parent)| crate::trace::OutdatedLink { child, parent }),
                );
            }
            gaps.outdated_link.sort();
        }
        Ok(gaps)
    }

    /// Find all traceability gaps including import staleness flags.
    // REQ: LLR-0037
    pub fn gaps_full(&self) -> Result<TraceGaps> {
        let mut gaps = self.gaps()?;
        for (id, status) in self.cache.get_flagged_imports()? {
            match status.as_str() {
                "stale" => gaps.import_stale.push(id),
                "orphaned" => gaps.import_orphaned.push(id),
                _ => {}
            }
        }
        gaps.import_stale.sort();
        gaps.import_orphaned.sort();
        Ok(gaps)
    }

    /// Validate all traceability links, returning issues (including import staleness).
    // REQ: LLR-0037
    // REQ: LLR-0050
    pub fn validate(&self) -> Result<Vec<ValidationIssue>> {
        let full_gaps = self.gaps_full()?;
        let graph = self.graph()?;
        // Re-use graph.validate() but inject the import flags from the full gaps
        let mut issues = graph.validate_with_gaps(full_gaps);
        // Tags on unknown IDs name their places (LLR-0050, follow-up B11).
        let places = self.undefined_ref_places()?;
        for issue in &mut issues {
            if let Some(id) = &issue.requirement_id
                && issue
                    .message
                    .starts_with("Code references undefined requirement")
                && let Some(at) = places.get(id)
            {
                issue.message = format!("{} at {}", issue.message, at.join(", "));
            }
        }
        // REQ: LLR-0044
        for (severity, message) in crate::upstream::verify(
            &self.base,
            &self.config.requirements_path(&self.base),
            self.config.upstreams()?,
        ) {
            issues.push(ValidationIssue {
                severity,
                message,
                requirement_id: None,
            });
        }
        // Duplicate IDs in the requirement files (LLR-0050).
        // lower-case ID → (IDs as written, files)
        let mut files_by_id: std::collections::BTreeMap<
            String,
            (std::collections::BTreeSet<String>, Vec<String>),
        > = Default::default();
        let (mut local, unreadable) = self.read_local_requirements_checked();
        for (path, e) in unreadable {
            issues.push(ValidationIssue {
                severity: crate::trace::Severity::Error,
                message: format!(
                    "{} cannot be read: {e}",
                    normalize_path(&path, &self.base).display()
                ),
                requirement_id: None,
            });
        }
        self.canonicalize(&mut local);
        for req in local {
            let file = req
                .source_file
                .as_deref()
                .map(|f| normalize_path(f, &self.base).to_string_lossy().into_owned())
                .unwrap_or_default();
            // Case-insensitive: such IDs name the same file on Windows/macOS.
            let entry = files_by_id.entry(req.id.to_ascii_lowercase()).or_default();
            entry.0.insert(req.id);
            entry.1.push(file);
        }
        for (ids, mut files) in files_by_id.into_values().filter(|(_, f)| f.len() > 1) {
            files.sort();
            let shown: Vec<String> = ids.iter().map(|i| format!("'{i}'")).collect();
            let id = ids.into_iter().next().unwrap_or_default();
            issues.push(ValidationIssue {
                severity: crate::trace::Severity::Error,
                message: format!(
                    "{} is defined in more than one file: {}",
                    shown.join(" / "),
                    files.join(", ")
                ),
                requirement_id: Some(id),
            });
        }
        // REQ: LLR-0047
        for message in self.approval_findings()? {
            issues.push(ValidationIssue {
                severity: crate::trace::Severity::Warning,
                message,
                requirement_id: None,
            });
        }
        // REQ: LLR-0046
        if let Some(ns) = self.namespace() {
            let configured = self.config.downstreams()?;
            if !configured.is_empty() || crate::downstream::lock_path(&self.base).exists() {
                let requirements = self.local_requirement_map();
                let baseline = crate::upstream::current_baseline(&self.base, &self.config)?;
                let verifier = |b: &req_lib::TraceBundle| self.verify_baseline_claim(ns, b);
                let local = crate::downstream::LocalNode {
                    ns,
                    requirements: &requirements,
                    baseline: &baseline,
                    verify_claim: Some(&verifier),
                };
                for (severity, message) in crate::downstream::verify(&self.base, configured, &local)
                {
                    issues.push(ValidationIssue {
                        severity,
                        message,
                        requirement_id: None,
                    });
                }
            }
        }
        issues.sort_by(|a, b| {
            a.requirement_id
                .as_deref()
                .unwrap_or("")
                .cmp(b.requirement_id.as_deref().unwrap_or(""))
                .then(a.message.cmp(&b.message))
        });
        Ok(issues)
    }

    /// Compare the requirement files at `git_ref` with the working tree and
    /// list the source files changed since `git_ref`.
    // REQ: LLR-0042
    // REQ: LLR-0048
    pub fn diff_against(&self, git_ref: &str) -> Result<crate::diff::RequirementDiff> {
        let req_dir = self.config.requirements_path(&self.base);
        let adapter = self.markdown();
        let (old, unreadable) = if req_dir.is_dir() {
            crate::diff::requirements_at_ref(&req_dir, git_ref, &adapter)?
        } else {
            crate::diff::validate_ref(git_ref)?;
            (Vec::new(), Vec::new())
        };
        let new = if req_dir.is_dir() {
            self.read_local_requirements()
        } else {
            Vec::new()
        };
        let (mut old, mut new) = (old, new);
        self.canonicalize(&mut old);
        self.canonicalize(&mut new);
        let mut diff = crate::diff::diff_requirements(&old, &new);
        diff.decisions = crate::diff::requirement_decisions(&old, &new);
        diff.decisions
            .extend(crate::diff::file_decisions(&self.base, git_ref)?);
        diff.decisions.sort();
        diff.base_ref = git_ref.to_string();
        diff.unreadable = unreadable;
        diff.source_files_changed = crate::diff::changed_source_files(&self.base, git_ref)?;
        Ok(diff)
    }

    /// Trace tree for a requirement.
    pub fn trace_tree(&self, id: &str) -> Result<String> {
        let id = self.local_id(id);
        let id = id.as_str();
        let graph = self.graph()?;
        graph
            .trace_tree(id, 0)
            .ok_or_else(|| Error::RequirementNotFound(id.to_string()))
    }

    /// Impact analysis for a requirement.
    pub fn impact(&self, id: &str) -> Result<ImpactResult> {
        let id = self.local_id(id);
        let id = id.as_str();
        let graph = self.graph()?;
        if !graph.requirements.contains_key(id) {
            return Err(Error::RequirementNotFound(id.to_string()));
        }
        Ok(graph.impact_analysis(id))
    }

    // ── Audit ─────────────────────────────────────────────────────────────────

    /// Run the triviality detector across all code refs for one LLR, or all LLRs.
    // REQ: LLR-0026
    // REQ: LLR-0034
    pub fn audit_triviality(&self, req_id: Option<&str>) -> Result<Vec<TrivialityReport>> {
        let req_id = req_id.map(|i| self.local_id(i));
        let req_id = req_id.as_deref();
        let refs: Vec<CodeRef> = if let Some(id) = req_id {
            self.cache.get_code_refs_for_requirement(id)?
        } else {
            self.cache.get_all_code_refs()?
        };

        // BTreeMap: reports come out sorted by requirement ID (LLR-0034).
        let mut by_req: std::collections::BTreeMap<String, Vec<req_lib::TrivialityFinding>> =
            std::collections::BTreeMap::new();

        for cr in &refs {
            let findings =
                triviality::analyse_code_ref(&cr.file, cr.line, cr.line_end, &cr.req_id)?;
            by_req
                .entry(cr.req_id.clone())
                .or_default()
                .extend(findings);
        }

        Ok(by_req
            .into_iter()
            .map(|(req_id, findings)| TrivialityReport { req_id, findings })
            .collect())
    }

    /// Build a criterion linkage report for a single LLR.
    // REQ: LLR-0029
    pub fn audit_criteria(&self, req_id: &str) -> Result<CriteriaReport> {
        let req_id = self.local_id(req_id);
        let req_id = req_id.as_str();
        let req = self
            .cache
            .get_requirement(req_id)?
            .ok_or_else(|| Error::RequirementNotFound(req_id.to_string()))?;

        // Parse acceptance criteria bullets from the requirement text
        let mut criteria_texts: Vec<String> = Vec::new();
        for line in req.text.lines() {
            let stripped = line.trim();
            if let Some(rest) = stripped
                .strip_prefix("- [ ]")
                .or_else(|| stripped.strip_prefix("- [x]"))
                .or_else(|| stripped.strip_prefix("- [X]"))
            {
                criteria_texts.push(rest.trim().to_string());
            }
        }

        let links = self.cache.get_criterion_links(req_id)?;
        let mut warnings: Vec<String> = Vec::new();

        let criteria: Vec<CriterionStatus> = criteria_texts
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let index = i + 1;
                let matching: Vec<_> = links.iter().filter(|(idx, _, _)| *idx == index).collect();
                let linked = !matching.is_empty();
                let test_file = matching.first().map(|(_, f, _)| f.clone());
                let test_line = matching.first().map(|(_, _, l)| *l);
                CriterionStatus {
                    index,
                    text: text.clone(),
                    linked,
                    test_file,
                    test_line,
                }
            })
            .collect();

        // Warn about any link indexes that exceed the criterion count
        let count = criteria_texts.len();
        for (idx, file, line) in &links {
            if *idx > count {
                warnings.push(format!(
                    "CRITERION tag #{}  at {}:{} references index beyond criterion count ({})",
                    idx,
                    file.display(),
                    line,
                    count
                ));
            }
        }

        Ok(CriteriaReport {
            req_id: req_id.to_string(),
            criteria,
            warnings,
        })
    }

    /// Parse a `cargo mutants --json` report and return per-LLR scores.
    // REQ: LLR-0027
    pub fn audit_mutation(&self, report_path: &Path) -> Result<MutationReport> {
        let code_refs = self.build_code_refs_by_req()?;
        mutation::parse_mutants_report(report_path, &code_refs)
    }

    /// Parse a `cargo llvm-cov --json` report and return per-LLR line coverage.
    // REQ: LLR-0028
    pub fn audit_coverage(&self, report_path: &Path) -> Result<Vec<LineCoverageScore>> {
        let code_refs = self.build_code_refs_by_req()?;
        coverage_map::parse_llvm_cov_report(report_path, &code_refs)
    }

    /// Build a full `AuditBundle` for one LLR.
    // REQ: LLR-0030
    pub fn audit_export(
        &self,
        req_id: &str,
        mutation_report: Option<&Path>,
        coverage_report: Option<&Path>,
    ) -> Result<AuditBundle> {
        let llr = self
            .cache
            .get_requirement(req_id)?
            .ok_or_else(|| Error::RequirementNotFound(req_id.to_string()))?;

        let hlr = if let Some(parent_id) = &llr.parent {
            self.cache.get_requirement(parent_id)?
        } else {
            None
        };

        let impl_refs = self.cache.get_code_refs_for_requirement(req_id)?;
        let test_refs = self.cache.get_verifies_refs(req_id)?;

        let implementation_spans = impl_refs.iter().map(read_span).collect::<Vec<_>>();
        let test_spans = test_refs.iter().map(read_span).collect::<Vec<_>>();

        let triviality_findings = {
            let mut findings = Vec::new();
            for cr in &impl_refs {
                findings.extend(triviality::analyse_code_ref(
                    &cr.file,
                    cr.line,
                    cr.line_end,
                    req_id,
                )?);
            }
            findings
        };

        let criteria_report = self.audit_criteria(req_id)?;
        let acceptance_criteria: Vec<AuditCriterion> = criteria_report
            .criteria
            .iter()
            .map(|cs| {
                let test_locations = cs
                    .test_file
                    .as_ref()
                    .map(|f| {
                        vec![SourceSpan {
                            req_id: req_id.to_string(),
                            file: f.clone(),
                            line: cs.test_line.unwrap_or(0),
                            line_end: None,
                            source_text: String::new(),
                            read_warning: None,
                        }]
                    })
                    .unwrap_or_default();
                AuditCriterion {
                    index: cs.index,
                    text: cs.text.clone(),
                    linked: cs.linked,
                    test_locations,
                }
            })
            .collect();

        let criterion_coverage = criteria_report.criteria;

        let mutation_score = if let Some(path) = mutation_report {
            let code_refs = self.build_code_refs_by_req()?;
            let report = mutation::parse_mutants_report(path, &code_refs)?;
            report.scores.into_iter().find(|s| s.req_id == req_id)
        } else {
            None
        };

        let line_coverage_score = if let Some(path) = coverage_report {
            let code_refs = self.build_code_refs_by_req()?;
            let scores = coverage_map::parse_llvm_cov_report(path, &code_refs)?;
            scores.into_iter().find(|s| s.req_id == req_id)
        } else {
            None
        };

        let mut warnings = criteria_report.warnings;
        for span in implementation_spans.iter().chain(test_spans.iter()) {
            if let Some(w) = &span.read_warning {
                warnings.push(w.clone());
            }
        }

        Ok(AuditBundle {
            schema_version: AUDIT_SCHEMA_VERSION.to_string(),
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            generated_at: chrono::Utc::now().to_rfc3339(),
            llr,
            hlr,
            acceptance_criteria,
            implementation_spans,
            test_spans,
            triviality_findings,
            mutation_score,
            line_coverage_score,
            criterion_coverage,
            prompt_hint: AUDIT_PROMPT_HINT.to_string(),
            warnings,
        })
    }

    /// Check author independence between implementation and test spans for one LLR (or all).
    // REQ: LLR-0031
    pub fn audit_independence(&self, req_id: Option<&str>) -> Result<IndependenceResult> {
        let req_id = req_id.map(|i| self.local_id(i));
        let req_id = req_id.as_deref();
        let (impl_refs, test_refs) = if let Some(id) = req_id {
            (
                self.cache.get_code_refs_for_requirement(id)?,
                self.cache.get_verifies_refs(id)?,
            )
        } else {
            (
                self.cache.get_all_code_refs()?,
                self.cache.get_all_verifies_refs()?,
            )
        };
        independence::check_independence(&self.base, &impl_refs, &test_refs)
    }

    /// Build a `HashMap<req_id, Vec<CodeRef>>` from all cached code refs.
    fn build_code_refs_by_req(&self) -> Result<HashMap<String, Vec<CodeRef>>> {
        let all = self.cache.get_all_code_refs()?;
        let mut map: HashMap<String, Vec<CodeRef>> = HashMap::new();
        for cr in all {
            map.entry(cr.req_id.clone()).or_default().push(cr);
        }
        // Deduplicate: multiple scan runs produce rows with the same (file, line)
        // but different line_end values (e.g. None from an old scan vs Some(x)
        // from a newer scan that added function-body extension).  For each
        // (file, line) key, keep the entry with the widest line_end (Some wins
        // over None; larger end wins over smaller).
        for refs in map.values_mut() {
            // Sort so that entries with Some(line_end) come before None.
            refs.sort_by(|a, b| {
                let key_a = (
                    a.file.to_string_lossy().into_owned(),
                    a.line,
                    a.line_end.unwrap_or(0),
                );
                let key_b = (
                    b.file.to_string_lossy().into_owned(),
                    b.line,
                    b.line_end.unwrap_or(0),
                );
                key_b.cmp(&key_a) // descending: largest line_end first
            });
            let mut seen: std::collections::HashSet<(String, usize)> =
                std::collections::HashSet::new();
            refs.retain(|cr| seen.insert((cr.file.to_string_lossy().into_owned(), cr.line)));
        }
        Ok(map)
    }

    // ── Export / Import ───────────────────────────────────────────────────────

    /// Export requirements as JSON or Markdown. `"ai-context"` is also accepted (used by MCP).
    // REQ: LLR-0034
    pub fn export(&self, format: &str, id: Option<&str>) -> Result<String> {
        let id = id.map(|i| self.local_id(i));
        let id = id.as_deref();
        let graph = self.graph()?;

        match format {
            "json" => {
                let mut requirements: Vec<Requirement> = if let Some(req_id) = id {
                    vec![
                        graph
                            .get_requirement(req_id)
                            .ok_or_else(|| Error::RequirementNotFound(req_id.to_string()))?
                            .clone(),
                    ]
                } else {
                    local_requirements(&graph)
                };
                requirements.sort_by(|a, b| a.id.cmp(&b.id));
                self.qualify_for_export(&mut requirements);
                Ok(serde_json::to_string_pretty(&requirements)?)
            }
            "ai-context" | "ai" => {
                let coverage = graph.calculate_coverage();
                let mut requirements: Vec<Requirement> =
                    graph.requirements.values().cloned().collect();
                requirements.sort_by(|a, b| a.id.cmp(&b.id));
                let mut code_refs: Vec<CodeRef> =
                    graph.code_refs.values().flatten().cloned().collect();
                code_refs.sort_by(|a, b| {
                    a.req_id
                        .cmp(&b.req_id)
                        .then(a.file.to_string_lossy().cmp(&b.file.to_string_lossy()))
                        .then(a.line.cmp(&b.line))
                });
                let code_refs: Vec<CodeRef> = code_refs
                    .into_iter()
                    .map(|mut cr| {
                        cr.file = normalize_path(&cr.file, &self.base);
                        cr
                    })
                    .collect();
                let mut links = graph.links;
                let mut code_refs = code_refs;
                if let Some(ns) = self.namespace() {
                    let q = |id: &str| req_lib::namespace::qualify_id(id, Some(ns));
                    self.qualify_for_export(&mut requirements);
                    for link in &mut links {
                        // Verifies links have a file path as source.
                        if link.link_type != LinkType::Verifies {
                            link.source = q(&link.source);
                        }
                        link.target = q(&link.target);
                    }
                    for cr in &mut code_refs {
                        cr.req_id = q(&cr.req_id);
                    }
                }
                let export = AiExport::new(requirements, links, code_refs, coverage);
                Ok(serde_json::to_string_pretty(&export)?)
            }
            "markdown" | "md" => {
                let mut requirements: Vec<Requirement> = if let Some(req_id) = id {
                    vec![
                        graph
                            .get_requirement(req_id)
                            .ok_or_else(|| Error::RequirementNotFound(req_id.to_string()))?
                            .clone(),
                    ]
                } else {
                    local_requirements(&graph)
                };
                requirements.sort_by(|a, b| a.id.cmp(&b.id));
                self.qualify_for_export(&mut requirements);
                let adapter = self.markdown();
                let parts: Vec<String> = requirements
                    .iter()
                    .map(|r| adapter.format_to_string(r))
                    .collect::<Result<Vec<_>>>()?;
                Ok(parts.join("\n\n---\n\n"))
            }
            _ => Err(Error::Config(format!("Unknown export format: {}", format))),
        }
    }

    /// Import requirements from a file.
    // REQ: LLR-0037
    pub fn import(
        &self,
        input: &Path,
        format: &str,
        provenance: Option<&str>,
    ) -> Result<Vec<Requirement>> {
        let requirements = self.read_import(input, format)?;
        self.store_import(requirements, input, provenance)
    }

    /// Read the requirements of an import file in canonical form.
    fn read_import(&self, input: &Path, format: &str) -> Result<Vec<Requirement>> {
        let mut requirements = match format {
            "json" => JsonAdapter::with_kinds(self.kinds().clone()).read(input)?,
            "markdown" | "md" => self.markdown().read(input)?,
            _ => return Err(Error::Config(format!("Unknown import format: {}", format))),
        };
        self.canonicalize(&mut requirements);
        Ok(requirements)
    }

    /// Import for an AI assistant (LLR-0048): creates new requirements and
    /// updates existing `draft` ones only, always as `draft`. A batch that
    /// would touch a requirement that is not `draft` is refused as a whole.
    // REQ: LLR-0048
    pub fn import_drafts(
        &self,
        input: &Path,
        format: &str,
        provenance: Option<&str>,
    ) -> Result<Vec<Requirement>> {
        let mut requirements = self.read_import(input, format)?;
        let existing = self.local_requirement_map();
        let mut decided: Vec<String> = Vec::new();
        for req in &requirements {
            let current = match existing.get(&req.id) {
                Some(r) => Some(r.status),
                None => self.cache.get_requirement(&req.id)?.map(|r| r.status),
            };
            if current.is_some_and(|s| s != RequirementStatus::Draft) {
                decided.push(req.id.clone());
            }
        }
        if !decided.is_empty() {
            decided.sort();
            return Err(Error::Config(format!(
                "refused: the import would change requirements that are not draft ({}); \
                 only a person may change them",
                decided.join(", ")
            )));
        }
        for req in &mut requirements {
            req.status = RequirementStatus::Draft;
        }
        // Re-importing a draft must not confirm its links (LLR-0048).
        let keep: HashMap<String, std::collections::BTreeMap<String, String>> = requirements
            .iter()
            .filter_map(|r| {
                let current = existing.get(&r.id)?;
                Some((r.id.clone(), current.parent_hashes.clone()))
            })
            .collect();
        self.store_import_keeping(requirements, input, provenance, &keep)
    }

    /// Store imported requirements and record their source (LLR-0037).
    /// Store requirements read from `input` by an adapter outside the engine
    /// (ReqIF): like `import`, including the recorded source for staleness
    /// (follow-up review B14).
    // REQ: LLR-0037
    pub fn import_read(
        &self,
        mut requirements: Vec<Requirement>,
        input: &Path,
        provenance: Option<&str>,
    ) -> Result<Vec<Requirement>> {
        self.canonicalize(&mut requirements);
        self.store_import(requirements, input, provenance)
    }

    fn store_import(
        &self,
        requirements: Vec<Requirement>,
        input: &Path,
        provenance: Option<&str>,
    ) -> Result<Vec<Requirement>> {
        self.store_import_keeping(requirements, input, provenance, &HashMap::new())
    }

    fn store_import_keeping(
        &self,
        requirements: Vec<Requirement>,
        input: &Path,
        provenance: Option<&str>,
        keep: &HashMap<String, std::collections::BTreeMap<String, String>>,
    ) -> Result<Vec<Requirement>> {
        let mut requirements = requirements;
        if let Some(p) = provenance {
            for req in &mut requirements {
                req.attributes
                    .insert("provenance".to_string(), p.to_string());
            }
        }
        self.store_requirements_keeping(&requirements, keep)?;

        // Record import source so staleness can be detected on future scans
        let abs_input = if input.is_absolute() {
            input.to_path_buf()
        } else {
            self.base.join(input)
        };
        if let Ok(hash) = sha256_file(&abs_input) {
            for req in &requirements {
                self.cache
                    .upsert_import_source(&req.id, &abs_input, &hash)?;
            }
        }

        Ok(requirements)
    }

    /// Import AI suggestions.
    // REQ: LLR-0037
    // REQ: LLR-0041
    // REQ: LLR-0012
    pub fn import_ai(
        &self,
        suggestions: AiSuggestions,
        options: ImportOptions,
    ) -> Result<ImportResult> {
        let mut suggestions = suggestions;
        for sg in &mut suggestions.suggestions {
            sg.id = sg.id.as_deref().map(|i| self.local_id(i));
            sg.parent = sg.parent.as_deref().map(|p| self.local_id(p));
        }
        // Checked against the files (source of truth) and the cache, so a
        // stale or missing cache cannot lead to an overwrite.
        let mut local = self.local_requirement_map();
        for req in self.cache.get_all_requirements()? {
            local.entry(req.id.clone()).or_insert(req);
        }
        let external = self.external_requirements()?;
        let ctx = crate::ai_import::ImportContext {
            kinds: self.kinds(),
            local: &local,
            external: &external,
        };
        let mut result =
            crate::ai_import::plan_import(suggestions, &ctx, options.provenance.as_deref());

        if options.dry_run || result.imported.is_empty() {
            return Ok(result);
        }
        result.imported = self.create_requirements(&result.imported)?;

        // Record import source for staleness detection (LLR-0037)
        if let Some(ref path) = options.source_path {
            let abs = if path.is_absolute() {
                path.clone()
            } else {
                self.base.join(path)
            };
            if let Ok(hash) = sha256_file(&abs) {
                for req in &result.imported {
                    self.cache.upsert_import_source(&req.id, &abs, &hash)?;
                }
            }
        }
        Ok(result)
    }

    /// Create new requirements: never replaces an existing file. Parent
    /// hashes are recorded (parents may be part of the batch or upstream);
    /// the files are written first, then the cache. All or nothing: if any
    /// target file exists, nothing is written.
    // REQ: LLR-0012
    // REQ: LLR-0041
    // REQ: LLR-0049
    pub fn create_requirements(&self, requirements: &[Requirement]) -> Result<Vec<Requirement>> {
        let mut requirements = requirements.to_vec();
        self.canonicalize(&mut requirements);
        for req in &requirements {
            self.ensure_local(&req.id)?;
        }
        self.ensure_safe(&requirements)?;
        self.ensure_no_case_collision(&requirements)?;
        for req in &requirements {
            if self.requirement_path(req).exists() || self.cache.requirement_exists(&req.id)? {
                return Err(Error::DuplicateId(req.id.clone()));
            }
        }
        let batch: HashMap<String, Requirement> = requirements
            .iter()
            .map(|r| (r.id.clone(), r.clone()))
            .collect();
        let external = self.external_requirements()?;
        let local = self.local_requirement_map();
        let mut stamped = Vec::with_capacity(requirements.len());
        for mut req in requirements {
            let mut lookup_err = None;
            crate::suspect::stamp_parent_hashes(&mut req, |id| {
                if let Some(r) = batch.get(id) {
                    return Some(r.clone());
                }
                if req_lib::namespace::split_namespace(id).0.is_some() {
                    return external.iter().find(|e| e.id == id).cloned();
                }
                if let Some(r) = local.get(id) {
                    return Some(r.clone());
                }
                self.cache.get_requirement(id).unwrap_or_else(|e| {
                    lookup_err = Some(e);
                    None
                })
            });
            if let Some(e) = lookup_err {
                return Err(e);
            }
            stamped.push(req);
        }
        self.write_requirement_files(&stamped)?;
        for req in &stamped {
            self.cache.upsert_requirement(req)?;
        }
        Ok(stamped)
    }

    // ── Migrate ────────────────────────────────────────────────────────────────

    /// Re-write all requirement files to the current schema format.
    ///
    /// If `dry_run` is true the files are parsed and validated but not written.
    /// Returns a [`MigrateResult`] describing what was (or would be) changed.
    // REQ: LLR-0016
    // REQ: LLR-0051
    pub fn migrate(&self, dry_run: bool) -> Result<MigrateResult> {
        let req_dir = self.config.requirements_path(&self.base);
        if !req_dir.exists() {
            return Err(Error::Config(format!(
                "No requirements directory found at {}. Is this a req project?",
                req_dir.display()
            )));
        }

        let adapter = self.markdown();
        let (requirements, unreadable) = self.read_local_requirements_checked();

        let mut migrated = Vec::new();
        // Files that cannot be parsed are reported, never rewritten.
        let mut errors: Vec<String> = unreadable
            .iter()
            .map(|(path, e)| format!("{}: {e}", path.display()))
            .collect();

        for req in &requirements {
            let path = req
                .source_file
                .clone()
                .unwrap_or_else(|| self.requirement_path(req));

            // Read the on-disk content and the re-serialised form.
            let original = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) => {
                    errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            // Lists and mappings in unknown fields would become text: such a
            // file is reported, not rewritten (follow-up review, finding 8).
            match adapter.nested_unknown_fields(&original) {
                Ok(nested) if nested.is_empty() => {}
                Ok(nested) => {
                    errors.push(format!(
                        "{}: not rewritten: field(s) {} hold a list or mapping",
                        path.display(),
                        nested.join(", ")
                    ));
                    continue;
                }
                Err(e) => {
                    errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            }
            let rewritten = match adapter.format_to_string(req) {
                Ok(s) => s,
                Err(e) => {
                    errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            // Keep the file's line endings (CRLF checkouts).
            let rewritten = if original.contains("\r\n") {
                rewritten.replace('\n', "\r\n")
            } else {
                rewritten
            };

            if original != rewritten {
                migrated.push(path.clone());
                if !dry_run && let Err(e) = std::fs::write(&path, &rewritten) {
                    errors.push(format!("{}: {e}", path.display()));
                }
            }
        }

        Ok(MigrateResult {
            total: requirements.len(),
            migrated,
            errors,
            dry_run,
        })
    }
}

/// Read source lines for a `CodeRef` into a `SourceSpan`.
fn read_span(cr: &CodeRef) -> SourceSpan {
    let end = cr.line_end.unwrap_or(cr.line);
    match std::fs::read_to_string(&cr.file) {
        Ok(content) => {
            let lines: Vec<&str> = content.lines().collect();
            let start_idx = cr.line.saturating_sub(1);
            let end_idx = end.min(lines.len());
            let source_text = lines
                .get(start_idx..end_idx)
                .map(|s| s.join("\n"))
                .unwrap_or_default();
            SourceSpan {
                req_id: cr.req_id.clone(),
                file: cr.file.clone(),
                line: cr.line,
                line_end: cr.line_end,
                source_text,
                read_warning: None,
            }
        }
        Err(e) => SourceSpan {
            req_id: cr.req_id.clone(),
            file: cr.file.clone(),
            line: cr.line,
            line_end: cr.line_end,
            source_text: String::new(),
            read_warning: Some(format!("could not read {}: {e}", cr.file.display())),
        },
    }
}

/// A change to an existing requirement (LLR-0052); fields left `None` stay
/// unchanged.
#[derive(Debug, Clone, Default)]
pub struct RequirementUpdate {
    pub title: Option<String>,
    /// Everything after the frontmatter.
    pub text: Option<String>,
    pub status: Option<RequirementStatus>,
    pub parents: Option<Vec<String>>,
}

/// Fulfilment state of a requirement (LLR-0058).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fulfilment {
    /// Everything its kind expects is there.
    Fulfilled,
    /// Something is there, something is missing or must be reviewed.
    Partial,
    /// Nothing of what its kind expects is there.
    Missing,
    /// `deprecated` or `rejected`: expects nothing.
    Retired,
}

/// A requirement's fulfilment state with the reasons that lead to it
/// (LLR-0058).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FulfilmentState {
    pub state: Fulfilment,
    pub reasons: Vec<String>,
}

/// A rule of `req check --fail-on` (LLR-0053): a condition that makes a
/// check fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailOnRule {
    /// Any parent link is suspect.
    Suspect,
    /// With a diff: requirements are approved while source files change.
    ApprovalWithCode,
    /// A collected downstream requirement refines an outdated local parent.
    Outdated,
    /// The committed bundle records a change without independent approval.
    Unapproved,
}

/// Result of a migrate operation
#[derive(Debug, serde::Serialize)]
pub struct MigrateResult {
    pub total: usize,
    pub migrated: Vec<PathBuf>,
    pub errors: Vec<String>,
    pub dry_run: bool,
}

/// Compute the SHA-256 hex digest of a file's contents.
// REQ: LLR-0037
fn sha256_file(path: &Path) -> Result<String> {
    CodeScanner::hash_file(path).map_err(|_| {
        Error::Io(std::io::Error::other(format!(
            "failed to hash {}",
            path.display()
        )))
    })
}

/// Return `path` as a forward-slash string relative to `base`.
///
/// Used when serialising file paths to JSON so that output is
/// platform-independent (no Windows backslashes, no absolute prefixes).
// REQ: LLR-0034
fn normalize_path(path: &Path, base: &Path) -> PathBuf {
    let rel = path.strip_prefix(base).unwrap_or(path);
    PathBuf::from(rel.to_string_lossy().replace('\\', "/"))
}

/// Coverage across levels of the top-level requirements (LLR-0046).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DeepSummary {
    /// Local requirements without a local parent.
    pub top_level: usize,
    /// Of those, covered across all levels.
    pub covered: usize,
    /// Collected downstream namespaces.
    pub downstream: Vec<String>,
}

/// `req coverage` output with collected downstreams: the local figures
/// followed by `across_levels` (LLR-0046).
#[derive(Debug, serde::Serialize)]
pub struct CoverageAcrossLevels<'a> {
    #[serde(flatten)]
    pub coverage: &'a Coverage,
    pub across_levels: &'a DeepSummary,
}

/// Result of a `remove_requirement` operation
#[derive(Debug, serde::Serialize)]
pub struct RemoveResult {
    /// The ID that was removed
    pub id: String,
    /// Whether the on-disk `.md` file was deleted
    pub file_deleted: bool,
    /// Dependents (child IDs or referencing files) that existed at removal time.
    /// Non-empty only when `force = false` and dependents were found — the
    /// caller should surface these as warnings.
    pub dependents_warned: Vec<String>,
}

/// Result of a scan operation
#[derive(Debug, Default, serde::Serialize)]
pub struct ScanResult {
    pub files_scanned: usize,
    pub refs_found: usize,
    pub undefined_refs: Vec<String>,
    pub missing_dirs: Vec<PathBuf>,
}

/// The graph's own requirements, without pulled upstream baselines (LLR-0044).
fn local_requirements(graph: &TraceGraph) -> Vec<Requirement> {
    graph
        .requirements
        .values()
        .filter(|r| req_lib::namespace::split_namespace(&r.id).0.is_none())
        .cloned()
        .collect()
}
