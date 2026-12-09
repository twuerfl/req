//! Tests for `req-gui` project setup, settings, check report and removal
//! (LLR-0064, TST-0068).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::config::Config;
use req_engine::{ReqEngine, RequirementStatus, RequirementType, Severity};
use req_gui::ReqGuiApp;
use req_gui::app::Pending;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn harness(app: ReqGuiApp) -> Harness<'static, ReqGuiApp> {
    Harness::builder()
        .with_size([1200.0, 900.0])
        .build_ui_state(|ui, app: &mut ReqGuiApp| app.show(ui), app)
}

fn wait_until(h: &mut Harness<'static, ReqGuiApp>, done: impl Fn(&ReqGuiApp) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: {:?} {:?}",
            h.state().info(),
            h.state().error()
        );
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

/// A project with HLR-0001 (approved), LLR-0001 (approved, no code) and
/// LLR-0002 (draft).
fn project(tmp: &TempDir) -> std::path::PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(&base).unwrap();
    ReqEngine::init(&base, Some("p")).unwrap();
    let e = ReqEngine::open(&base).unwrap();
    e.create_requirement(
        RequirementType::Hlr,
        "Top",
        None,
        RequirementStatus::Approved,
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Llr,
        "Ramp",
        Some("HLR-0001"),
        RequirementStatus::Approved,
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Llr,
        "Draft",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    )
    .unwrap();
    base
}

fn open(base: &Path) -> Harness<'static, ReqGuiApp> {
    let mut h = harness(ReqGuiApp::with_colours_path(base, None, None));
    wait_until(&mut h, |app| app.snapshot().is_some());
    h
}

/// TC-0068-01 — a new project is created and opened; an existing one is
/// refused.
// VERIFIES: LLR-0064
#[test]
fn new_project() {
    let tmp = TempDir::new().unwrap();
    let mut h = harness(ReqGuiApp::start(None, None, None));
    h.run_steps(2);
    assert!(h.query_all_by_label("New project…").count() >= 1);
    let dir = tmp.path().join("bms");
    assert!(h.state_mut().create_project(&dir, "BMS"));
    wait_until(&mut h, |app| app.snapshot().is_some());
    assert!(dir.join(".req/config.toml").is_file());
    assert_eq!(
        Config::load(&Config::config_path(&dir))
            .unwrap()
            .project_id
            .as_deref(),
        Some("BMS")
    );
    assert_eq!(
        h.state().project(),
        Some(fs::canonicalize(&dir).unwrap().as_path())
    );
    assert!(!h.state_mut().create_project(&dir, "X"));
    assert!(
        h.state()
            .error()
            .unwrap()
            .contains("already is a req project")
    );
}

/// TC-0068-02 — settings are listed in a dialog, cancel writes nothing, an
/// invalid project ID is refused.
// VERIFIES: LLR-0064
#[test]
fn settings_need_the_dialog_and_are_validated() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let config_path = Config::config_path(&base);
    let before = fs::read_to_string(&config_path).unwrap();
    let mut h = open(&base);

    h.state_mut().open_settings();
    {
        let s = h.state_mut().settings_mut().unwrap();
        s.project_id = "bad id!".into();
    }
    h.state_mut().save_settings();
    assert!(h.state().error().unwrap().contains("settings not saved"));
    assert!(h.state().pending().is_none());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);

    {
        let s = h.state_mut().settings_mut().unwrap();
        s.project_id = "BMS".into();
        s.source_dirs.push("lib".into());
        s.upstreams.push(("SYS".into(), "../sys".into()));
    }
    h.run_steps(2);
    h.get_by_label("Save settings…").click();
    h.run_steps(2);
    let Some(Pending::SaveSettings { changes, .. }) = h.state().pending().cloned() else {
        panic!(
            "expected the settings dialog, got {:?}",
            h.state().pending()
        );
    };
    assert!(
        changes.contains(&"source directory + lib".to_string()),
        "{changes:?}"
    );
    assert!(
        changes.contains(&"upstream + SYS (../sys)".to_string()),
        "{changes:?}"
    );
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        before,
        "cancel writes nothing"
    );

    h.get_by_label("Save settings…").click();
    h.run_steps(2);
    h.get_by_label("Save settings").click();
    wait_until(&mut h, |app| app.info() == Some("settings saved"));
    let c = Config::load(&config_path).unwrap();
    assert_eq!(c.project_id.as_deref(), Some("BMS"));
    assert!(c.source_dirs.contains(&"lib".to_string()));
    assert_eq!(c.upstream[0].id, "SYS");
}

/// TC-0068-03 — the check report shows every message of `req check`; a
/// message opens its requirement.
// VERIFIES: LLR-0064
#[test]
fn check_report_lists_and_opens() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = open(&base);
    h.state_mut().show_check();
    h.run_steps(2);
    let issues = ReqEngine::open(&base).unwrap().validate().unwrap();
    assert!(!issues.is_empty());
    for i in &issues {
        let tag = match i.severity {
            Severity::Error => "ERROR",
            Severity::Warning => "WARNING",
            Severity::Info => "INFO",
        };
        h.get_by_label(&format!("[{tag}] {}", i.message));
    }
    h.get_by_label("[WARNING] LLR 'LLR-0001' is not implemented in code")
        .click();
    h.run_steps(3);
    h.get_by_label("LLR-0001 Ramp");
    h.get_by_label("Remove…");
}

/// TC-0068-04 — removing needs the dialog; an approved one is named as a
/// decision.
// VERIFIES: LLR-0064
#[test]
fn removing_needs_the_dialog() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let draft = base.join("requirements/llr/LLR-0002.md");
    let mut h = open(&base);

    h.state_mut().select("LLR-0002");
    h.run_steps(3);
    h.get_by_label("Remove…").click();
    h.run_steps(2);
    h.get_by_label("Remove the draft LLR-0002?");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(draft.exists(), "cancel keeps it");
    h.get_by_label("Remove…").click();
    h.run_steps(2);
    h.get_by_label("Remove").click();
    wait_until(&mut h, |app| {
        app.info()
            .is_some_and(|i| i.starts_with("LLR-0002 removed"))
    });
    assert!(!draft.exists());

    h.state_mut().select("LLR-0001");
    h.run_steps(3);
    h.get_by_label("Remove…").click();
    h.run_steps(2);
    h.get_by_label("LLR-0001 is not a draft: removing it is a decision. Remove LLR-0001?");
    h.get_by_label("Cancel").click();
}
