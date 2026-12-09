//! The window: requirement tree, detail with trace, and dashboard
//! (LLR-0054). Everything shown comes from the latest [`Snapshot`] or a
//! trace the engine produced; this module only lays it out.

use crate::worker::{Command, Event, Snapshot, Worker};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use req_engine::Requirement;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Dashboard,
    Requirement,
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
}

impl ReqGuiApp {
    /// Open the project at `base`. With an egui context the window repaints
    /// as soon as the worker has news.
    // REQ: LLR-0054
    pub fn new(base: &Path, ctx: Option<egui::Context>) -> Self {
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
        }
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
                Event::Error(e) => self.error = Some(e),
            }
        }
    }

    /// Draw the whole window into `ui`.
    // REQ: LLR-0054
    pub fn show(&mut self, ui: &mut egui::Ui) {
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
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::RED, e);
                }
            });
        });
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
                View::Dashboard => dashboard(ui, &snapshot),
                View::Requirement => self.detail(ui, &snapshot),
            });
        });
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
        let mut label = format!("{} {} [{}]", req.id, req.title, req.status.as_str());
        if s.gaps.suspect.contains(&req.id) {
            label.push_str(" (suspect)");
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
fn dashboard(ui: &mut egui::Ui, s: &Snapshot) {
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
