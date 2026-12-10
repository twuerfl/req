//! Tests for `req-gui` search, impact, bulk confirmation and code links
//! (LLR-0065, TST-0069).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::{Fulfilment, ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
use req_gui::app::Pending;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// HLR-0001 "Top" with LLR-0001 "Ramp" (approved, implemented in
/// src/a.rs) and LLR-0002 "Release" (draft); HLR-0002 "Other".
fn project(tmp: &TempDir) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(base.join("src")).unwrap();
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
        "Release",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Hlr,
        "Other",
        None,
        RequirementStatus::Approved,
    )
    .unwrap();
    fs::write(
        base.join("src/a.rs"),
        "// REQ\u{3a} LLR-0001\nfn a() {\n    let x = 1;\n}\n",
    )
    .unwrap();
    base
}

fn harness(base: &Path, settings: Option<PathBuf>) -> Harness<'static, ReqGuiApp> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .build_ui_state(
            |ui, app: &mut ReqGuiApp| app.show(ui),
            ReqGuiApp::with_colours_path(base, None, settings),
        );
    wait_until(&mut h, |app| app.snapshot().is_some());
    h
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

/// TC-0069-01 — search and filters narrow the tree; parents stay visible.
// VERIFIES: LLR-0065
#[test]
fn search_and_filters() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base, None);
    assert_eq!(h.state().visible_ids().len(), 4);

    h.state_mut().filter_mut().text = "release".into();
    h.run_steps(2);
    assert_eq!(h.state().visible_ids(), ["HLR-0001", "LLR-0002"]);
    h.get_by_label_contains("LLR-0002 Release");
    assert!(h.query_by_label_contains("LLR-0001 Ramp").is_none());
    assert!(h.query_by_label_contains("HLR-0002 Other").is_none());

    h.state_mut().filter_mut().text.clear();
    h.state_mut().filter_mut().status = Some(RequirementStatus::Draft);
    assert_eq!(h.state().visible_ids(), ["HLR-0001", "LLR-0002"]);
    h.state_mut().filter_mut().status = None;
    h.state_mut().filter_mut().kind = Some("HLR".into());
    h.state_mut().filter_mut().state = Some(Fulfilment::Missing);
    assert_eq!(h.state().visible_ids(), ["HLR-0002"]);
}

/// TC-0069-02 — the detail view shows the impact of `req impact`.
// VERIFIES: LLR-0065
#[test]
fn impact_in_the_detail_view() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base, None);
    h.state_mut().select("HLR-0001");
    wait_until(&mut h, |app| app.impact().is_some());
    let engine = ReqEngine::open(&base).unwrap().impact("HLR-0001").unwrap();
    assert_eq!(
        h.state().impact().unwrap().affected_requirements,
        engine.affected_requirements
    );
    for a in &engine.affected_requirements {
        if a == "HLR-0001" {
            assert!(
                h.query_by_label("affects HLR-0001").is_none(),
                "itself is not listed"
            );
        } else {
            h.get_by_label(&format!("affects {a}"));
        }
    }
}

/// TC-0069-03 — Confirm all lists the requirements; cancel keeps them
/// suspect.
// VERIFIES: LLR-0065
#[test]
fn confirm_all_needs_the_dialog() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let t = fs::read_to_string(&hlr).unwrap();
    fs::write(&hlr, t.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
    let mut h = harness(&base, None);
    h.state_mut().show_review();
    h.run_steps(2);
    h.get_by_label("Confirm all…").click();
    h.run_steps(2);
    assert_eq!(
        h.state().pending(),
        Some(&Pending::ConfirmAll {
            ids: vec!["LLR-0001".into(), "LLR-0002".into()]
        })
    );
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(
        ReqEngine::open(&base)
            .unwrap()
            .gaps()
            .unwrap()
            .suspect
            .len(),
        2
    );
    h.get_by_label("Confirm all…").click();
    h.run_steps(2);
    h.get_by_label("Confirm all").click();
    wait_until(&mut h, |app| {
        app.info().is_some_and(|i| i.starts_with("confirmed"))
    });
    let e = ReqEngine::open(&base).unwrap();
    e.scan(None, false).unwrap();
    assert!(e.gaps().unwrap().suspect.is_empty());
}

/// TC-0069-04 — a code reference opens in the configured editor command at
/// its line.
// VERIFIES: LLR-0065
#[cfg(unix)]
#[test]
fn code_links_run_the_editor_command() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let out = tmp.path().join("called.txt");
    let script = tmp.path().join("editor.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\necho \"$1 $2\" > {}\n", out.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let settings = tmp.path().join("settings/colours.json");
    let mut h = harness(&base, Some(settings.clone()));
    h.state_mut()
        .set_editor(&format!("{} {{file}} {{line}}", script.display()));
    h.state_mut().select("LLR-0001");
    h.run_steps(3);
    h.get_by_label("src/a.rs:2").click();
    h.run_steps(2);
    let start = Instant::now();
    while !out.exists() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let called = fs::read_to_string(&out).unwrap();
    assert!(called.trim().ends_with("src/a.rs 2"), "{called}");
    // The command is kept per user.
    let again = ReqGuiApp::start(Some(&base), None, Some(settings));
    drop(again);
    assert!(
        fs::read_to_string(tmp.path().join("settings/editor"))
            .unwrap()
            .contains("editor.sh")
    );
}
