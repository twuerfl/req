//! The worker thread that owns the engine (LLR-0054).
//!
//! The SQLite connection of the engine must stay on one thread, and a scan
//! must never block the window: the UI sends [`Command`]s and receives
//! [`Event`]s. A file watcher requests a refresh when requirement or source
//! files change.

use req_engine::trace::{TraceGaps, ValidationIssue};
use req_engine::{Coverage, FulfilmentState, ReqEngine, Requirement};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// What the UI asks the worker to do.
#[derive(Debug)]
pub enum Command {
    /// Rescan the project and send a new [`Snapshot`].
    Refresh,
    /// Send the trace of one requirement.
    Trace(String),
    /// Re-confirm the parent links of a requirement (a decision, LLR-0055).
    Confirm(String),
    /// Accept a proposal; `true`: also if stale (LLR-0055, LLR-0060).
    Accept(String, bool),
    /// Reject a proposal.
    Reject(String),
    /// Compare with a Git reference: decisions and rule violations.
    Decisions(String),
    /// Save an edit of `opened` (the requirement as it was when the form
    /// opened); refused if it changed on disk since (LLR-0056).
    Save {
        opened: Box<Requirement>,
        update: req_engine::RequirementUpdate,
    },
    /// Pull one upstream or all (a decision, LLR-0057).
    Pull(Option<String>),
    /// Collect one downstream bundle or all (a decision, LLR-0057).
    Collect(Option<String>),
    /// Write the trace bundle for the level above (LLR-0057).
    Publish,
    /// Preview importing a ReqIF file (LLR-0063).
    #[cfg(feature = "reqif")]
    ReqifPreview {
        file: PathBuf,
        mapping: Option<PathBuf>,
    },
    /// Import a ReqIF file (a decision, after the preview's dialog).
    #[cfg(feature = "reqif")]
    ReqifImport {
        file: PathBuf,
        mapping: Option<PathBuf>,
    },
    /// Export every local requirement to a ReqIF file.
    #[cfg(feature = "reqif")]
    ReqifExport {
        file: PathBuf,
        mapping: Option<PathBuf>,
    },
    /// The impact analysis of a requirement (LLR-0065).
    Impact(String),
    /// The Git history of a requirement (LLR-0068).
    History(String),
    /// Preview importing a JSON or Markdown file (LLR-0066).
    ImportPreview { file: PathBuf, format: String },
    /// Import a JSON or Markdown file (a decision).
    Import { file: PathBuf, format: String },
    /// Read the AI suggestions of a file (LLR-0066).
    LoadSuggestions(PathBuf),
    /// Import the selected AI suggestions as drafts.
    ImportAi { file: PathBuf, selected: Vec<usize> },
    /// Export the requirements (`json`, `markdown`, `ai-context`).
    Export { format: String, file: PathBuf },
    /// List the files `req migrate` would rewrite.
    MigratePreview,
    /// Rewrite them (after a dialog).
    Migrate,
    /// The provenance check.
    Provenance,
    /// Run an audit of AI output (LLR-0067).
    Audit(AuditRequest),
    /// Re-confirm every link, like `req confirm --all` (a decision,
    /// LLR-0065).
    ConfirmAll,
    /// Write the project settings and reload the project (a decision,
    /// LLR-0064).
    SaveSettings(Box<Settings>),
    /// Remove a local requirement (LLR-0064).
    Remove(String),
    /// Create a draft requirement of a kind (prefix) below an optional
    /// parent (LLR-0056).
    Create {
        kind: String,
        title: String,
        parent: Option<String>,
    },
}

