//! Traceability graph builder and analysis.
//!
//! Builds the traceability graph from requirements and code references,
//! providing gap detection, impact analysis, and validation.

use crate::Result;
use crate::cache::Cache;
use crate::suspect::{LinkState, link_state};
use req_lib::{CodeRef, Coverage, Link, LinkType, Requirement, RequirementStatus};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

/// Traceability graph representing all requirement relationships
pub struct TraceGraph {
    /// All requirements indexed by ID
    pub requirements: HashMap<String, Requirement>,
    /// Code references indexed by requirement ID
    pub code_refs: HashMap<String, Vec<CodeRef>>,
    /// Links between requirements / code
    pub links: Vec<Link>,
    /// Children index: parent ID → child IDs
    children: HashMap<String, Vec<String>>,
    /// Namespaces of pulled upstream baselines (LLR-0044)
    known_namespaces: std::collections::BTreeSet<String>,
}

impl TraceGraph {
    // REQ: LLR-0005
    /// Build a trace graph from the cache
    pub fn from_cache(cache: &Cache) -> Result<Self> {
        let requirements_vec = cache.get_all_requirements()?;
        let code_refs_vec = cache.get_all_code_refs()?;
        let links = cache.get_all_links()?;

        let requirements: HashMap<String, Requirement> = requirements_vec
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();

        let mut code_refs: HashMap<String, Vec<CodeRef>> = HashMap::new();
        for cr in code_refs_vec {
            code_refs.entry(cr.req_id.clone()).or_default().push(cr);
        }

        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        for (id, req) in &requirements {
            for parent in req.parents() {
                children
                    .entry(parent.to_string())
                    .or_default()
                    .push(id.clone());
            }
        }
        // `requirements` is a HashMap; sort so child order is deterministic.
        for ids in children.values_mut() {
            ids.sort();
        }

        Ok(Self {
            requirements,
            code_refs,
            links,
            children,
            known_namespaces: Default::default(),
        })
    }

    /// Add the requirements of pulled upstream baselines (`<NS>:<ID>`) and
    /// mark their namespaces as known (LLR-0044). External requirements are
    /// context only: they carry no coverage or gap expectations of their own.
    // REQ: LLR-0044
    // REQ: LLR-0049
    pub fn with_external(
        mut self,
        external: Vec<Requirement>,
        namespaces: std::collections::BTreeSet<String>,
    ) -> Self {
        for req in external {
            // Pulled or collected requirements never replace existing ones
            // (LLR-0049).
            if self.requirements.contains_key(&req.id) {
                continue;
            }
            for parent in req.parents() {
                self.children
                    .entry(parent.to_string())
                    .or_default()
                    .push(req.id.clone());
            }
            self.requirements.insert(req.id.clone(), req);
        }
        for ids in self.children.values_mut() {
            ids.sort();
            ids.dedup();
        }
        self.known_namespaces.extend(namespaces);
        self
    }

    /// A qualified ID whose namespace is neither local nor pulled.
    fn in_unknown_namespace(&self, id: &str) -> bool {
        req_lib::namespace::split_namespace(id)
            .0
            .is_some_and(|ns| !self.known_namespaces.contains(ns))
    }

    /// `true` if a collected downstream requirement refines `id`
    /// (LLR-0046); it is then implemented below, not in local code.
    // REQ: LLR-0046
    pub fn refined_downstream(&self, id: &str) -> bool {
        self.get_children(id)
            .iter()
            .any(|c| is_namespaced(&c.id) && c.req_type.role() != req_lib::KindRole::Verification)
    }

    /// Get a requirement by ID
    pub fn get_requirement(&self, id: &str) -> Option<&Requirement> {
        self.requirements.get(id)
    }

    /// Every path from a root requirement down to `id`, following all
    /// parents (cycles and missing parents end a path), sorted.
    // REQ: LLR-0044
    pub fn root_paths(&self, id: &str) -> Vec<Vec<String>> {
        fn walk(graph: &TraceGraph, id: &str, seen: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
            seen.push(id.to_string());
            let parents: Vec<&str> = graph
                .requirements
                .get(id)
                .map(|r| r.parents())
                .unwrap_or_default()
                .into_iter()
                .filter(|p| graph.requirements.contains_key(*p) && !seen.iter().any(|s| s == p))
                .collect();
            if parents.is_empty() {
                out.push(seen.iter().rev().cloned().collect());
            }
            for p in parents {
                walk(graph, p, seen, out);
            }
            seen.pop();
        }
        let mut out = Vec::new();
        if self.requirements.contains_key(id) {
            walk(self, id, &mut Vec::new(), &mut out);
        }
        out.sort();
        out
    }

