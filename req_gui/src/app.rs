//! The window: requirement tree, detail with trace, and dashboard
//! (LLR-0054). Everything shown comes from the latest [`Snapshot`] or a
//! trace the engine produced; this module only lays it out.

use crate::colours::{self, Colours};
use crate::worker::{AuditRequest, Command, DecisionReport, Event, Settings, Snapshot, Worker};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use req_engine::{Fulfilment, ReqEngine, Requirement};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Dashboard,
    Requirement,
    Review,
    Repositories,
    Check,
    Data,
    Audits,
}

/// A decision waiting for the person's confirmation in a dialog (LLR-0055).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    Confirm {
        child: String,
    },
    /// Pull one upstream (`Some`) or all (LLR-0057).
    Pull {
        id: Option<String>,
    },
    /// Collect one downstream bundle (`Some`) or all (LLR-0057).
    Collect {
        id: Option<String>,
    },
    /// Write the trace bundle for the level above (LLR-0057).
    Publish,
    /// Import a ReqIF file after its preview (LLR-0063).
    #[cfg(feature = "reqif")]
    ReqifImport {
        file: PathBuf,
        mapping: Option<PathBuf>,
        preview: req_reqif::ImportPreview,
    },
    /// Import a JSON or Markdown file after its preview (LLR-0066).
    Import {
        file: PathBuf,
        format: String,
        preview: req_view::ImportPreview,
    },
    /// Import the selected AI suggestions as drafts (LLR-0066).
    ImportAi {
        file: PathBuf,
        selected: Vec<usize>,
        titles: Vec<String>,
    },
    /// Write a CI configuration (`github` or `gitlab`) to `file` (LLR-0067).
    GenerateCi {
        kind: String,
        file: PathBuf,
    },
    /// Install the pre-commit hook (LLR-0067).
    InstallHook,
    /// Remove the pre-commit hook (LLR-0067).
    RemoveHook,
    /// Rewrite the listed files with `req migrate` (LLR-0066).
    Migrate {
        files: Vec<PathBuf>,
    },
    /// Re-confirm every listed requirement's links (LLR-0065).
    ConfirmAll {
        ids: Vec<String>,
    },
    /// Write changed project settings (LLR-0064).
    SaveSettings {
        changes: Vec<String>,
        settings: Settings,
    },
    /// Remove a requirement; `draft: false` makes it a decision (LLR-0064).
    Remove {
        id: String,
        draft: bool,
    },
    /// Save an edit that changes the status (LLR-0056).
    SaveStatus {
        id: String,
        from: String,
        to: String,
    },
    Accept {
        name: String,
        stale: bool,
    },
    Reject {
        name: String,
    },
}

/// The fields of a requirement being edited (LLR-0056).
#[derive(Debug, Clone)]
pub struct EditForm {
    /// The requirement as it was when the form opened.
    pub opened: Requirement,
    pub title: String,
    pub text: String,
    pub status: req_engine::RequirementStatus,
    /// Comma-separated parent IDs.
    pub parents: String,
}

impl EditForm {
    fn of(req: &Requirement) -> Self {
        Self {
            opened: req.clone(),
            title: req.title.clone(),
            text: req.text.clone(),
            status: req.status,
            parents: req.parents().join(", "),
        }
    }

    /// Only what changed, for `update_requirement`.
    fn update(&self) -> req_engine::RequirementUpdate {
        let parents: Vec<String> = self
            .parents
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
        let o = &self.opened;
        req_engine::RequirementUpdate {
            title: (self.title.trim() != o.title).then(|| self.title.clone()),
            text: (self.text.trim() != o.text.trim()).then(|| self.text.clone()),
            status: (self.status != o.status).then_some(self.status),
            parents: (parents.iter().map(String::as_str).collect::<Vec<_>>() != o.parents())
                .then_some(parents),
        }
    }
}

/// The ReqIF window: import or export, file and optional mapping (LLR-0063).
#[cfg(feature = "reqif")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReqifForm {
    pub export: bool,
    pub file: Option<PathBuf>,
    pub mapping: Option<PathBuf>,
}

/// Search and filters of the tree (LLR-0065).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Matches ID or title, case-insensitive.
    pub text: String,
    /// Kind prefix, e.g. `LLR`.
    pub kind: Option<String>,
    pub status: Option<req_engine::RequirementStatus>,
    pub state: Option<Fulfilment>,
}

impl Filter {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
            && self.kind.is_none()
            && self.status.is_none()
            && self.state.is_none()
    }
}

/// The fields of a new project (LLR-0064).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewProjectForm {
    pub dir: Option<PathBuf>,
    pub project_id: String,
}

/// The fields of a new requirement (LLR-0056).
#[derive(Debug, Clone, Default)]
pub struct NewForm {
    pub kind: String,
    pub title: String,
    pub parent: String,
}

/// The `req-gui` application state.
pub struct ReqGuiApp {
    /// The open project; `None` until one is chosen.
    base: Option<PathBuf>,
    worker: Option<Worker>,
    /// For the workers of projects opened later.
    ctx: Option<egui::Context>,
    snapshot: Option<std::sync::Arc<Snapshot>>,
    selected: Option<String>,
    trace: Option<(String, String)>,
    error: Option<String>,
    view: View,
    markdown: CommonMarkCache,
    colours: Colours,
    /// Where the colours are stored; `None`: not stored.
    colours_path: Option<PathBuf>,
    show_colours: bool,
    pending: Option<Pending>,
    info: Option<String>,
    reference: String,
    report: Option<DecisionReport>,
    fonts_set: bool,
    edit: Option<EditForm>,
    new: Option<NewForm>,
    /// After a conflict: reopen the form from the next snapshot.
    reload_edit: bool,
    settings: Option<Settings>,
    new_project: Option<NewProjectForm>,
    filter: Filter,
    /// IDs shown in the tree under the current filter; `None`: all.
    visible: Option<BTreeSet<String>>,
    impact: Option<req_engine::trace::ImpactResult>,
    /// The history of the selected requirement and the open entry
    /// (LLR-0068).
    history: Option<(String, Option<Vec<req_view::history::HistoryEntry>>)>,
    history_open: Option<usize>,
    /// Editor command with `{file}` and `{line}`; empty: system default.
    editor: String,
    /// The loaded AI suggestions: file and (selected, label) (LLR-0066).
    suggestions: Option<(PathBuf, Vec<(bool, String)>)>,
    provenance: Option<Vec<String>>,
    export_format: String,
    /// The last audit: title and JSON (LLR-0067).
    audit: Option<(String, String)>,
    #[cfg(feature = "reqif")]
    reqif: Option<ReqifForm>,
}

impl ReqGuiApp {
    /// Open the project at `base`. With an egui context the window repaints
    /// as soon as the worker has news.
    // REQ: LLR-0054
    pub fn new(base: &Path, ctx: Option<egui::Context>) -> Self {
        Self::with_colours_path(base, ctx, Colours::default_path())
    }

    /// Like [`Self::new`], with the colours stored in `colours_path`.
    // REQ: LLR-0059
    pub fn with_colours_path(
        base: &Path,
        ctx: Option<egui::Context>,
        colours_path: Option<PathBuf>,
    ) -> Self {
        Self::start(Some(base), ctx, colours_path)
    }

    /// Start with `base` if it is a req project, otherwise with the last
    /// opened project, otherwise without a project (a start page offers
    /// *Open project…*). The colours and the last project are kept next to
    /// `colours_path` (LLR-0054, LLR-0059).
    // REQ: LLR-0054
    pub fn start(
        base: Option<&Path>,
        ctx: Option<egui::Context>,
        colours_path: Option<PathBuf>,
    ) -> Self {
        let colours = colours_path
            .as_deref()
            .map(Colours::load)
            .unwrap_or_default();
        let mut app = Self {
            base: None,
            worker: None,
            ctx,
            snapshot: None,
            selected: None,
            trace: None,
            error: None,
            view: View::Dashboard,
            markdown: CommonMarkCache::default(),
            colours,
            colours_path,
            show_colours: false,
            pending: None,
            info: None,
            reference: "HEAD".to_string(),
            report: None,
            fonts_set: false,
            edit: None,
            new: None,
            reload_edit: false,
            settings: None,
            new_project: None,
            filter: Filter::default(),
            visible: None,
            impact: None,
            history: None,
            history_open: None,
            editor: String::new(),
            suggestions: None,
            provenance: None,
            export_format: "json".to_string(),
            audit: None,
            #[cfg(feature = "reqif")]
            reqif: None,
        };
        app.editor = app.load_editor();
        let given = base.map(Path::to_path_buf);
        let last = app.last_project();
        match (given, last) {
            (Some(b), _) if req_engine::config::is_initialized(&b) => {
                app.open_project(&b);
            }
            (Some(b), last) => {
                app.error = Some(not_a_project(&b));
                if let Some(l) = last.filter(|l| req_engine::config::is_initialized(l)) {
                    app.open_project(&l);
                    app.error = Some(not_a_project(&b));
                }
            }
            (None, Some(l)) if req_engine::config::is_initialized(&l) => {
                app.open_project(&l);
            }
            _ => {}
        }
        app
    }