/// What the worker sends back.
#[derive(Debug)]
pub enum Event {
    Snapshot(std::sync::Arc<Snapshot>),
    /// Requirement ID and the engine's trace text (as `req trace` prints it).
    Trace(String, String),
    /// A confirmation, acceptance, rejection, save or creation was done.
    Done(String),
    /// A requirement was created; its ID.
    Created(String),
    /// The requirement changed on disk since the form opened: nothing was
    /// written (LLR-0056).
    Conflict(String),
    /// Decisions and rule violations against a Git reference.
    Decisions(Box<DecisionReport>),
    /// What importing a file would do (LLR-0066).
    ImportPreview {
        file: PathBuf,
        format: String,
        preview: req_view::ImportPreview,
    },
    /// The AI suggestions of a file, one line each (LLR-0066).
    Suggestions {
        file: PathBuf,
        items: Vec<String>,
    },
    /// The files `req migrate` would rewrite (LLR-0066).
    MigratePreview(Vec<PathBuf>),
    /// The provenance violations, one line each (LLR-0066).
    Provenance(Vec<String>),
    /// An audit result as JSON, like `req -f json audit …` (LLR-0067).
    Audit {
        title: String,
        json: String,
    },
    /// The engine's impact analysis of a requirement (LLR-0065).
    Impact(Box<req_engine::trace::ImpactResult>),
    /// The Git history of a requirement; `None` without Git (LLR-0068).
    History {
        id: String,
        entries: Option<Vec<req_view::history::HistoryEntry>>,
    },
    /// What importing a ReqIF file would do (LLR-0063).
    #[cfg(feature = "reqif")]
    ReqifPreview {
        file: PathBuf,
        mapping: Option<PathBuf>,
        preview: req_reqif::ImportPreview,
    },
    Error(String),
}

/// Which audit to run (LLR-0067).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditRequest {
    Triviality,
    Criteria(String),
    Coverage(PathBuf),
    Mutation(PathBuf),
    Independence,
    /// Write the audit context of a requirement to a file.
    ExportContext {
        id: String,
        file: PathBuf,
    },
}

/// The editable part of `.req/config.toml` (LLR-0064); requirement kinds
/// stay in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub project_id: String,
    pub source_dirs: Vec<String>,
    /// (ID, source path)
    pub upstreams: Vec<(String, String)>,
    /// (ID, bundle path)
    pub downstreams: Vec<(String, String)>,
}

impl Settings {
    /// The settings of `config`.
    pub fn of(config: &req_engine::config::Config) -> Self {
        Self {
            project_id: config.project_id.clone().unwrap_or_default(),
            source_dirs: config.source_dirs.clone(),
            upstreams: config
                .upstream
                .iter()
                .map(|u| (u.id.clone(), u.source.clone()))
                .collect(),
            downstreams: config
                .downstream
                .iter()
                .map(|d| (d.id.clone(), d.bundle.clone()))
                .collect(),
        }
    }

    /// `config` with these settings, checked the way the engine loads a
    /// configuration (LLR-0064).
    // REQ: LLR-0064
    pub fn apply(
        &self,
        mut config: req_engine::config::Config,
    ) -> req_engine::Result<req_engine::config::Config> {
        use req_engine::config::{DownstreamSpec, UpstreamSpec};
        let id = self.project_id.trim();
        config.project_id = (!id.is_empty()).then(|| id.to_string());
        config.source_dirs = self
            .source_dirs
            .iter()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .collect();
        config.upstream = self
            .upstreams
            .iter()
            .map(|(id, source)| UpstreamSpec {
                id: id.trim().to_string(),
                source: source.trim().to_string(),
            })
            .collect();
        config.downstream = self
            .downstreams
            .iter()
            .map(|(id, bundle)| DownstreamSpec {
                id: id.trim().to_string(),
                bundle: bundle.trim().to_string(),
            })
            .collect();
        config.kind_set()?;
        config.namespace()?;
        config.upstreams()?;
        config.downstreams()?;
        Ok(config)
    }

    /// What changes from `self` to `new`, one line each.
    pub fn changes(&self, new: &Settings) -> Vec<String> {
        let mut out = Vec::new();
        if self.project_id != new.project_id.trim() {
            out.push(format!(
                "project ID: {} → {}",
                or_none(&self.project_id),
                or_none(new.project_id.trim())
            ));
        }
        for d in new
            .source_dirs
            .iter()
            .filter(|d| !self.source_dirs.contains(d))
        {
            out.push(format!("source directory + {d}"));
        }
        for d in self
            .source_dirs
            .iter()
            .filter(|d| !new.source_dirs.contains(d))
        {
            out.push(format!("source directory - {d}"));
        }
        for (kind, old, new) in [
            ("upstream", &self.upstreams, &new.upstreams),
            ("downstream", &self.downstreams, &new.downstreams),
        ] {
            for (id, path) in new.iter().filter(|e| !old.contains(e)) {
                out.push(format!("{kind} + {id} ({path})"));
            }
            for (id, path) in old.iter().filter(|e| !new.contains(e)) {
                out.push(format!("{kind} - {id} ({path})"));
            }
        }
        out
    }
}