    /// Get children of a requirement
    pub fn get_children(&self, id: &str) -> Vec<&Requirement> {
        self.children
            .get(id)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| self.requirements.get(id))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Get all existing parents of a requirement, in declaration order.
    // REQ: LLR-0040
    pub fn get_parents(&self, id: &str) -> Vec<&Requirement> {
        self.requirements
            .get(id)
            .map(|r| {
                r.parents()
                    .into_iter()
                    .filter_map(|pid| self.requirements.get(pid))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Requirements that lie on a cycle of parent links, sorted.
    // REQ: LLR-0040
    pub fn find_parent_cycles(&self) -> Vec<String> {
        let mut ids: Vec<&String> = self.requirements.keys().collect();
        ids.sort();
        ids.into_iter()
            .filter(|id| self.reaches_via_parents(id, id))
            .cloned()
            .collect()
    }

    /// Whether `target` is reachable from `start` by following parent links.
    fn reaches_via_parents(&self, start: &str, target: &str) -> bool {
        let mut stack: Vec<&str> = self
            .requirements
            .get(start)
            .map(|r| r.parents())
            .unwrap_or_default();
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        while let Some(id) = stack.pop() {
            if id == target {
                return true;
            }
            if seen.insert(id)
                && let Some(r) = self.requirements.get(id)
            {
                stack.extend(r.parents());
            }
        }
        false
    }

    /// Get the first parent of a requirement
    pub fn get_parent(&self, id: &str) -> Option<&Requirement> {
        self.requirements
            .get(id)
            .and_then(|r| r.parent.as_ref())
            .and_then(|pid| self.requirements.get(pid))
    }

    /// Get code references for a requirement
    pub fn get_code_refs(&self, id: &str) -> Vec<&CodeRef> {
        self.code_refs
            .get(id)
            .map(|refs| refs.iter().collect())
            .unwrap_or_default()
    }

    /// Check if a requirement has any code implementation
    pub fn is_implemented(&self, id: &str) -> bool {
        self.code_refs.contains_key(id)
    }

    /// Calculate coverage statistics from the graph
    ///
    /// The `hlr_*` figures cover every kind expected to be refined (top-level
    /// and intermediate), the `llr_*` figures every kind expected to be
    /// implemented in code.
    // REQ: LLR-0038
    // REQ: LLR-0039
    pub fn calculate_coverage(&self) -> Coverage {
        let mut coverage = Coverage::default();

        for (id, req) in &self.requirements {
            if is_namespaced(id) {
                continue; // external (LLR-0044)
            }
            let def = req.req_type.def();
            if def.expects_children() {
                coverage.hlr_total += 1;
                if self.children.contains_key(id) {
                    coverage.hlr_with_llr += 1;
                }
            }
            if def.expects_code() {
                coverage.llr_total += 1;
                if self.code_refs.contains_key(id) {
                    coverage.llr_implemented += 1;
                }
            }
        }

        // Count each verified requirement once, however many tests verify it
        // (same rule as the cache query).
        let tested: BTreeSet<&str> = self
            .links
            .iter()
            .filter(|link| {
                link.link_type == LinkType::Verifies
                    && !is_namespaced(&link.target)
                    && self
                        .requirements
                        .get(&link.target)
                        .is_some_and(|r| r.req_type.def().expects_code())
            })
            .map(|link| link.target.as_str())
            .collect();
        coverage.llr_tested = tested.len();

        coverage
    }

    /// Find all traceability gaps
    ///
    /// The `hlr_*` / `llr_*` field names are kept for JSON compatibility; they
    /// apply to every kind with the corresponding expectation.
    // REQ: LLR-0034
    // REQ: LLR-0038
    // REQ: LLR-0039
    // REQ: LLR-0040
    // REQ: LLR-0041
    pub fn find_gaps(&self) -> TraceGaps {
        let mut gaps = TraceGaps::default();

        for (id, req) in &self.requirements {
            if is_namespaced(id) {
                continue; // external: context only (LLR-0044)
            }
            let def = req.req_type.def();
            // Deprecated and rejected requirements need no refinement or code
            // (LLR-0050); their links are still checked.
            let active = !matches!(
                req.status,
                RequirementStatus::Deprecated | RequirementStatus::Rejected
            );
            if active && def.expects_children() && !self.children.contains_key(id) {
                gaps.hlr_without_llr.push(id.clone());
            }
            // Built-in kinds check parents only where they always did (LLR);
            // configured kinds always have their parents checked. Every
            // parent is checked (LLR-0040); each gap lists an ID once.
            if def.requires_parent() || def.enforce_parent_kind {
                let parents = req.parents();
                if parents.is_empty() && def.requires_parent() {
                    gaps.llr_without_parent.push(id.clone());
                }
                if parents
                    .iter()
                    .any(|p| !self.requirements.contains_key(*p) && !self.in_unknown_namespace(p))
                {
                    gaps.llr_missing_parent.push(id.clone());
                }
                // Kind rules apply within the project, not across namespaces.
                if def.enforce_parent_kind
                    && parents.iter().filter(|p| !is_namespaced(p)).any(|p| {
                        self.requirements
                            .get(*p)
                            .is_some_and(|p| !def.parents.contains(&p.req_type.id_prefix()))
                    })
                {
                    gaps.parent_kind_mismatch.push(id.clone());
                }
            }
            if active
                && def.expects_code()
                && !self.code_refs.contains_key(id)
                && !self.refined_downstream(id)
            {
                gaps.llr_without_code.push(id.clone());
            }
            // Suspect / unconfirmed parent links (LLR-0041); each ID once.
            let states: Vec<LinkState> = req
                .parents()
                .into_iter()
                .filter_map(|p| self.requirements.get(p))
                .map(|p| link_state(req, p))
                .collect();
            if states.contains(&LinkState::Suspect) {
                gaps.suspect.push(id.clone());
            } else if states.contains(&LinkState::Unconfirmed) {
                gaps.unconfirmed.push(id.clone());
            }
            // REQ: LLR-0044
            if req.parents().into_iter().any(|p| {
                is_namespaced(p)
                    && self
                        .requirements
                        .get(p)
                        .is_some_and(|r| r.status == RequirementStatus::Deprecated)
            }) {
                gaps.deprecated_parent.push(id.clone());
            }
        }

        // IDs still qualified after canonicalisation belong to a namespace
        // that is not the local one (LLR-0043); report them once, as such.
        let mut unknown_ns = std::collections::BTreeSet::new();
        for req in self.requirements.values().filter(|r| !is_namespaced(&r.id)) {
            unknown_ns.extend(
                req.parents()
                    .into_iter()
                    .filter(|p| self.in_unknown_namespace(p)),
            );
        }

        for link in &self.links {
            if link.link_type != LinkType::Verifies && !self.requirements.contains_key(&link.source)
            {
                gaps.undefined_ids.push(link.source.clone());
            }
            if self.in_unknown_namespace(&link.target) {
                unknown_ns.insert(&link.target);
            } else if !self.requirements.contains_key(&link.target) {
                gaps.undefined_ids.push(link.target.clone());
            }
        }

        for req_id in self.code_refs.keys() {
            if self.in_unknown_namespace(req_id) {
                unknown_ns.insert(req_id);
            } else if !self.requirements.contains_key(req_id) {
                gaps.code_refs_undefined.push(req_id.clone());
            }
        }
        gaps.unknown_namespace = unknown_ns.into_iter().map(str::to_string).collect();
        gaps.deprecated_parent.sort();

        gaps.hlr_without_llr.sort();
        gaps.llr_without_parent.sort();
        gaps.llr_missing_parent.sort();
        gaps.llr_without_code.sort();
        gaps.parent_kind_mismatch.sort();
        gaps.suspect.sort();
        gaps.unconfirmed.sort();
        gaps.parent_cycle = self.find_parent_cycles();
        gaps.undefined_ids.sort();
        gaps.code_refs_undefined.sort();

        gaps
    }

    // REQ: LLR-0020
    /// Impact analysis: find everything affected when a requirement changes
    // REQ: LLR-0034
    // REQ: LLR-0040
    pub fn impact_analysis(&self, req_id: &str) -> ImpactResult {
        // Ordered sets: the result lists are sorted and therefore deterministic.
        let mut affected_files: BTreeSet<PathBuf> = BTreeSet::new();
        let mut affected_requirements: BTreeSet<String> = BTreeSet::new();
        let mut affected_tests: BTreeSet<String> = BTreeSet::new();

        let mut queue: Vec<&str> = vec![req_id];
        while let Some(current_id) = queue.pop() {
            // Already visited: parent cycles must not loop forever.
            if !affected_requirements.insert(current_id.to_string()) {
                continue;
            }

            if let Some(children) = self.children.get(current_id) {
                for child_id in children {
                    queue.push(child_id);
                }
            }

            if let Some(refs) = self.code_refs.get(current_id) {
                for cr in refs {
                    affected_files.insert(cr.file.clone());
                }
            }

            for link in &self.links {
                if link.target == current_id && link.link_type == LinkType::Verifies {
                    affected_tests.insert(link.source.clone());
                }
            }
        }

        ImpactResult {
            requirement_id: req_id.to_string(),
            affected_requirements: affected_requirements.into_iter().collect(),
            affected_files: affected_files.into_iter().collect(),
            affected_tests: affected_tests.into_iter().collect(),
        }
    }

    /// Validate all traceability links and return issues.
    ///
    /// Calls `validate_with_gaps` using the graph's own structural gaps.
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let gaps = self.find_gaps();
        self.validate_with_gaps(gaps)
    }

    /// Validate using a pre-built `TraceGaps` (which may include import
    /// staleness flags populated from the database by the engine layer).
    // REQ: LLR-0034
    // REQ: LLR-0037
    // REQ: LLR-0039
    // REQ: LLR-0040
    // REQ: LLR-0041
    pub fn validate_with_gaps(&self, gaps: TraceGaps) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        // Kind prefix of a requirement for messages; IDs in the structural
        // gap lists always exist in the graph.
        let kind_of = |id: &str| self.requirements.get(id).map(|r| r.req_type.def());
        let prefix = |id: &str| kind_of(id).map(|d| d.prefix).unwrap_or("Requirement");

        for id in &gaps.hlr_without_llr {
            let children = kind_of(id)
                .map(|d| d.children.join("/"))
                .unwrap_or_default();
            let message = if children.is_empty() {
                format!("{} '{}' has no children", prefix(id), id)
            } else {
                format!("{} '{}' has no {} children", prefix(id), id, children)
            };
            issues.push(ValidationIssue {
                severity: Severity::Warning,
                message,
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.llr_without_parent {
            let parents = kind_of(id).map(|d| d.parents.join("/")).unwrap_or_default();
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!("{} '{}' has no parent {}", prefix(id), id, parents),
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.llr_missing_parent {
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!("{} '{}' references non-existent parent", prefix(id), id),
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.parent_kind_mismatch {
            let req = &self.requirements[id];
            let allowed = req.req_type.def().parents;
            // Report the first parent whose kind is not permitted.
            let (parent, parent_prefix) = req
                .parents()
                .into_iter()
                .filter(|p| !is_namespaced(p))
                .find_map(|p| {
                    let kind = self.requirements.get(p)?.req_type.id_prefix();
                    (!allowed.contains(&kind)).then_some((p, kind))
                })
                .unwrap_or(("?", "?"));
            let message = if allowed.is_empty() {
                format!(
                    "{} '{}' must not have a parent, but has {} '{}'",
                    prefix(id),
                    id,
                    parent_prefix,
                    parent
                )
            } else {
                format!(
                    "{} '{}' has parent {} '{}'; allowed parent kinds: {}",
                    prefix(id),
                    id,
                    parent_prefix,
                    parent,
                    allowed.join(", ")
                )
            };
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message,
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.parent_cycle {
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!("{} '{}' is part of a parent cycle", prefix(id), id),
                requirement_id: Some(id.clone()),
            });
        }

        // Unconfirmed links are listed by `gaps` only; they are not a defect.
        for id in &gaps.suspect {
            let req = &self.requirements[id];
            let changed: Vec<&str> = req
                .parents()
                .into_iter()
                .filter(|p| {
                    self.requirements
                        .get(*p)
                        .is_some_and(|parent| link_state(req, parent) == LinkState::Suspect)
                })
                .collect();
            issues.push(ValidationIssue {
                severity: Severity::Warning,
                message: format!(
                    "{} '{}' is suspect: parent {} changed since it was confirmed (review, then `req confirm {}`)",
                    prefix(id),
                    id,
                    changed.join(", "),
                    id
                ),
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.llr_without_code {
            issues.push(ValidationIssue {
                severity: Severity::Warning,
                message: format!("{} '{}' is not implemented in code", prefix(id), id),
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.undefined_ids {
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!("Requirement '{}' is referenced but not defined", id),
                requirement_id: Some(id.clone()),
            });
        }

        // REQ: LLR-0044
        for id in &gaps.deprecated_parent {
            let mut deprecated: Vec<&str> = self.requirements[id]
                .parents()
                .into_iter()
                .filter(|p| {
                    is_namespaced(p)
                        && self
                            .requirements
                            .get(*p)
                            .is_some_and(|r| r.status == RequirementStatus::Deprecated)
                })
                .collect();
            deprecated.sort();
            issues.push(ValidationIssue {
                severity: Severity::Warning,
                message: format!(
                    "{} '{}' traces to deprecated upstream requirement {}",
                    prefix(id),
                    id,
                    deprecated.join(", ")
                ),
                requirement_id: Some(id.clone()),
            });
        }

        // REQ: LLR-0043
        for id in &gaps.unknown_namespace {
            let ns = req_lib::namespace::split_namespace(id)
                .0
                .unwrap_or_default();
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!("'{id}' is in unknown namespace '{ns}'"),
                requirement_id: Some(id.clone()),
            });
        }

        for id in &gaps.code_refs_undefined {
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!("Code references undefined requirement '{}'", id),
                requirement_id: Some(id.clone()),
            });
        }

        // REQ: LLR-0037
        for id in &gaps.import_stale {
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!(
                    "'{}' was imported from a source that has since changed (import_stale)",
                    id
                ),
                requirement_id: Some(id.clone()),
            });
        }

        // REQ: LLR-0037
        for id in &gaps.import_orphaned {
            issues.push(ValidationIssue {
                severity: Severity::Error,
                message: format!(
                    "'{}' was imported from a source that no longer exists (import_orphaned)",
                    id
                ),
                requirement_id: Some(id.clone()),
            });
        }

        for link in &self.links {
            if link.link_type != LinkType::Verifies && !self.requirements.contains_key(&link.source)
            {
                issues.push(ValidationIssue {
                    severity: Severity::Error,
                    message: format!("Link source '{}' does not exist", link.source),
                    requirement_id: None,
                });
            }
            // Namespaced targets are reported as unknown namespace (LLR-0043).
            if !self.requirements.contains_key(&link.target)
                && !self.in_unknown_namespace(&link.target)
            {
                issues.push(ValidationIssue {
                    severity: Severity::Error,
                    message: format!("Link target '{}' does not exist", link.target),
                    requirement_id: None,
                });
            }
        }

        issues.sort_by(|a, b| {
            a.requirement_id
                .as_deref()
                .unwrap_or("")
                .cmp(b.requirement_id.as_deref().unwrap_or(""))
                .then(a.message.cmp(&b.message))
        });

        issues
    }

    // REQ: LLR-0019
    /// Generate a human-readable trace tree string for a requirement
    // REQ: LLR-0040
    pub fn trace_tree(&self, req_id: &str, depth: usize) -> Option<String> {
        let req = self.requirements.get(req_id)?;
        let indent = "  ".repeat(depth);

        let mut output = format!("{}{}: {}", indent, req.id, req.title);

        match req.parents().as_slice() {
            [] => {}
            [one] => output.push_str(&format!("\n{}  parent: {}", indent, one)),
            many => output.push_str(&format!("\n{}  parents: {}", indent, many.join(", "))),
        }

        if let Some(refs) = self.code_refs.get(req_id) {
            output.push_str(&format!("\n{}  implemented in:", indent));
            let mut seen = std::collections::HashSet::new();
            for cr in refs {
                let key = (cr.file.to_string_lossy().into_owned(), cr.line, cr.line_end);
                if !seen.insert(key) {
                    continue;
                }
                output.push_str(&format!(
                    "\n{}    - {}:{}{}",
                    indent,
                    cr.file.display(),
                    cr.line,
                    cr.line_end.map(|e| format!("-{}", e)).unwrap_or_default()
                ));
            }
        }

        // Up to the root across repositories (HLR-0017): shown only when a
        // path leaves the local namespace, so single-repository output is
        // unchanged.
        let paths = self.root_paths(req_id);
        if paths.iter().flatten().any(|id| is_namespaced(id)) {
            for path in &paths {
                output.push_str(&format!("\n{}  root path: {}", indent, path.join(" → ")));
            }
        }

        let children = self.get_children(req_id);
        if !children.is_empty() {
            output.push_str(&format!("\n{}  children:", indent));
            for child in children {
                output.push_str(&format!("\n{}    - {}", indent, child.id));
            }
        }

        Some(output)
    }
}

/// Gaps found in the traceability graph
#[derive(Debug, Default, serde::Serialize)]
pub struct TraceGaps {
    pub hlr_without_llr: Vec<String>,
    pub llr_without_parent: Vec<String>,
    pub llr_missing_parent: Vec<String>,
    pub llr_without_code: Vec<String>,
    /// Requirements whose parent has a kind not permitted by the kind's
    /// configured `parents` (only for project-defined kinds, LLR-0039).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_kind_mismatch: Vec<String>,
    /// Requirements on a cycle of parent links (LLR-0040).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parent_cycle: Vec<String>,
    /// Requirements with a parent that changed since the link was confirmed
    /// (LLR-0041).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suspect: Vec<String>,
    /// Requirements with a parent link that was never confirmed (no stored
    /// hash, e.g. created before LLR-0041). Informational.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unconfirmed: Vec<String>,
    pub undefined_ids: Vec<String>,
    pub code_refs_undefined: Vec<String>,
    /// Requirements whose import source file has changed since import
    // REQ: LLR-0037
    pub import_stale: Vec<String>,
    /// Requirements whose import source file no longer exists
    // REQ: LLR-0037
    pub import_orphaned: Vec<String>,
    /// Referenced IDs in a namespace other than the local `project_id`
    /// (LLR-0043), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_namespace: Vec<String>,
    /// Requirements with a parent that is deprecated upstream (LLR-0044).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deprecated_parent: Vec<String>,
    /// Refinement paths of top-level requirements that are not covered
    /// across levels (LLR-0046); only with collected downstreams.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_covered: Vec<req_lib::MissingPath>,
    /// Downstream requirements refining an outdated version of a local
    /// parent (LLR-0046), sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outdated_link: Vec<OutdatedLink>,
}

/// A downstream requirement whose recorded parent hash is not current.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub struct OutdatedLink {
    /// Qualified downstream requirement.
    pub child: String,
    /// Local parent.
    pub parent: String,
}

impl TraceGaps {
    /// True if no gaps were found
    pub fn is_empty(&self) -> bool {
        self.hlr_without_llr.is_empty()
            && self.llr_without_parent.is_empty()
            && self.llr_missing_parent.is_empty()
            && self.llr_without_code.is_empty()
            && self.parent_kind_mismatch.is_empty()
            && self.parent_cycle.is_empty()
            && self.suspect.is_empty()
            && self.undefined_ids.is_empty()
            && self.code_refs_undefined.is_empty()
            && self.import_stale.is_empty()
            && self.import_orphaned.is_empty()
            && self.unknown_namespace.is_empty()
            && self.not_covered.is_empty()
            && self.outdated_link.is_empty()
    }
}

/// Result of an impact analysis
#[derive(Debug, serde::Serialize)]
pub struct ImpactResult {
    pub requirement_id: String,
    pub affected_requirements: Vec<String>,
    pub affected_files: Vec<PathBuf>,
    pub affected_tests: Vec<String>,
}

/// A validation issue found during traceability check
#[derive(Debug, serde::Serialize)]
pub struct ValidationIssue {
    pub severity: Severity,
    pub message: String,
    pub requirement_id: Option<String>,
}

/// Severity level for validation issues
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Severity {
    /// Traceability broken — must be fixed
    Error,
    /// Traceability incomplete — should be addressed
    Warning,
    /// Informational
    Info,
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Severity::Error => write!(f, "ERROR"),
            Severity::Warning => write!(f, "WARNING"),
            Severity::Info => write!(f, "INFO"),
        }
    }
}

/// `true` for an ID qualified with a namespace (`NS:ID`).
fn is_namespaced(id: &str) -> bool {
    req_lib::namespace::split_namespace(id).0.is_some()
}