    /// Open the project in `dir`: the views start afresh; a folder without
    /// `.req/` is refused with a message (LLR-0054).
    // REQ: LLR-0054
    pub fn open_project(&mut self, dir: &Path) -> bool {
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !req_engine::config::is_initialized(&dir) {
            self.error = Some(not_a_project(&dir));
            return false;
        }
        let ctx = self.ctx.clone();
        self.worker = Some(Worker::spawn(&dir, move || {
            if let Some(ctx) = &ctx {
                ctx.request_repaint();
            }
        }));
        self.snapshot = None;
        self.selected = None;
        self.trace = None;
        self.pending = None;
        self.report = None;
        self.edit = None;
        self.new = None;
        self.reload_edit = false;
        self.error = None;
        self.info = None;
        self.view = View::Dashboard;
        self.base = Some(dir.clone());
        self.store_last_project(&dir);
        true
    }

    /// Create a req project in `dir` with an optional project ID, like
    /// `req init`, and open it; a folder that already is a project is
    /// refused (LLR-0064).
    // REQ: LLR-0064
    pub fn create_project(&mut self, dir: &Path, project_id: &str) -> bool {
        use req_engine::config::Config;
        if req_engine::config::is_initialized(dir) {
            self.error = Some(format!("{} already is a req project", dir.display()));
            return false;
        }
        let created = std::fs::create_dir_all(dir)
            .map_err(req_engine::Error::from)
            .and_then(|_| ReqEngine::init(dir, None))
            .and_then(|_| {
                let path = Config::config_path(dir);
                let settings = Settings {
                    project_id: project_id.to_string(),
                    ..Settings::of(&Config::load(&path)?)
                };
                settings.apply(Config::load(&path)?)?.save(&path)
            });
        match created {
            Ok(()) => {
                let opened = self.open_project(dir);
                if opened {
                    self.info = Some(format!("project created in {}", dir.display()));
                }
                opened
            }
            Err(e) => {
                self.error = Some(e.to_string());
                false
            }
        }
    }

    /// Open the form for a new project.
    pub fn begin_new_project(&mut self) {
        self.new_project = Some(NewProjectForm::default());
    }

    /// The open new-project form.
    pub fn new_project_mut(&mut self) -> Option<&mut NewProjectForm> {
        self.new_project.as_mut()
    }

    /// Open the settings form with the project's current settings.
    pub fn open_settings(&mut self) {
        self.settings = self.snapshot.as_ref().map(|s| s.settings.clone());
    }

    /// The open settings form.
    pub fn settings_mut(&mut self) -> Option<&mut Settings> {
        self.settings.as_mut()
    }

    /// Check the settings form the way the engine loads a configuration;
    /// a valid change asks in a dialog, an invalid one is refused
    /// (LLR-0064).
    // REQ: LLR-0064
    pub fn save_settings(&mut self) {
        let (Some(form), Some(base), Some(snapshot)) = (&self.settings, &self.base, &self.snapshot)
        else {
            return;
        };
        let path = req_engine::config::Config::config_path(base);
        let checked = req_engine::config::Config::load(&path).and_then(|c| form.apply(c));
        match checked {
            Err(e) => self.error = Some(format!("settings not saved: {e}")),
            Ok(config) => {
                let new = Settings::of(&config);
                let changes = snapshot.settings.changes(&new);
                if changes.is_empty() {
                    self.info = Some("settings unchanged".to_string());
                    self.settings = None;
                } else {
                    self.pending = Some(Pending::SaveSettings {
                        changes,
                        settings: new,
                    });
                }
            }
        }
    }

    /// The open project, if any.
    pub fn project(&self) -> Option<&Path> {
        self.base.as_deref()
    }