fn or_none(s: &str) -> &str {
    if s.is_empty() { "(none)" } else { s }
}

/// What `req check --diff <ref>` reports (LLR-0055).
#[derive(Debug)]
pub struct DecisionReport {
    pub reference: String,
    pub decisions: Vec<req_engine::diff::Decision>,
    pub violations: Vec<String>,
    pub errors: usize,
}

/// A suspect link with the parent as confirmed (if found in Git) and now.
#[derive(Debug)]
pub struct SuspectLink {
    pub child: String,
    pub parent: String,
    pub confirmed: Option<Requirement>,
    pub now: Requirement,
}

/// An open proposal with its preview (before, after) or why there is none.
#[derive(Debug)]
pub struct ProposalItem {
    pub proposal: req_engine::proposals::Proposal,
    pub preview: Result<(Requirement, Requirement), String>,
}

/// The state of the project as the engine reports it after a scan.
#[derive(Debug)]
pub struct Snapshot {
    pub requirements: Vec<Requirement>,
    pub coverage: Coverage,
    pub gaps: TraceGaps,
    pub without_tests: Vec<String>,
    pub issues: Vec<ValidationIssue>,
    /// Fulfilment state per requirement (LLR-0058).
    pub fulfilment: BTreeMap<String, FulfilmentState>,
    /// Suspect links with the parent's confirmed version (LLR-0055).
    pub suspect_links: Vec<SuspectLink>,
    /// Open proposals with their previews (LLR-0055).
    pub proposals: Vec<ProposalItem>,
    /// Configured upstream IDs and the pulled baselines (LLR-0057).
    pub upstream_ids: Vec<String>,
    pub upstreams: Vec<req_engine::upstream::LockedUpstream>,
    /// Configured downstream IDs and the collected bundles (LLR-0057).
    pub downstream_ids: Vec<String>,
    pub downstreams: Vec<req_engine::downstream::LockedDownstream>,
    /// Coverage across levels; `None` without collected bundles.
    pub deep: Option<req_engine::DeepSummary>,
    /// Approval findings of the committed bundle (LLR-0047).
    pub approval_findings: Vec<String>,
    /// Code references per requirement: (file, line) (LLR-0065).
    pub code_refs: BTreeMap<String, Vec<(PathBuf, usize)>>,
    /// Files with a `VERIFIES` tag per requirement (LLR-0065).
    pub verified_in: BTreeMap<String, Vec<PathBuf>>,
    /// The editable project settings (LLR-0064).
    pub settings: Settings,
    /// Kind prefixes in the project's order (e.g. HLR, LLR, TST).
    pub kinds: Vec<String>,
}

