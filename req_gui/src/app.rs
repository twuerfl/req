//! The window: requirement tree, detail with trace, and dashboard
//! (LLR-0054). Everything shown comes from the latest [`Snapshot`] or a
//! trace the engine produced; this module only lays it out.

use crate::colours::{self, Colours};
use crate::worker::{Command, DecisionReport, Event, Snapshot, Worker};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use req_engine::{Fulfilment, Requirement};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Dashboard,
    Requirement,
    Review,
}

/// A decision waiting for the person's confirmation in a dialog (LLR-0055).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pending {
    Confirm { child: String },
    Accept { name: String, stale: bool },
    Reject { name: String },
}

/// The `req-gui` application state.
pub struct ReqGuiApp {
    base: PathBuf,
    worker: Worker,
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
        let colours = colours_path
            .as_deref()
            .map(Colours::load)
            .unwrap_or_default();
        let base = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
        let worker = Worker::spawn(&base, move || {
            if let Some(ctx) = &ctx {
                ctx.request_repaint();
            }
        });
        Self {
            base,
            worker,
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

    /// Show the review view.
    pub fn show_review(&mut self) {
        self.view = View::Review;
    }

    /// Ask the worker for the decisions against `reference`.
    pub fn compare_with(&mut self, reference: &str) {
        self.reference = reference.to_string();
        self.worker.send(Command::Decisions(reference.to_string()));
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
        self.worker.send(Command::Trace(id.to_string()));
    }

    /// Take the worker's events into the state.
    fn poll(&mut self) {
        for event in self.worker.poll() {
            match event {
                Event::Snapshot(s) => {
                    self.snapshot = Some(s);
                    self.error = None;
                    // The selected requirement may have changed: new trace.
                    if let Some(id) = &self.selected {
                        self.worker.send(Command::Trace(id.clone()));
                    }
                }
                Event::Trace(id, text) => self.trace = Some((id, text)),
                Event::Done(message) => {
                    self.info = Some(message);
                    self.error = None;
                }
                Event::Decisions(r) => self.report = Some(*r),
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
                ui.label(self.base.display().to_string());
                ui.separator();
                ui.selectable_value(&mut self.view, View::Dashboard, "Dashboard");
                if self.selected.is_some() {
                    ui.selectable_value(&mut self.view, View::Requirement, "Requirement");
                }
                ui.selectable_value(&mut self.view, View::Review, "Review");
                if ui.button("Colours").clicked() {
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
        let Some(snapshot) = self.snapshot.clone() else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label("Scanning…");
            });
            return;
        };
        egui::Panel::left("tree")
            .default_size(320.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.tree(ui, &snapshot));
            });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.view {
                View::Dashboard => dashboard(ui, &snapshot, &self.colours),
                View::Requirement => self.detail(ui, &snapshot),
                View::Review => self.review(ui, &snapshot),
            });
        });
        self.dialog(ui);
    }

    /// Suspect links, proposals and the decision report (LLR-0055).
    // REQ: LLR-0055
    fn review(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        ui.heading(format!("Suspect links ({})", s.suspect_links.len()));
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
            if yes {
                self.worker.send(match pending {
                    Pending::Confirm { child } => Command::Confirm(child),
                    Pending::Accept { name, stale } => Command::Accept(name, stale),
                    Pending::Reject { name } => Command::Reject(name),
                });
            }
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
        egui::Window::new("Colours")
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
            });
        if let Some((state, rgb)) = changed {
            self.set_colour(state, rgb);
        }
        if reset {
            self.reset_colours();
        }
        self.show_colours = open;
    }

    /// Requirements nested under their local parents, top-level first in
    /// the order of the project's kinds.
    fn tree(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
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
        ui.heading(format!("{} {}", req.id, req.title));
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