    /// The last error message, if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn last_project_path(&self) -> Option<PathBuf> {
        self.colours_path
            .as_deref()
            .and_then(Path::parent)
            .map(|d| d.join("last-project"))
    }

    fn last_project(&self) -> Option<PathBuf> {
        let path = self.last_project_path()?;
        let text = std::fs::read_to_string(path).ok()?;
        Some(PathBuf::from(text.trim())).filter(|p| !p.as_os_str().is_empty())
    }

    fn store_last_project(&self, dir: &Path) {
        if let Some(path) = self.last_project_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, dir.to_string_lossy().as_bytes());
        }
    }

    fn send(&self, command: Command) {
        if let Some(w) = &self.worker {
            w.send(command);
        }
    }

    /// Choose a project folder in the native dialog and open it.
    fn choose_project(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.open_project(&dir);
        }
    }

    /// The decision waiting for confirmation, if any.
    pub fn pending(&self) -> Option<&Pending> {
        self.pending.as_ref()
    }

    /// The last completed action, e.g. `LLR-0002 confirmed`.
    pub fn info(&self) -> Option<&str> {
        self.info.as_deref()
    }

    /// The last decision report, if one was requested.
    pub fn report(&self) -> Option<&DecisionReport> {
        self.report.as_ref()
    }

    /// `true` if `id` may be edited: local requirements only, not those of
    /// pulled upstreams (LLR-0056).
    pub fn can_edit(&self, id: &str) -> bool {
        req_engine::namespace::split_namespace(id).0.is_none()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.requirements.iter().any(|r| r.id == id))
    }

    /// Open the edit form for `id`; `false` if it cannot be edited.
    // REQ: LLR-0056
    pub fn begin_edit(&mut self, id: &str) -> bool {
        if !self.can_edit(id) {
            return false;
        }
        let Some(req) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.requirements.iter().find(|r| r.id == id))
        else {
            return false;
        };
        self.edit = Some(EditForm::of(req));
        self.selected = Some(id.to_string());
        self.view = View::Requirement;
        true
    }

    /// The title in the open edit form, if a form is open.
    pub fn edit_mut_ref_title(&self) -> Option<&str> {
        self.edit.as_ref().map(|f| f.title.as_str())
    }

    /// The open edit form, for changing its fields.
    pub fn edit_mut(&mut self) -> Option<&mut EditForm> {
        self.edit.as_mut()
    }

    /// Save the edit form: a status change first asks in a dialog.
    // REQ: LLR-0056
    pub fn save_edit(&mut self) {
        let Some(form) = &self.edit else { return };
        if form.status != form.opened.status {
            self.pending = Some(Pending::SaveStatus {
                id: form.opened.id.clone(),
                from: form.opened.status.as_str().to_string(),
                to: form.status.as_str().to_string(),
            });
        } else {
            self.send_save();
        }
    }

    fn send_save(&mut self) {
        if let Some(form) = self.edit.take() {
            self.send(Command::Save {
                update: form.update(),
                opened: Box::new(form.opened),
            });
        }
    }

    /// Open the form for a new requirement.
    pub fn begin_new(&mut self) {
        let kind = self
            .snapshot
            .as_ref()
            .and_then(|s| s.kinds.first().cloned())
            .unwrap_or_default();
        self.new = Some(NewForm {
            kind,
            ..Default::default()
        });
    }

    /// The open new-requirement form.
    pub fn new_mut(&mut self) -> Option<&mut NewForm> {
        self.new.as_mut()
    }

    /// Create the requirement of the new form as a draft.
    // REQ: LLR-0056
    pub fn create(&mut self) {
        if let Some(form) = self.new.take() {
            let parent = Some(form.parent.trim().to_string()).filter(|p| !p.is_empty());
            self.send(Command::Create {
                kind: form.kind,
                title: form.title,
                parent,
            });
        }
    }

    /// Open the ReqIF window for import (`false`) or export (`true`).
    #[cfg(feature = "reqif")]
    pub fn open_reqif(&mut self, export: bool) {
        self.reqif = Some(ReqifForm {
            export,
            file: None,
            mapping: None,
        });
    }

    /// The open ReqIF window, for setting the files.
    #[cfg(feature = "reqif")]
    pub fn reqif_mut(&mut self) -> Option<&mut ReqifForm> {
        self.reqif.as_mut()
    }

    /// Show the check report.
    pub fn show_check(&mut self) {
        self.view = View::Check;
    }

    /// Show the multi-repository view.
    pub fn show_repositories(&mut self) {
        self.view = View::Repositories;
    }

    /// Show the review view.
    pub fn show_review(&mut self) {
        self.view = View::Review;
    }

    /// Ask the worker for the decisions against `reference`.
    pub fn compare_with(&mut self, reference: &str) {
        self.reference = reference.to_string();
        self.send(Command::Decisions(reference.to_string()));
    }

    /// The colours in use.
    pub fn colours(&self) -> Colours {
        self.colours
    }

    /// Change the colour of `state` and store it.
    // REQ: LLR-0059
    pub fn set_colour(&mut self, state: Fulfilment, rgb: [u8; 3]) {
        *self.colours.slot(state) = rgb;
        self.store_colours();
    }

    /// Back to the default colours, stored.
    pub fn reset_colours(&mut self) {
        self.colours = Colours::default();
        self.store_colours();
    }

    fn store_colours(&self) {
        if let Some(path) = &self.colours_path {
            let _ = self.colours.save(path);
        }
    }

    /// State text and colour of `id` (from the engine's fulfilment).
    fn state_of(&self, s: &Snapshot, id: &str) -> Option<(Fulfilment, egui::Color32)> {
        s.fulfilment
            .get(id)
            .map(|f| (f.state, self.colours.of(f.state)))
    }

    /// The latest state reported by the engine, if a scan has finished.
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_deref()
    }

    /// Show `id` in the detail view and ask the engine for its trace.
    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_string());
        self.view = View::Requirement;
        self.impact = None;
        self.history = None;
        self.history_open = None;
        self.send(Command::Trace(id.to_string()));
        self.send(Command::Impact(id.to_string()));
        self.send(Command::History(id.to_string()));
    }

    /// Preview importing `file` (format by extension); the import itself
    /// follows the dialog (LLR-0066).
    // REQ: LLR-0066
    pub fn import_file(&mut self, file: &Path) {
        let format = match file.extension().and_then(|e| e.to_str()) {
            Some("json") => "json",
            _ => "markdown",
        };
        self.send(Command::ImportPreview {
            file: file.to_path_buf(),
            format: format.to_string(),
        });
    }

    /// Export as `json`, `markdown` or `ai-context` to `file` (LLR-0066).
    pub fn export_to(&mut self, format: &str, file: &Path) {
        self.send(Command::Export {
            format: format.to_string(),
            file: file.to_path_buf(),
        });
    }

    /// Read the AI suggestions of `file`.
    pub fn load_suggestions(&mut self, file: &Path) {
        self.send(Command::LoadSuggestions(file.to_path_buf()));
    }

    /// The loaded AI suggestions (selected, label), for changing the
    /// selection.
    pub fn suggestions_mut(&mut self) -> Option<&mut Vec<(bool, String)>> {
        self.suggestions.as_mut().map(|(_, v)| v)
    }

    /// `true` once AI suggestions are loaded.
    pub fn has_suggestions(&self) -> bool {
        self.suggestions.is_some()
    }

    /// Ask to import the selected AI suggestions (LLR-0066).
    // REQ: LLR-0066
    pub fn import_selected(&mut self) {
        let Some((file, items)) = &self.suggestions else {
            return;
        };
        let selected: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, (on, _))| *on)
            .map(|(i, _)| i)
            .collect();
        if selected.is_empty() {
            self.info = Some("no suggestion selected".to_string());
            return;
        }
        let titles = selected.iter().map(|i| items[*i].1.clone()).collect();
        self.pending = Some(Pending::ImportAi {
            file: file.clone(),
            selected,
            titles,
        });
    }

    /// Ask the worker which files `req migrate` would rewrite.
    pub fn migrate_preview(&mut self) {
        self.send(Command::MigratePreview);
    }

    /// Run the provenance check.
    pub fn check_provenance(&mut self) {
        self.send(Command::Provenance);
    }

    /// The last provenance check, one line per violation.
    pub fn provenance(&self) -> Option<&[String]> {
        self.provenance.as_deref()
    }

    /// Run an audit (LLR-0067).
    pub fn run_audit(&mut self, request: AuditRequest) {
        self.send(Command::Audit(request));
    }

    /// The last audit result: title and JSON.
    pub fn audit(&self) -> Option<(&str, &str)> {
        self.audit.as_ref().map(|(t, j)| (t.as_str(), j.as_str()))
    }

    /// Show the audits view.
    pub fn show_audits(&mut self) {
        self.view = View::Audits;
    }

    /// Ask to write the CI configuration `kind` (`github`, `gitlab`)
    /// (LLR-0067).
    pub fn generate_ci(&mut self, kind: &str) {
        let Some(base) = &self.base else { return };
        let file = if kind == "gitlab" {
            base.join("traceability.gitlab-ci.yml")
        } else {
            base.join(".github")
                .join("workflows")
                .join("traceability.yml")
        };
        self.pending = Some(Pending::GenerateCi {
            kind: kind.to_string(),
            file,
        });
    }

    /// Ask to install (`true`) or remove the pre-commit hook (LLR-0067).
    pub fn hook(&mut self, install: bool) {
        self.pending = Some(if install {
            Pending::InstallHook
        } else {
            Pending::RemoveHook
        });
    }

    /// Show the data view (import, export, maintenance).
    pub fn show_data(&mut self) {
        self.view = View::Data;
    }

    /// The tree's search and filters, for changing them.
    pub fn filter_mut(&mut self) -> &mut Filter {
        &mut self.filter
    }

    /// The IDs the tree shows under the current filter: the matches and
    /// their parents (LLR-0065). All IDs without a filter.
    // REQ: LLR-0065
    pub fn visible_ids(&self) -> Vec<String> {
        let Some(s) = &self.snapshot else {
            return Vec::new();
        };
        let mut v: Vec<String> = match Self::visible_set(&self.filter, s) {
            Some(set) => set.into_iter().collect(),
            None => s.requirements.iter().map(|r| r.id.clone()).collect(),
        };
        v.sort();
        v
    }

    fn visible_set(f: &Filter, s: &Snapshot) -> Option<BTreeSet<String>> {
        if f.is_empty() {
            return None;
        }
        let text = f.text.trim().to_lowercase();
        let matches = |r: &Requirement| {
            (text.is_empty()
                || r.id.to_lowercase().contains(&text)
                || r.title.to_lowercase().contains(&text))
                && f.kind
                    .as_ref()
                    .is_none_or(|k| r.id.starts_with(&format!("{k}-")))
                && f.status.is_none_or(|st| r.status == st)
                && f.state
                    .is_none_or(|st| s.fulfilment.get(&r.id).is_some_and(|x| x.state == st))
        };
        let by_id: std::collections::HashMap<&str, &Requirement> =
            s.requirements.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut out = BTreeSet::new();
        for r in s.requirements.iter().filter(|r| matches(r)) {
            // The match and its ancestors, so its place stays visible.
            let mut stack = vec![r.id.as_str()];
            while let Some(id) = stack.pop() {
                if out.insert(id.to_string())
                    && let Some(req) = by_id.get(id)
                {
                    stack.extend(req.parents());
                }
            }
        }
        Some(out)
    }

    /// The history of the selected requirement once it arrived; `None`
    /// inside without Git (LLR-0068).
    pub fn history(&self) -> Option<Option<&[req_view::history::HistoryEntry]>> {
        self.history.as_ref().map(|(_, e)| e.as_deref())
    }

    /// Open the history entry `index` (its diff is shown).
    pub fn open_history(&mut self, index: usize) {
        self.history_open = Some(index);
    }

    /// The impact analysis of the selected requirement (LLR-0065).
    pub fn impact(&self) -> Option<&req_engine::trace::ImpactResult> {
        self.impact.as_ref()
    }

    /// Set the editor command (`{file}`, `{line}`); empty: system default.
    /// Stored per user next to the colours (LLR-0065).
    pub fn set_editor(&mut self, command: &str) {
        self.editor = command.trim().to_string();
        if let Some(path) = self.editor_path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, &self.editor);
        }
    }

    fn editor_path(&self) -> Option<PathBuf> {
        self.colours_path
            .as_deref()
            .and_then(Path::parent)
            .map(|d| d.join("editor"))
    }

    fn load_editor(&self) -> String {
        self.editor_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    /// Open `file` at `line`: with the editor command, or the system's
    /// default application (LLR-0065).
    // REQ: LLR-0065
    pub fn open_location(&mut self, file: &Path, line: usize) {
        let result = if self.editor.is_empty() {
            let mut c = if cfg!(windows) {
                let mut c = std::process::Command::new("cmd");
                c.args(["/C", "start", ""]);
                c
            } else if cfg!(target_os = "macos") {
                std::process::Command::new("open")
            } else {
                std::process::Command::new("xdg-open")
            };
            c.arg(file).spawn().map(|_| ())
        } else {
            let file = file.to_string_lossy();
            let parts: Vec<String> = self
                .editor
                .split_whitespace()
                .map(|p| {
                    p.replace("{file}", &file)
                        .replace("{line}", &line.to_string())
                })
                .collect();
            match parts.split_first() {
                Some((program, args)) => std::process::Command::new(program)
                    .args(args)
                    .spawn()
                    .map(|_| ()),
                None => Ok(()),
            }
        };
        if let Err(e) = result {
            self.error = Some(format!("cannot open {}: {e}", file.display()));
        }
    }

    /// Take the worker's events into the state.
    fn poll(&mut self) {
        let events = self.worker.as_ref().map(Worker::poll).unwrap_or_default();
        for event in events {
            match event {
                Event::Snapshot(s) => {
                    self.snapshot = Some(s);
                    if self.reload_edit {
                        // After a conflict: reopen the form with the file's
                        // state and keep the conflict message visible.
                        self.reload_edit = false;
                        if let Some(id) = self.selected.clone() {
                            self.begin_edit(&id);
                        }
                    } else {
                        self.error = None;
                    }
                    // The selected requirement may have changed: new trace.
                    if let Some(id) = &self.selected {
                        self.send(Command::Trace(id.clone()));
                    }
                }
                Event::Trace(id, text) => self.trace = Some((id, text)),
                Event::Done(message) => {
                    self.info = Some(message);
                    self.error = None;
                }
                Event::Decisions(r) => self.report = Some(*r),
                Event::ImportPreview {
                    file,
                    format,
                    preview,
                } => {
                    self.pending = Some(Pending::Import {
                        file,
                        format,
                        preview,
                    });
                }
                Event::Suggestions { file, items } => {
                    self.suggestions = Some((file, items.into_iter().map(|l| (true, l)).collect()));
                }
                Event::MigratePreview(files) => {
                    if files.is_empty() {
                        self.info = Some("nothing to migrate".to_string());
                    } else {
                        self.pending = Some(Pending::Migrate { files });
                    }
                }
                Event::Provenance(list) => self.provenance = Some(list),
                Event::Audit { title, json } => self.audit = Some((title, json)),
                Event::History { id, entries } => {
                    if self.selected.as_deref() == Some(id.as_str()) {
                        self.history = Some((id, entries));
                    }
                }
                Event::Impact(r) => {
                    if self.selected.as_deref() == Some(r.requirement_id.as_str()) {
                        self.impact = Some(*r);
                    }
                }
                #[cfg(feature = "reqif")]
                Event::ReqifPreview {
                    file,
                    mapping,
                    preview,
                } => {
                    self.pending = Some(Pending::ReqifImport {
                        file,
                        mapping,
                        preview,
                    });
                }
                Event::Created(id) => {
                    self.info = Some(format!("{id} created as draft"));
                    self.error = None;
                    self.selected = Some(id.clone());
                    self.view = View::Requirement;
                    self.send(Command::Trace(id));
                }
                Event::Conflict(message) => {
                    self.error = Some(message);
                    self.reload_edit = true;
                }
                Event::Error(e) => self.error = Some(e),
            }
        }
    }

    /// Draw the whole window into `ui`.
    // REQ: LLR-0054
    pub fn show(&mut self, ui: &mut egui::Ui) {
        if !self.fonts_set {
            // The proportional font has no arrows (→), which the engine's
            // texts and the diffs use: fall back to the bundled "Hack".
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push("Hack".to_owned());
            ui.ctx().set_fonts(fonts);
            self.fonts_set = true;
        }
        self.poll();
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("req");
                // The project folder; the full path on hover.
                if let Some(base) = &self.base {
                    let folder = base.file_name().map_or_else(
                        || base.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    ui.label(folder).on_hover_text(base.display().to_string());
                }
                if ui.button("Open project…").clicked() {
                    self.choose_project();
                }
                if ui.button("New project…").clicked() {
                    self.begin_new_project();
                }
                if self.base.is_some() && ui.button("Settings").clicked() {
                    self.open_settings();
                }
                ui.separator();
                ui.selectable_value(&mut self.view, View::Dashboard, "Dashboard");
                if self.selected.is_some() {
                    ui.selectable_value(&mut self.view, View::Requirement, "Requirement");
                }
                ui.selectable_value(&mut self.view, View::Review, "Review");
                ui.selectable_value(&mut self.view, View::Repositories, "Repositories");
                ui.selectable_value(&mut self.view, View::Check, "Check");
                ui.selectable_value(&mut self.view, View::Data, "Data");
                ui.selectable_value(&mut self.view, View::Audits, "Audits");
                if ui.button("New requirement").clicked() {
                    self.begin_new();
                }
                #[cfg(feature = "reqif")]
                {
                    if ui.button("Import ReqIF…").clicked() {
                        self.open_reqif(false);
                    }
                    if ui.button("Export ReqIF…").clicked() {
                        self.open_reqif(true);
                    }
                }
                if ui.button("Preferences").clicked() {
                    self.show_colours = !self.show_colours;
                }
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::RED, e);
                } else if let Some(i) = &self.info {
                    ui.label(i);
                }
            });
        });
        self.colours_window(ui);
        self.new_project_window(ui);
        self.settings_window(ui);
        self.new_window(ui);
        #[cfg(feature = "reqif")]
        self.reqif_window(ui);
        if self.base.is_none() {
            // No project yet: a start page instead of an error (LLR-0054).
            let mut open = false;
            egui::CentralPanel::default().show(ui, |ui| {
                ui.heading("No req project open");
                ui.label("Choose a folder that contains a req project (a .req/ folder).");
                if ui.button("Open project…").clicked() {
                    open = true;
                }
                if ui.button("New project…").clicked() {
                    self.new_project = Some(NewProjectForm::default());
                }
            });
            if open {
                self.choose_project();
            }
            self.new_project_window(ui);
            return;
        }
        let Some(snapshot) = self.snapshot.clone() else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label("Scanning…");
            });
            return;
        };
        egui::Panel::left("tree")
            .default_size(320.0)
            .show(ui, |ui| {
                self.filters(ui, &snapshot);
                egui::ScrollArea::vertical().show(ui, |ui| self.tree(ui, &snapshot));
            });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.view {
                View::Dashboard => dashboard(ui, &snapshot, &self.colours),
                View::Requirement => self.detail(ui, &snapshot),
                View::Review => self.review(ui, &snapshot),
                View::Repositories => self.repositories(ui, &snapshot),
                View::Check => self.check_report(ui, &snapshot),
                View::Data => self.data_view(ui),
                View::Audits => self.audits_view(ui),
            });
        });
        self.dialog(ui);
    }

    /// Suspect links, proposals and the decision report (LLR-0055).
    // REQ: LLR-0055
    fn review(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        ui.heading(format!("Suspect links ({})", s.suspect_links.len()));
        let mut all: Vec<String> = s
            .gaps
            .suspect
            .iter()
            .chain(&s.gaps.unconfirmed)
            .cloned()
            .collect();
        all.sort();
        all.dedup();
        if !all.is_empty() && ui.button("Confirm all…").clicked() {
            self.pending = Some(Pending::ConfirmAll { ids: all });
        }
        for link in &s.suspect_links {
            ui.group(|ui| {
                ui.strong(format!("{} → {} changed", link.child, link.parent));
                match &link.confirmed {
                    Some(before) => show_diff(ui, &req_view::diff(before, &link.now)),
                    None => {
                        ui.label(format!(
                            "No earlier version of {} found in the Git history",
                            link.parent
                        ));
                    }
                }
                if ui.button(format!("Confirm {}…", link.child)).clicked() {
                    self.pending = Some(Pending::Confirm {
                        child: link.child.clone(),
                    });
                }
            });
        }
        ui.separator();
        ui.heading(format!("Proposals ({})", s.proposals.len()));
        for item in &s.proposals {
            let p = &item.proposal;
            ui.group(|ui| {
                ui.strong(format!("{} for {} from {}", p.name, p.target, p.origin));
                if p.stale {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!("stale: {} changed since it was proposed", p.target),
                    );
                }
                ui.label(format!("Rationale: {}", p.rationale));
                match &item.preview {
                    Ok((before, after)) => show_diff(ui, &req_view::diff(before, after)),
                    Err(e) => {
                        ui.colored_label(egui::Color32::RED, format!("cannot be applied: {e}"));
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button(format!("Accept {}…", p.name)).clicked() {
                        self.pending = Some(Pending::Accept {
                            name: p.name.clone(),
                            stale: p.stale,
                        });
                    }
                    if ui.button(format!("Reject {}…", p.name)).clicked() {
                        self.pending = Some(Pending::Reject {
                            name: p.name.clone(),
                        });
                    }
                });
            });
        }
        ui.separator();
        ui.heading("Decisions");
        ui.horizontal(|ui| {
            ui.label("Compare with");
            ui.text_edit_singleline(&mut self.reference);
            if ui.button("Compare").clicked() {
                let reference = self.reference.clone();
                self.compare_with(&reference);
            }
        });
        if let Some(r) = &self.report {
            ui.label(format!(
                "Decisions against {} ({})",
                r.reference,
                r.decisions.len()
            ));
            for d in &r.decisions {
                ui.label(format!("  {:?}  {}  {}", d.kind, d.id, d.detail));
            }
            for v in &r.violations {
                ui.colored_label(egui::Color32::RED, format!("FAILED: {v}"));
            }
            if r.violations.is_empty() && r.errors == 0 {
                ui.colored_label(self.colours.of(Fulfilment::Fulfilled), "ready to merge");
            }
        }
    }

    /// Upstreams, downstreams, coverage across levels and approval
    /// findings, as the engine reports them (LLR-0057).
    // REQ: LLR-0057
    fn repositories(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        let short = |c: &Option<String>| {
            c.as_deref()
                .map_or("-".to_string(), |c| c.chars().take(12).collect())
        };
        ui.heading("Upstreams");
        if s.upstream_ids.is_empty() {
            ui.label("No upstream configured");
        }
        for u in &s.upstreams {
            let via = u
                .via
                .as_deref()
                .map_or(String::new(), |v| format!(" (via {v})"));
            let dirty = if u.dirty { ", uncommitted" } else { "" };
            ui.label(format!("{}{via}: commit {}{dirty}", u.id, short(&u.commit)));
        }
        ui.horizontal_wrapped(|ui| {
            for id in &s.upstream_ids {
                if ui.button(format!("Pull {id}…")).clicked() {
                    self.pending = Some(Pending::Pull {
                        id: Some(id.clone()),
                    });
                }
            }
            if s.upstream_ids.len() > 1 && ui.button("Pull all…").clicked() {
                self.pending = Some(Pending::Pull { id: None });
            }
        });
        ui.separator();
        ui.heading("Downstreams");
        if s.downstream_ids.is_empty() {
            ui.label("No downstream configured");
        }
        for d in &s.downstreams {
            ui.label(format!(
                "{}: commit {}, bundle {}",
                d.id,
                short(&d.commit),
                d.hash.chars().take(12).collect::<String>()
            ));
        }
        ui.horizontal_wrapped(|ui| {
            for id in &s.downstream_ids {
                if ui.button(format!("Collect {id}…")).clicked() {
                    self.pending = Some(Pending::Collect {
                        id: Some(id.clone()),
                    });
                }
            }
            if s.downstream_ids.len() > 1 && ui.button("Collect all…").clicked() {
                self.pending = Some(Pending::Collect { id: None });
            }
        });
        if let Some(d) = &s.deep {
            ui.label(format!(
                "Across levels: {} / {} covered",
                d.covered, d.top_level
            ));
        }
        for m in &s.gaps.not_covered {
            ui.label(format!("  {}: {}", m.path.join(" → "), m.reason.as_str()));
        }
        ui.separator();
        ui.heading("Trace bundle");
        if ui.button("Publish…").clicked() {
            self.pending = Some(Pending::Publish);
        }
        for f in &s.approval_findings {
            ui.colored_label(egui::Color32::YELLOW, f);
        }
    }

    /// The confirmation dialog of a pending decision.
    fn dialog(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = self.pending.clone() else {
            return;
        };
        let (question, ok) = match &pending {
            Pending::Confirm { child } => (
                format!("Confirm that {child} still fits its changed parent(s)?"),
                "Confirm",
            ),
            Pending::Accept { name, stale: false } => {
                (format!("Accept proposal {name}?"), "Accept")
            }
            Pending::Accept { name, stale: true } => (
                format!("Proposal {name} is stale: its requirement changed since. Accept anyway?"),
                "Accept anyway",
            ),
            Pending::Reject { name } => (format!("Reject proposal {name}?"), "Reject"),
            Pending::Pull { id } => (
                format!(
                    "Pull the baseline of {}? This replaces requirements/external/ and \
                     .req/upstream.lock.",
                    id.as_deref().unwrap_or("every upstream")
                ),
                "Pull",
            ),
            Pending::Collect { id } => (
                format!(
                    "Collect the bundle of {}? This updates .req/downstream/ and the lock.",
                    id.as_deref().unwrap_or("every downstream")
                ),
                "Collect",
            ),
            Pending::Publish => (
                "Write the trace bundle for the level above?".to_string(),
                "Publish",
            ),
            #[cfg(feature = "reqif")]
            Pending::ReqifImport { file, preview, .. } => {
                let list = |ids: &[String]| {
                    if ids.is_empty() {
                        "none".to_string()
                    } else {
                        ids.join(", ")
                    }
                };
                (
                    format!(
                        "Import {}? New: {}. Changed: {}.",
                        file.display(),
                        list(&preview.new),
                        list(&preview.changed)
                    ),
                    "Import",
                )
            }
            Pending::Import { file, preview, .. } => {
                let list = |ids: &[String]| {
                    if ids.is_empty() {
                        "none".to_string()
                    } else {
                        ids.join(", ")
                    }
                };
                (
                    format!(
                        "Import {}? New: {}. Changed: {}.",
                        file.display(),
                        list(&preview.new),
                        list(&preview.changed)
                    ),
                    "Import",
                )
            }
            Pending::ImportAi { titles, .. } => (
                format!("Import these suggestions as drafts?\n{}", titles.join("\n")),
                "Import suggestions",
            ),
            Pending::GenerateCi { file, .. } => (format!("Write {}?", file.display()), "Write"),
            Pending::InstallHook => (
                "Install the pre-commit hook (.git/hooks/pre-commit)?".to_string(),
                "Install hook",
            ),
            Pending::RemoveHook => (
                "Remove the pre-commit hook (.git/hooks/pre-commit)?".to_string(),
                "Remove hook",
            ),
            Pending::Migrate { files } => {
                let base = self.base.clone().unwrap_or_default();
                let shown: Vec<String> = files
                    .iter()
                    .map(|f| f.strip_prefix(&base).unwrap_or(f).display().to_string())
                    .collect();
                (
                    format!(
                        "Rewrite these files with req migrate?\n{}",
                        shown.join("\n")
                    ),
                    "Migrate",
                )
            }
            Pending::ConfirmAll { ids } => (
                format!(
                    "Confirm that these requirements still fit their changed or unconfirmed parents?\n{}",
                    ids.join(", ")
                ),
                "Confirm all",
            ),
            Pending::SaveSettings { changes, .. } => (
                format!("Save these settings changes?\n{}", changes.join("\n")),
                "Save settings",
            ),
            Pending::Remove { id, draft: true } => (format!("Remove the draft {id}?"), "Remove"),
            Pending::Remove { id, draft: false } => (
                format!("{id} is not a draft: removing it is a decision. Remove {id}?"),
                "Remove",
            ),
            Pending::SaveStatus { id, from, to } => (
                format!("Change the status of {id} from {from} to {to}?"),
                "Change status",
            ),
        };
        let mut decided: Option<bool> = None;
        let modal =
            egui::Modal::new(egui::Id::unique("req-gui decision dialog")).show(ui.ctx(), |ui| {
                ui.label(&question);
                ui.label("This is a decision; it appears in the pull request's decision report.");
                ui.horizontal(|ui| {
                    if ui.button(ok).clicked() {
                        decided = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        decided = Some(false);
                    }
                });
            });
        if modal.should_close() && decided.is_none() {
            decided = Some(false);
        }
        if let Some(yes) = decided {
            self.pending = None;
            if let Some(result) = self.setup_action(&pending, yes) {
                match result {
                    Ok(message) => self.info = Some(message),
                    Err(e) => self.error = Some(e),
                }
                return;
            }
            if let Pending::SaveStatus { .. } = pending {
                if yes {
                    self.send_save();
                }
                return;
            }
            if yes {
                let command = match pending {
                    Pending::Confirm { child } => Command::Confirm(child),
                    Pending::Accept { name, stale } => Command::Accept(name, stale),
                    Pending::Reject { name } => Command::Reject(name),
                    Pending::Pull { id } => Command::Pull(id),
                    Pending::Collect { id } => Command::Collect(id),
                    Pending::Publish => Command::Publish,
                    Pending::ConfirmAll { .. } => Command::ConfirmAll,
                    Pending::Import { file, format, .. } => Command::Import { file, format },
                    Pending::ImportAi { file, selected, .. } => {
                        self.suggestions = None;
                        Command::ImportAi { file, selected }
                    }
                    Pending::Migrate { .. } => Command::Migrate,
                    Pending::SaveSettings { settings, .. } => {
                        self.settings = None;
                        Command::SaveSettings(Box::new(settings))
                    }
                    Pending::Remove { id, .. } => {
                        if self.selected.as_deref() == Some(id.as_str()) {
                            self.selected = None;
                            self.view = View::Dashboard;
                        }
                        Command::Remove(id)
                    }
                    #[cfg(feature = "reqif")]
                    Pending::ReqifImport { file, mapping, .. } => {
                        Command::ReqifImport { file, mapping }
                    }
                    Pending::SaveStatus { .. }
                    | Pending::GenerateCi { .. }
                    | Pending::InstallHook
                    | Pending::RemoveHook => unreachable!("handled above"),
                };
                self.send(command);
            }
        }
    }

    /// The edit form: fields left, Markdown preview right (LLR-0056).
    // REQ: LLR-0056
    fn edit_form(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        let mut save = false;
        let mut cancel = false;
        let Some(form) = self.edit.as_mut() else {
            return;
        };
        ui.heading(format!("Edit {}", form.opened.id));
        egui::Grid::new("edit").num_columns(2).show(ui, |ui| {
            ui.label("Title");
            ui.text_edit_singleline(&mut form.title);
            ui.end_row();
            ui.label("Status");
            egui::ComboBox::from_id_salt("status")
                .selected_text(form.status.as_str())
                .show_ui(ui, |ui| {
                    use req_engine::RequirementStatus::*;
                    for st in [Draft, Approved, Deprecated, Rejected] {
                        ui.selectable_value(&mut form.status, st, st.as_str());
                    }
                });
            ui.end_row();
            ui.label("Parents");
            ui.text_edit_singleline(&mut form.parents);
            ui.end_row();
        });
        let _ = s;
        ui.columns(2, |cols| {
            cols[0].label("Text (Markdown)");
            cols[0].add(
                egui::TextEdit::multiline(&mut form.text)
                    .code_editor()
                    .desired_rows(20)
                    .desired_width(f32::INFINITY),
            );
            cols[1].label("Preview");
            CommonMarkViewer::new().show(&mut cols[1], &mut self.markdown, &form.text);
        });
        ui.horizontal(|ui| {
            if ui.button("Save").clicked() {
                save = true;
            }
            if ui.button("Cancel edit").clicked() {
                cancel = true;
            }
            ui.label("Saving changes the file; commit it in your pull request.");
        });
        if save {
            self.save_edit();
        }
        if cancel {
            self.edit = None;
        }
    }

    /// The ReqIF window: files chosen in the native file dialog; import
    /// asks for a preview first, export writes the chosen file (LLR-0063).
    #[cfg(feature = "reqif")]
    // REQ: LLR-0063
    fn reqif_window(&mut self, ui: &mut egui::Ui) {
        let mut run = false;
        let mut close = false;
        let Some(form) = self.reqif.as_mut() else {
            return;
        };
        let title = if form.export {
            "Export ReqIF"
        } else {
            "Import ReqIF"
        };
        let shown = |p: &Option<PathBuf>| {
            p.as_ref()
                .map_or("(none)".to_string(), |p| p.display().to_string())
        };
        egui::Window::new(title).show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("ReqIF file: {}", shown(&form.file)));
                if ui.button("Choose…").clicked() {
                    let dialog = rfd::FileDialog::new().add_filter("ReqIF", &["reqif", "reqifz"]);
                    let chosen = if form.export {
                        dialog.set_file_name("requirements.reqif").save_file()
                    } else {
                        dialog.pick_file()
                    };
                    if chosen.is_some() {
                        form.file = chosen;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(format!("Mapping (optional): {}", shown(&form.mapping)));
                if ui.button("Choose mapping…").clicked()
                    && let Some(m) = rfd::FileDialog::new()
                        .add_filter("YAML", &["yaml", "yml"])
                        .pick_file()
                {
                    form.mapping = Some(m);
                }
                if form.mapping.is_some() && ui.button("Clear").clicked() {
                    form.mapping = None;
                }
            });
            ui.horizontal(|ui| {
                let label = if form.export { "Export" } else { "Import…" };
                if ui
                    .add_enabled(form.file.is_some(), egui::Button::new(label))
                    .clicked()
                {
                    run = true;
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if run && let Some(form) = self.reqif.take() {
            let (file, mapping) = (form.file.expect("enabled only with a file"), form.mapping);
            self.send(if form.export {
                Command::ReqifExport { file, mapping }
            } else {
                Command::ReqifPreview { file, mapping }
            });
        }
        if close {
            self.reqif = None;
        }
    }

    /// The window for a new requirement (created as draft).
    fn new_window(&mut self, ui: &mut egui::Ui) {
        let Some(kinds) = self.snapshot.as_ref().map(|s| s.kinds.clone()) else {
            return;
        };
        let mut create = false;
        let mut close = false;
        let Some(form) = self.new.as_mut() else {
            return;
        };
        egui::Window::new("New requirement").show(ui.ctx(), |ui| {
            egui::Grid::new("new").num_columns(2).show(ui, |ui| {
                ui.label("Kind");
                egui::ComboBox::from_id_salt("kind")
                    .selected_text(form.kind.clone())
                    .show_ui(ui, |ui| {
                        for k in &kinds {
                            ui.selectable_value(&mut form.kind, k.clone(), k);
                        }
                    });
                ui.end_row();
                ui.label("Title");
                ui.text_edit_singleline(&mut form.title);
                ui.end_row();
                ui.label("Parent");
                ui.text_edit_singleline(&mut form.parent);
                ui.end_row();
            });
            ui.label("New requirements start as draft.");
            ui.horizontal(|ui| {
                if ui.button("Create").clicked() {
                    create = true;
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if create {
            self.create();
        }
        if close {
            self.new = None;
        }
    }

    /// Every message of `req check`; a message about a requirement opens
    /// it (LLR-0064).
    // REQ: LLR-0064
    fn check_report(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        use req_engine::trace::Severity;
        let errors = s
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count();
        ui.heading(format!(
            "Check: {errors} errors, {} warnings",
            s.issues.len() - errors
        ));
        if s.issues.is_empty() {
            ui.label("All checks passed");
        }
        for issue in &s.issues {
            let (tag, colour) = match issue.severity {
                Severity::Error => ("ERROR", egui::Color32::from_rgb(0xe5, 0x48, 0x48)),
                Severity::Warning => ("WARNING", egui::Color32::from_rgb(0xe6, 0xc2, 0x29)),
                Severity::Info => ("INFO", ui.visuals().text_color()),
            };
            let text = egui::RichText::new(format!("[{tag}] {}", issue.message)).color(colour);
            match &issue.requirement_id {
                Some(id) if s.requirements.iter().any(|r| &r.id == id) => {
                    if ui.selectable_label(false, text).clicked() {
                        self.select(id);
                    }
                }
                _ => {
                    ui.label(text);
                }
            }
        }
    }

    /// The window for a new project: folder (native dialog) and project ID.
    fn new_project_window(&mut self, ui: &mut egui::Ui) {
        let mut create = false;
        let mut close = false;
        let Some(form) = self.new_project.as_mut() else {
            return;
        };
        egui::Window::new("New project").show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                let shown = form
                    .dir
                    .as_ref()
                    .map_or("(none)".to_string(), |d| d.display().to_string());
                ui.label(format!("Folder: {shown}"));
                if ui.button("Choose folder…").clicked()
                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                {
                    form.dir = Some(dir);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Project ID (optional, e.g. BMS)");
                ui.text_edit_singleline(&mut form.project_id);
            });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(form.dir.is_some(), egui::Button::new("Create project"))
                    .clicked()
                {
                    create = true;
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if create && let Some(form) = self.new_project.clone() {
            let dir = form.dir.expect("enabled only with a folder");
            if self.create_project(&dir, &form.project_id) {
                self.new_project = None;
            }
        }
        if close {
            self.new_project = None;
        }
    }

    /// The settings window (LLR-0064).
    fn settings_window(&mut self, ui: &mut egui::Ui) {
        let mut save = false;
        let mut close = false;
        let Some(form) = self.settings.as_mut() else {
            return;
        };
        egui::Window::new("Settings").show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.label("Project ID");
                ui.text_edit_singleline(&mut form.project_id);
            });
            ui.label("Source directories (one per line)");
            let mut dirs = form.source_dirs.join("\n");
            if ui.text_edit_multiline(&mut dirs).changed() {
                form.source_dirs = dirs.lines().map(str::to_string).collect();
            }
            for (title, list, add) in [
                (
                    "Upstreams (ID, source path)",
                    &mut form.upstreams,
                    "Add upstream",
                ),
                (
                    "Downstreams (ID, bundle path)",
                    &mut form.downstreams,
                    "Add downstream",
                ),
            ] {
                ui.separator();
                ui.label(title);
                let mut remove = None;
                for (i, (id, path)) in list.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(id).desired_width(80.0));
                        ui.add(egui::TextEdit::singleline(path).desired_width(360.0));
                        if ui.button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    list.remove(i);
                }
                if ui.button(add).clicked() {
                    list.push((String::new(), String::new()));
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Save settings…").clicked() {
                    save = true;
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if save {
            self.save_settings();
        }
        if close {
            self.settings = None;
        }
    }

    /// The settings window for the colours (LLR-0059).
    fn colours_window(&mut self, ui: &mut egui::Ui) {
        if !self.show_colours {
            return;
        }
        let mut open = true;
        let mut changed: Option<(Fulfilment, [u8; 3])> = None;
        let mut reset = false;
        let mut editor = self.editor.clone();
        let mut editor_changed = false;
        egui::Window::new("Preferences")
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                for state in [
                    Fulfilment::Fulfilled,
                    Fulfilment::Partial,
                    Fulfilment::Missing,
                    Fulfilment::Retired,
                ] {
                    ui.horizontal(|ui| {
                        let mut rgb = *self.colours.slot(state);
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            changed = Some((state, rgb));
                        }
                        ui.label(colours::label(state));
                    });
                }
                if ui.button("Reset to defaults").clicked() {
                    reset = true;
                }
                ui.separator();
                ui.label("Editor command for code links ({file}, {line}); empty: system default");
                if ui.text_edit_singleline(&mut editor).lost_focus() {
                    editor_changed = true;
                }
            });
        if editor_changed {
            self.set_editor(&editor);
        }
        if let Some((state, rgb)) = changed {
            self.set_colour(state, rgb);
        }
        if reset {
            self.reset_colours();
        }
        self.show_colours = open;
    }

    /// Code references and verifying files of `id` as links (LLR-0065).
    // REQ: LLR-0065
    fn code_links(&mut self, ui: &mut egui::Ui, s: &Snapshot, id: &str) {
        let base = self.base.clone().unwrap_or_default();
        let shown = |f: &Path| f.strip_prefix(&base).unwrap_or(f).display().to_string();
        let refs = s.code_refs.get(id).cloned().unwrap_or_default();
        let tests = s.verified_in.get(id).cloned().unwrap_or_default();
        if refs.is_empty() && tests.is_empty() {
            return;
        }
        ui.separator();
        ui.strong("Code");
        for (file, line) in refs {
            if ui.link(format!("{}:{line}", shown(&file))).clicked() {
                self.open_location(&file, line);
            }
        }
        for file in tests {
            if ui.link(format!("verified in {}", shown(&file))).clicked() {
                self.open_location(&file, 1);
            }
        }
    }

    /// CI configuration and hook (no engine involved): `None` for other
    /// decisions (LLR-0067).
    // REQ: LLR-0067
    fn setup_action(&self, pending: &Pending, yes: bool) -> Option<Result<String, String>> {
        let base = self.base.as_deref()?;
        let run = |r: req_engine::Result<()>, done: String| -> Result<String, String> {
            r.map(|_| done).map_err(|e| e.to_string())
        };
        match pending {
            Pending::GenerateCi { .. } | Pending::InstallHook | Pending::RemoveHook if !yes => {
                Some(Ok("cancelled".into()))
            }
            Pending::GenerateCi { kind, file } => Some(run(
                req_view::setup::generate_ci_workflow(kind, base),
                format!("{} written", file.display()),
            )),
            Pending::InstallHook => Some(run(
                req_view::setup::install_hook_in(base, false),
                "pre-commit hook installed".into(),
            )),
            Pending::RemoveHook => Some(run(
                req_view::setup::uninstall_hook_in(base),
                "pre-commit hook removed".into(),
            )),
            _ => None,
        }
    }

    /// The audits of AI output (LLR-0067).
    // REQ: LLR-0067
    fn audits_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Audits");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Triviality").clicked() {
                self.run_audit(AuditRequest::Triviality);
            }
            if let Some(id) = self.selected.clone() {
                if ui.button(format!("Criteria of {id}")).clicked() {
                    self.run_audit(AuditRequest::Criteria(id.clone()));
                }
                if ui
                    .button(format!("Export audit context of {id}…"))
                    .clicked()
                    && let Some(file) = rfd::FileDialog::new()
                        .set_file_name(format!("{id}-audit.json"))
                        .save_file()
                {
                    self.run_audit(AuditRequest::ExportContext { id, file });
                }
            }
            if ui.button("Coverage report…").clicked()
                && let Some(f) = rfd::FileDialog::new()
                    .add_filter("llvm-cov JSON", &["json"])
                    .pick_file()
            {
                self.run_audit(AuditRequest::Coverage(f));
            }
            if ui.button("Mutation report…").clicked()
                && let Some(f) = rfd::FileDialog::new()
                    .add_filter("cargo mutants JSON", &["json"])
                    .pick_file()
            {
                self.run_audit(AuditRequest::Mutation(f));
            }
            if ui.button("Independence").clicked() {
                self.run_audit(AuditRequest::Independence);
            }
        });
        if self.selected.is_none() {
            ui.label("Select a requirement for its criteria and audit context.");
        }
        ui.separator();
        if let Some((title, json)) = &self.audit {
            ui.strong(title.as_str());
            ui.label(egui::RichText::new(json.as_str()).monospace());
        }
    }

    /// Import, AI suggestions, export and maintenance (LLR-0066).
    // REQ: LLR-0066
    fn data_view(&mut self, ui: &mut egui::Ui) {
        ui.heading("Import requirements");
        if ui.button("Import JSON or Markdown…").clicked()
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Requirements", &["json", "md"])
                .pick_file()
        {
            self.import_file(&file);
        }
        ui.separator();
        ui.heading("AI suggestions");
        if ui.button("Open suggestions…").clicked()
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
        {
            self.load_suggestions(&file);
        }
        let mut import = false;
        if let Some((_, items)) = self.suggestions.as_mut() {
            for (on, label) in items.iter_mut() {
                ui.checkbox(on, label.as_str());
            }
            if ui.button("Import selected…").clicked() {
                import = true;
            }
        }
        if import {
            self.import_selected();
        }
        ui.separator();
        ui.heading("Export");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("export format")
                .selected_text(self.export_format.clone())
                .show_ui(ui, |ui| {
                    for f in ["json", "markdown", "ai-context"] {
                        ui.selectable_value(&mut self.export_format, f.to_string(), f);
                    }
                });
            if ui.button("Export…").clicked() {
                let ext = if self.export_format == "markdown" {
                    "md"
                } else {
                    "json"
                };
                if let Some(file) = rfd::FileDialog::new()
                    .set_file_name(format!("requirements.{ext}"))
                    .save_file()
                {
                    let format = self.export_format.clone();
                    self.export_to(&format, &file);
                }
            }
        });
        ui.separator();
        ui.heading("Maintenance");
        ui.horizontal(|ui| {
            if ui.button("Migrate…").clicked() {
                self.migrate_preview();
            }
            if ui.button("Check provenance").clicked() {
                self.check_provenance();
            }
        });
        if let Some(list) = &self.provenance {
            if list.is_empty() {
                ui.label("All requirement files carry tool_version");
            }
            for l in list {
                ui.label(l);
            }
        }
        ui.separator();
        ui.heading("Setup");
        ui.horizontal(|ui| {
            if ui.button("GitHub Actions…").clicked() {
                self.generate_ci("github");
            }
            if ui.button("GitLab CI…").clicked() {
                self.generate_ci("gitlab");
            }
            if ui.button("Install pre-commit hook…").clicked() {
                self.hook(true);
            }
            if ui.button("Remove pre-commit hook…").clicked() {
                self.hook(false);
            }
        });
    }

    /// The search field and filters above the tree (LLR-0065).
    // REQ: LLR-0065
    fn filters(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        ui.horizontal(|ui| {
            ui.label("Search");
            ui.text_edit_singleline(&mut self.filter.text);
        });
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("filter kind")
                .selected_text(
                    self.filter
                        .kind
                        .clone()
                        .unwrap_or_else(|| "all kinds".into()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.kind, None, "all kinds");
                    for k in &s.kinds {
                        ui.selectable_value(&mut self.filter.kind, Some(k.clone()), k);
                    }
                });
            egui::ComboBox::from_id_salt("filter status")
                .selected_text(self.filter.status.map_or("all statuses", |st| st.as_str()))
                .show_ui(ui, |ui| {
                    use req_engine::RequirementStatus::*;
                    ui.selectable_value(&mut self.filter.status, None, "all statuses");
                    for st in [Draft, Approved, Deprecated, Rejected] {
                        ui.selectable_value(&mut self.filter.status, Some(st), st.as_str());
                    }
                });
            egui::ComboBox::from_id_salt("filter state")
                .selected_text(self.filter.state.map_or("all states", colours::label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.state, None, "all states");
                    for st in [
                        Fulfilment::Fulfilled,
                        Fulfilment::Partial,
                        Fulfilment::Missing,
                        Fulfilment::Retired,
                    ] {
                        ui.selectable_value(&mut self.filter.state, Some(st), colours::label(st));
                    }
                });
        });
        ui.separator();
    }

    /// Requirements nested under their local parents, top-level first in
    /// the order of the project's kinds.
    fn tree(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        self.visible = Self::visible_set(&self.filter, s);
        let ids: BTreeSet<&str> = s.requirements.iter().map(|r| r.id.as_str()).collect();
        let kind_rank = |r: &Requirement| {
            s.kinds
                .iter()
                .position(|k| r.id.starts_with(&format!("{k}-")))
                .unwrap_or(usize::MAX)
        };
        let mut roots: Vec<&Requirement> = s
            .requirements
            .iter()
            .filter(|r| !r.parents().iter().any(|p| ids.contains(p)))
            .collect();
        roots.sort_by(|a, b| kind_rank(a).cmp(&kind_rank(b)).then(a.id.cmp(&b.id)));
        for root in roots {
            self.tree_node(ui, s, root, &mut Vec::new());
        }
    }

    fn tree_node<'a>(
        &mut self,
        ui: &mut egui::Ui,
        s: &'a Snapshot,
        req: &'a Requirement,
        path: &mut Vec<&'a str>,
    ) {
        if self.visible.as_ref().is_some_and(|v| !v.contains(&req.id)) {
            return;
        }
        let mut text = format!("{} {} [{}]", req.id, req.title, req.status.as_str());
        if s.gaps.suspect.contains(&req.id) {
            text.push_str(" (suspect)");
        }
        let mut label = egui::RichText::new(&text);
        if let Some((state, colour)) = self.state_of(s, &req.id) {
            text.push_str(&format!(" · {}", colours::label(state)));
            label = egui::RichText::new(text).color(colour);
        }
        let mut children: Vec<&Requirement> = s
            .requirements
            .iter()
            .filter(|c| c.parents().contains(&req.id.as_str()) && !path.contains(&c.id.as_str()))
            .collect();
        children.sort_by(|a, b| a.id.cmp(&b.id));
        let selected = self.selected.as_deref() == Some(req.id.as_str());
        if children.is_empty() {
            if ui.selectable_label(selected, label).clicked() {
                self.select(&req.id);
            }
            return;
        }
        let id = ui.make_persistent_id(("tree", &req.id, path.len()));
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, |ui| {
                if ui.selectable_label(selected, label).clicked() {
                    self.select(&req.id);
                }
            })
            .body(|ui| {
                path.push(&req.id);
                for child in children {
                    self.tree_node(ui, s, child, path);
                }
                path.pop();
            });
    }

    /// One requirement: fields, rendered text and the engine's trace.
    fn detail(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(req) = s.requirements.iter().find(|r| r.id == id) else {
            ui.label(format!("{id} no longer exists"));
            return;
        };
        if self.edit.as_ref().is_some_and(|f| f.opened.id == id) {
            self.edit_form(ui, s);
            return;
        }
        ui.horizontal(|ui| {
            ui.heading(format!("{} {}", req.id, req.title));
            if self.can_edit(&id) && ui.button("Edit").clicked() {
                self.begin_edit(&id);
            }
            if self.can_edit(&id) && ui.button("Remove…").clicked() {
                self.pending = Some(Pending::Remove {
                    id: id.clone(),
                    draft: req.status == req_engine::RequirementStatus::Draft,
                });
            }
        });
        egui::Grid::new("fields").num_columns(2).show(ui, |ui| {
            ui.label("Status");
            ui.label(req.status.as_str());
            ui.end_row();
            ui.label("Parents");
            ui.label(req.parents().join(", "));
            ui.end_row();
            if let Some(f) = s.fulfilment.get(&req.id) {
                ui.label("Fulfilment");
                let mut text = colours::label(f.state).to_string();
                if !f.reasons.is_empty() {
                    text.push_str(&format!(": {}", f.reasons.join("; ")));
                }
                ui.colored_label(self.colours.of(f.state), text);
                ui.end_row();
            }
            if s.gaps.suspect.contains(&req.id) {
                ui.label("Suspect");
                ui.colored_label(
                    egui::Color32::YELLOW,
                    "a parent changed since the link was confirmed",
                );
                ui.end_row();
            }
            let mut attributes: Vec<(&String, &String)> = req.attributes.iter().collect();
            attributes.sort();
            for (k, v) in attributes {
                ui.label(k);
                ui.label(v);
                ui.end_row();
            }
        });
        ui.separator();
        CommonMarkViewer::new().show(ui, &mut self.markdown, &req.text);
        ui.separator();
        self.code_links(ui, s, &id);
        ui.separator();
        ui.strong("Impact");
        let impact = self
            .impact
            .as_ref()
            .filter(|r| r.requirement_id == id)
            .map(|r| (r.affected_requirements.clone(), r.affected_tests.clone()));
        match impact {
            Some((affected, tests)) => {
                // The requirement itself is not listed; paths relative to
                // the project.
                let affected: Vec<String> = affected.into_iter().filter(|a| *a != id).collect();
                if affected.is_empty() {
                    ui.label("No other requirement is affected");
                }
                for a in affected {
                    if ui.link(format!("affects {a}")).clicked() {
                        self.select(&a);
                    }
                }
                let base = self.base.clone().unwrap_or_default();
                for t in tests {
                    let shown = Path::new(&t)
                        .strip_prefix(&base)
                        .map_or(t.clone(), |p| p.display().to_string());
                    ui.label(format!("test {shown}"));
                }
            }
            None => {
                ui.label("…");
            }
        }
        ui.separator();
        self.history_section(ui, &id);
        ui.separator();
        ui.strong("Trace");
        match &self.trace {
            Some((tid, text)) if *tid == id => {
                ui.label(egui::RichText::new(text).monospace());
            }
            _ => {
                ui.label("…");
            }
        }
    }
}