/// Handle to the worker thread and its file watcher.
pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl Worker {
    /// Start the worker for the project at `base`; `wake` is called after
    /// each event so the window repaints. A first refresh is queued.
    // REQ: LLR-0054
    pub fn spawn(base: &Path, wake: impl Fn() + Send + 'static) -> Worker {
        let (commands, inbox) = channel::<Command>();
        let (outbox, events) = channel::<Event>();
        let thread_base = base.to_path_buf();
        std::thread::spawn(move || run(&thread_base, &inbox, &outbox, &wake));
        let _watcher = watch(base, commands.clone());
        commands.send(Command::Refresh).ok();
        Worker {
            commands,
            events,
            _watcher,
        }
    }

    /// Queue a command; ignored if the worker has stopped.
    pub fn send(&self, command: Command) {
        self.commands.send(command).ok();
    }

    /// Events received since the last call.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// The worker loop: one engine, commands in order, repeated refreshes
/// coalesced.
// REQ: LLR-0054
fn run(base: &Path, inbox: &Receiver<Command>, outbox: &Sender<Event>, wake: &dyn Fn()) {
    let send = |event: Event| {
        let ok = outbox.send(event).is_ok();
        wake();
        ok
    };
    let mut engine = match ReqEngine::open_with_wait(base, 30) {
        Ok(engine) => engine,
        Err(e) => {
            send(Event::Error(format!("cannot open the project: {e}")));
            return;
        }
    };
    // Commands taken from the inbox while coalescing refreshes; they run
    // next, in order — none is dropped.
    let mut queue: std::collections::VecDeque<Command> = Default::default();
    loop {
        let command = match queue.pop_front() {
            Some(c) => c,
            None => match inbox.recv() {
                Ok(c) => c,
                Err(_) => return,
            },
        };
        let reply = match command {
            Command::Refresh => {
                // Let a burst of file events settle, then refresh once: only
                // further refreshes are merged into this one.
                std::thread::sleep(Duration::from_millis(200));
                queue.extend(inbox.try_iter().filter(|c| !matches!(c, Command::Refresh)));
                vec![match snapshot(&engine) {
                    Ok(s) => Event::Snapshot(std::sync::Arc::new(s)),
                    Err(e) => Event::Error(e.to_string()),
                }]
            }
            Command::Trace(id) => vec![trace(&engine, id)],
            Command::ImportPreview { file, format } => {
                vec![match req_view::import_preview(&engine, &file, &format) {
                    Ok(preview) => Event::ImportPreview {
                        file,
                        format,
                        preview,
                    },
                    Err(e) => Event::Error(e.to_string()),
                }]
            }
            Command::LoadSuggestions(file) => {
                vec![match req_engine::ai_import::load_suggestions(&file) {
                    Ok(sg) => Event::Suggestions {
                        items: sg
                            .suggestions
                            .iter()
                            .map(|s| {
                                let parent = s
                                    .parent
                                    .as_deref()
                                    .map_or(String::new(), |p| format!(" below {p}"));
                                format!("{} \"{}\"{parent}", s.req_type.to_uppercase(), s.title)
                            })
                            .collect(),
                        file,
                    },
                    Err(e) => Event::Error(e.to_string()),
                }]
            }
            Command::Audit(request) => vec![audit(&engine, request)],
            Command::MigratePreview => vec![match engine.migrate(true) {
                Ok(r) => Event::MigratePreview(r.migrated),
                Err(e) => Event::Error(e.to_string()),
            }],
            Command::Provenance => vec![match engine.check_provenance() {
                Ok(v) => Event::Provenance(
                    v.iter()
                        .map(|p| {
                            let id = if p.req_id.is_empty() {
                                "?"
                            } else {
                                p.req_id.as_str()
                            };
                            format!("{id}: {} ({})", p.reason, p.file)
                        })
                        .collect(),
                ),
                Err(e) => Event::Error(e.to_string()),
            }],
            Command::History(id) => vec![match engine.cache().get_requirement(&id) {
                Ok(Some(req)) => {
                    let file = req
                        .source_file
                        .clone()
                        .unwrap_or_else(|| engine.requirement_path(&req));
                    Event::History {
                        entries: req_view::history::history(&engine, &file),
                        id,
                    }
                }
                Ok(None) => Event::History { id, entries: None },
                Err(e) => Event::Error(e.to_string()),
            }],
            Command::Impact(id) => vec![match engine.impact(&id) {
                Ok(r) => Event::Impact(Box::new(r)),
                Err(e) => Event::Error(e.to_string()),
            }],
            Command::Decisions(reference) => vec![decisions(&engine, reference)],
            #[cfg(feature = "reqif")]
            Command::ReqifPreview { file, mapping } => {
                vec![
                    match req_reqif::preview(&engine, &file, mapping.as_deref()) {
                        Ok(preview) => Event::ReqifPreview {
                            file,
                            mapping,
                            preview,
                        },
                        Err(e) => Event::Error(e.to_string()),
                    },
                ]
            }
            Command::SaveSettings(settings) => {
                let path = req_engine::config::Config::config_path(base);
                let written = req_engine::config::Config::load(&path)
                    .and_then(|c| settings.apply(c))
                    .and_then(|c| c.save(&path))
                    .and_then(|_| ReqEngine::open_with_wait(base, 30));
                let mut out = vec![match written {
                    Ok(reopened) => {
                        engine = reopened;
                        Event::Done("settings saved".to_string())
                    }
                    Err(e) => Event::Error(e.to_string()),
                }];
                out.push(match snapshot(&engine) {
                    Ok(s) => Event::Snapshot(std::sync::Arc::new(s)),
                    Err(e) => Event::Error(e.to_string()),
                });
                out
            }
            Command::Save { opened, update } => {
                let mut out = vec![save(&engine, &opened, &update)];
                out.push(match snapshot(&engine) {
                    Ok(s) => Event::Snapshot(std::sync::Arc::new(s)),
                    Err(e) => Event::Error(e.to_string()),
                });
                out
            }
            Command::Create {
                kind,
                title,
                parent,
            } => {
                let created = engine
                    .kinds()
                    .parse(&kind)
                    .ok_or_else(|| format!("unknown kind {kind}"))
                    .and_then(|k| {
                        engine
                            .create_requirement(
                                k,
                                &title,
                                parent.as_deref(),
                                req_engine::RequirementStatus::Draft,
                            )
                            .map_err(|e| e.to_string())
                    });
                let mut out = vec![match created {
                    Ok(r) => Event::Created(r.id),
                    Err(e) => Event::Error(e),
                }];
                out.push(match snapshot(&engine) {
                    Ok(s) => Event::Snapshot(std::sync::Arc::new(s)),
                    Err(e) => Event::Error(e.to_string()),
                });
                out
            }
            action => {
                let done = match action {
                    Command::Confirm(id) => engine.confirm(&id).map(|_| format!("{id} confirmed")),
                    Command::Accept(name, force) => engine
                        .accept_proposal(&name, force)
                        .map(|r| format!("{name} accepted: {} updated", r.id)),
                    Command::Reject(name) => engine
                        .reject_proposal(&name)
                        .map(|p| format!("{name} rejected: {} unchanged", p.target)),
                    #[cfg(feature = "reqif")]
                    Command::ReqifImport { file, mapping } => {
                        req_reqif::import(&engine, &file, mapping.as_deref(), None).map(|r| {
                            format!("imported {} requirements from {}", r.len(), file.display())
                        })
                    }
                    #[cfg(feature = "reqif")]
                    Command::ReqifExport { file, mapping } => {
                        req_reqif::export(&engine, &file, mapping.as_deref())
                            .map(|n| format!("exported {n} requirements to {}", file.display()))
                    }
                    Command::Import { file, format } => {
                        engine.import(&file, &format, None).map(|r| {
                            format!("imported {} requirements from {}", r.len(), file.display())
                        })
                    }
                    Command::ImportAi { file, selected } => {
                        req_engine::ai_import::load_suggestions(&file)
                            .and_then(|mut sg| {
                                let all = std::mem::take(&mut sg.suggestions);
                                sg.suggestions = all
                                    .into_iter()
                                    .enumerate()
                                    .filter(|(i, _)| selected.contains(i))
                                    .map(|(_, s)| s)
                                    .collect();
                                engine.import_ai(
                                    sg,
                                    req_engine::ai_import::ImportOptions {
                                        source_path: Some(file.clone()),
                                        ..Default::default()
                                    },
                                )
                            })
                            .map(|r| {
                                let mut m =
                                    format!("imported {} suggestion(s) as draft", r.imported.len());
                                if !r.skipped.is_empty() || !r.errors.is_empty() {
                                    m.push_str(&format!(
                                        "; {} skipped, {} error(s)",
                                        r.skipped.len(),
                                        r.errors.len()
                                    ));
                                }
                                m
                            })
                    }
                    Command::Export { format, file } => engine
                        .export(&format, None)
                        .and_then(|text| std::fs::write(&file, text).map_err(Into::into))
                        .map(|_| format!("exported {format} to {}", file.display())),
                    Command::Migrate => engine
                        .migrate(false)
                        .map(|r| format!("migrated {} file(s)", r.migrated.len())),
                    Command::ConfirmAll => engine
                        .confirm_all()
                        .map(|ids| format!("confirmed {} requirement(s)", ids.len())),
                    Command::Remove(id) => engine.remove_requirement(&id, false, false).map(|r| {
                        if r.dependents_warned.is_empty() {
                            format!("{} removed", r.id)
                        } else {
                            format!(
                                "{} removed; still referenced by {}",
                                r.id,
                                r.dependents_warned.join(", ")
                            )
                        }
                    }),
                    Command::Pull(id) => engine.pull(id.as_deref(), false).map(|r| {
                        let ids: Vec<String> = r.iter().map(|p| p.id.clone()).collect();
                        format!("pulled {}", ids.join(", "))
                    }),
                    Command::Collect(id) => engine.collect(id.as_deref()).map(|r| {
                        let ids: Vec<String> = r.iter().map(|c| c.id.clone()).collect();
                        format!("collected {}", ids.join(", "))
                    }),
                    Command::Publish => engine
                        .publish(&req_engine::bundle::PublishOptions::default())
                        .map(|r| {
                            let path = r.path.strip_prefix(&engine.base).unwrap_or(&r.path);
                            if r.unchanged {
                                format!("bundle {} unchanged", path.display())
                            } else {
                                format!(
                                    "bundle {} written: ready to commit (the GUI does not commit)",
                                    path.display()
                                )
                            }
                        }),
                    _ => unreachable!("handled above"),
                };
                let mut out = vec![match done {
                    Ok(message) => Event::Done(message),
                    Err(e) => Event::Error(e.to_string()),
                }];
                out.push(match snapshot(&engine) {
                    Ok(s) => Event::Snapshot(std::sync::Arc::new(s)),
                    Err(e) => Event::Error(e.to_string()),
                });
                out
            }
        };
        for event in reply {
            if !send(event) {
                return;
            }
        }
    }
}

/// Save an edit through `update_requirement`, unless the requirement
/// changed on disk since the form opened (LLR-0056).
// REQ: LLR-0056
fn save(engine: &ReqEngine, opened: &Requirement, update: &req_engine::RequirementUpdate) -> Event {
    let current = engine
        .scan(None, false)
        .and_then(|_| engine.cache().get_requirement(&opened.id));
    match current {
        Ok(Some(now))
            if now.title == opened.title
                && now.text == opened.text
                && now.status == opened.status
                && now.parents() == opened.parents() =>
        {
            match engine.update_requirement(&opened.id, update) {
                Ok(r) => Event::Done(format!("{} saved", r.id)),
                Err(e) => Event::Error(e.to_string()),
            }
        }
        Ok(_) => Event::Conflict(format!(
            "{} changed on disk since it was opened: nothing saved, the form is reloaded",
            opened.id
        )),
        Err(e) => Event::Error(e.to_string()),
    }
}

/// Run one audit; results as pretty JSON, like `req -f json audit`
/// (LLR-0067).
// REQ: LLR-0067
fn audit(engine: &ReqEngine, request: AuditRequest) -> Event {
    fn json<T: serde::Serialize>(title: String, r: req_engine::Result<T>) -> Event {
        match r.and_then(|v| serde_json::to_string_pretty(&v).map_err(Into::into)) {
            Ok(json) => Event::Audit { title, json },
            Err(e) => Event::Error(e.to_string()),
        }
    }
    match request {
        AuditRequest::Triviality => json("Triviality".into(), engine.audit_triviality(None)),
        AuditRequest::Criteria(id) => json(format!("Criteria of {id}"), engine.audit_criteria(&id)),
        AuditRequest::Coverage(f) => json(
            format!("Coverage from {}", f.display()),
            engine.audit_coverage(&f),
        ),
        AuditRequest::Mutation(f) => json(
            format!("Mutation from {}", f.display()),
            engine.audit_mutation(&f),
        ),
        AuditRequest::Independence => json("Independence".into(), engine.audit_independence(None)),
        AuditRequest::ExportContext { id, file } => {
            match engine
                .audit_export(&id, None, None)
                .and_then(|b| serde_json::to_string_pretty(&b).map_err(Into::into))
                .and_then(|j| std::fs::write(&file, j).map_err(Into::into))
            {
                Ok(()) => Event::Done(format!(
                    "audit context of {id} written to {}",
                    file.display()
                )),
                Err(e) => Event::Error(e.to_string()),
            }
        }
    }
}

/// The decision report and rule violations against `reference` (LLR-0055).
// REQ: LLR-0055
fn decisions(engine: &ReqEngine, reference: String) -> Event {
    use req_engine::engine::FailOnRule;
    let report = (|| {
        engine.scan(None, false)?;
        let diff = engine.diff_against(&reference)?;
        let rules = [
            FailOnRule::Suspect,
            FailOnRule::Outdated,
            FailOnRule::ApprovalWithCode,
        ];
        let violations = engine.rule_violations(&rules, Some(&diff))?;
        let errors = engine
            .validate()?
            .iter()
            .filter(|i| i.severity == req_engine::trace::Severity::Error)
            .count();
        Ok::<_, req_engine::Error>(DecisionReport {
            reference: reference.clone(),
            decisions: diff.decisions,
            violations,
            errors,
        })
    })();
    match report {
        Ok(r) => Event::Decisions(Box::new(r)),
        Err(e) => Event::Error(e.to_string()),
    }
}

fn trace(engine: &ReqEngine, id: String) -> Event {
    match engine.trace_tree(&id) {
        Ok(text) => Event::Trace(id, text),
        Err(e) => Event::Error(e.to_string()),
    }
}

/// Scan, then collect what the views show — all from the engine.
// REQ: LLR-0054
fn snapshot(engine: &ReqEngine) -> req_engine::Result<Snapshot> {
    engine.scan(None, false)?;
    Ok(Snapshot {
        requirements: engine.list_requirements(None)?,
        coverage: engine.coverage()?,
        gaps: engine.gaps_full()?,
        without_tests: engine.requirements_without_tests()?,
        issues: engine.validate()?,
        fulfilment: engine.fulfilment()?,
        suspect_links: suspect_links(engine)?,
        upstream_ids: engine
            .config
            .upstreams()?
            .iter()
            .map(|u| u.id.clone())
            .collect(),
        upstreams: req_engine::upstream::read_lock(&engine.base)?.upstream,
        downstream_ids: engine
            .config
            .downstreams()?
            .iter()
            .map(|d| d.id.clone())
            .collect(),
        downstreams: req_engine::downstream::read_lock(&engine.base)?.downstream,
        deep: engine.deep_summary()?,
        approval_findings: engine.approval_findings()?,
        settings: Settings::of(&engine.config),
        code_refs: {
            let mut m: BTreeMap<String, Vec<(PathBuf, usize)>> = BTreeMap::new();
            for r in engine.cache().get_all_code_refs()? {
                m.entry(r.req_id).or_default().push((r.file, r.line));
            }
            m.values_mut().for_each(|v| v.sort());
            m
        },
        verified_in: {
            let mut m: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
            for l in engine.cache().get_all_links()? {
                if l.link_type == req_engine::LinkType::Verifies {
                    m.entry(l.target).or_default().push(PathBuf::from(l.source));
                }
            }
            m.values_mut().for_each(|v| {
                v.sort();
                v.dedup();
            });
            m
        },
        proposals: engine
            .proposals()?
            .into_iter()
            .map(|p| ProposalItem {
                preview: engine.proposal_preview(&p.name).map_err(|e| e.to_string()),
                proposal: p,
            })
            .collect(),
        kinds: engine
            .kinds()
            .kinds()
            .iter()
            .map(|k| k.id_prefix().to_string())
            .collect(),
    })
}

/// Every suspect link with the parent as confirmed and now (LLR-0055).
// REQ: LLR-0055
fn suspect_links(engine: &ReqEngine) -> req_engine::Result<Vec<SuspectLink>> {
    use req_engine::suspect::{LinkState, link_state};
    let graph = engine.graph()?;
    let mut links = Vec::new();
    for child in engine.gaps()?.suspect {
        let Some(c) = graph.get_requirement(&child) else {
            continue;
        };
        for parent in c.parents() {
            let Some(p) = graph.get_requirement(parent) else {
                continue;
            };
            if link_state(c, p) == LinkState::Suspect {
                links.push(SuspectLink {
                    child: child.clone(),
                    parent: parent.to_string(),
                    confirmed: engine.parent_at_confirmation(&child, parent)?,
                    now: p.clone(),
                });
            }
        }
    }
    Ok(links)
}

/// Watch the project for changed requirement and source files; the
/// tool's own files (`.req/`, `.git/`, `target/`) are ignored, or every
/// scan would trigger the next one.
// REQ: LLR-0054
fn watch(base: &Path, commands: Sender<Command>) -> Option<notify::RecommendedWatcher> {
    use notify::{EventKind, RecursiveMode, Watcher};
    // Proposals (`.req/proposals/`) are watched: an assistant may add one.
    let ignored = |p: &PathBuf| {
        !p.starts_with(".req/proposals")
            && p.components()
                .any(|c| matches!(c.as_os_str().to_str(), Some(".req" | ".git" | "target")))
    };
    let base_for_filter = base.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let relevant = event.paths.iter().any(|p| {
            let rel = p
                .strip_prefix(&base_for_filter)
                .map(Path::to_path_buf)
                .unwrap_or_else(|_| p.clone());
            !ignored(&rel)
        });
        if relevant {
            commands.send(Command::Refresh).ok();
        }
    })
    .ok()?;
    watcher.watch(base, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}