impl ReqGuiApp {
    /// The Git history of the selected requirement; an entry opens its diff
    /// (LLR-0068).
    // REQ: LLR-0068
    fn history_section(&mut self, ui: &mut egui::Ui, id: &str) {
        ui.strong("History");
        let Some((hid, entries)) = &self.history else {
            ui.label("…");
            return;
        };
        if hid != id {
            ui.label("…");
            return;
        }
        let Some(entries) = entries else {
            ui.label("No history: not a Git repository or Git is not installed");
            return;
        };
        if entries.is_empty() {
            ui.label("Not committed yet");
        }
        let mut open = self.history_open;
        for (i, e) in entries.iter().enumerate() {
            let label = match &e.commit {
                None => "Working copy".to_string(),
                Some(c) => format!(
                    "{} {} {}: {}",
                    &c[..c.len().min(8)],
                    e.date,
                    e.author,
                    e.subject
                ),
            };
            if ui.selectable_label(open == Some(i), label).clicked() {
                open = if open == Some(i) { None } else { Some(i) };
            }
            if open == Some(i) {
                ui.indent(("history", i), |ui| {
                    if e.change.fields.is_empty() && e.change.text.is_empty() {
                        ui.label("No change to title, status, parents or text");
                    }
                    show_diff(ui, &e.change);
                });
            }
        }
        self.history_open = open;
    }
}

/// Coverage and gaps as the engine reports them.
// REQ: LLR-0054
fn dashboard(ui: &mut egui::Ui, s: &Snapshot, colours: &Colours) {
    ui.heading("Fulfilment");
    ui.horizontal(|ui| {
        for state in [
            Fulfilment::Fulfilled,
            Fulfilment::Partial,
            Fulfilment::Missing,
            Fulfilment::Retired,
        ] {
            let n = s.fulfilment.values().filter(|f| f.state == state).count();
            ui.colored_label(colours.of(state), format!("{}: {n}", colours::label(state)));
        }
    });
    ui.separator();
    let c = &s.coverage;
    ui.heading("Coverage");
    egui::Grid::new("coverage").num_columns(2).show(ui, |ui| {
        for (name, value) in [
            ("Refined", format!("{} / {}", c.hlr_with_llr, c.hlr_total)),
            (
                "Implemented",
                format!("{} / {}", c.llr_implemented, c.llr_total),
            ),
            ("Tested", format!("{} / {}", c.llr_tested, c.llr_total)),
        ] {
            ui.label(name);
            ui.label(value);
            ui.end_row();
        }
    });
    let errors = s
        .issues
        .iter()
        .filter(|i| i.severity == req_engine::trace::Severity::Error)
        .count();
    ui.label(format!(
        "Check: {errors} errors, {} warnings",
        s.issues.len() - errors
    ));
    ui.separator();
    ui.heading("Gaps");
    let g = &s.gaps;
    for (title, list) in [
        ("Suspect links", &g.suspect),
        ("Without children", &g.hlr_without_llr),
        ("Without code", &g.llr_without_code),
        ("Without tests", &s.without_tests),
        ("Unconfirmed links", &g.unconfirmed),
        ("Tags on undefined requirements", &g.code_refs_undefined),
    ] {
        if list.is_empty() {
            continue;
        }
        ui.strong(format!("{title} ({})", list.len()));
        for id in list {
            ui.label(format!("  {id}"));
        }
    }
    if g.is_empty() && s.without_tests.is_empty() {
        ui.label("No gaps");
    }
}

impl eframe::App for ReqGuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

/// A requirement change as a diff (from `req_view`): field lines, then the
/// text hunks; removed red, added green, changed words underlined.
// REQ: LLR-0055
fn show_diff(ui: &mut egui::Ui, d: &req_view::RequirementChangeDiff) {
    let red = egui::Color32::from_rgb(0xe5, 0x48, 0x48);
    let green = egui::Color32::from_rgb(0x4c, 0xaf, 0x50);
    for f in &d.fields {
        let text = match f.field.as_str() {
            "parents" if f.old.is_empty() => format!("parents: + {}", f.new),
            "parents" if f.new.is_empty() => format!("parents: - {}", f.old),
            "parents" => format!("parents: - {} + {}", f.old, f.new),
            _ => format!("{}: {} → {}", f.field, f.old, f.new),
        };
        ui.label(egui::RichText::new(text).monospace());
    }
    for hunk in &d.text {
        ui.label(egui::RichText::new("@@").monospace().weak());
        for line in hunk {
            let (sign, colour) = match line.kind {
                req_view::LineKind::Context => (" ", None),
                req_view::LineKind::Removed => ("-", Some(red)),
                req_view::LineKind::Added => ("+", Some(green)),
            };
            let mut job = egui::text::LayoutJob::default();
            let style = |changed: bool| {
                let mut f = egui::TextFormat {
                    font_id: egui::FontId::monospace(13.0),
                    color: colour.unwrap_or(ui.visuals().text_color()),
                    ..Default::default()
                };
                if changed {
                    f.underline = egui::Stroke::new(1.0, f.color);
                }
                f
            };
            job.append(sign, 0.0, style(false));
            for (changed, text) in &line.segments {
                job.append(text, 0.0, style(*changed));
            }
            ui.label(job);
        }
    }
}

/// The message for a folder that is no req project (LLR-0054).
fn not_a_project(dir: &Path) -> String {
    format!(
        "{} is not a req project (no .req/ folder; run `req init` there)",
        dir.display()
    )
}
