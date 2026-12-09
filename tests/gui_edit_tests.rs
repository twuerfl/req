//! Tests for `req-gui` stage 3, editing (LLR-0056, TST-0060).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
use req_gui::app::Pending;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// HLR-0001, HLR-0002 (approved), LLR-0001 (draft) below HLR-0001.
fn project(tmp: &TempDir) -> PathBuf {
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
        RequirementType::Hlr,
        "Other",
        None,
        RequirementStatus::Approved,
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Llr,
        "Ramp",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    )
    .unwrap();
    base
}

fn harness(base: &Path) -> Harness<'static, ReqGuiApp> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .build_ui_state(
            |ui, app: &mut ReqGuiApp| app.show(ui),
            ReqGuiApp::with_colours_path(base, None, None),
        );
    wait_until(&mut h, |app| app.snapshot().is_some());
    h
}

fn wait_until(h: &mut Harness<'static, ReqGuiApp>, done: impl Fn(&ReqGuiApp) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: info={:?} pending={:?} title={:?}",
            h.state().info(),
            h.state().pending(),
            h.state().edit_mut_ref_title()
        );
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

fn file(base: &Path, rel: &str) -> String {
    fs::read_to_string(base.join("requirements").join(rel)).unwrap()
}

/// TC-0060-01 — title, text and parents reach the file through
/// `update_requirement`.
// VERIFIES: LLR-0056
#[test]
fn edits_reach_the_file() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    assert!(h.state_mut().begin_edit("LLR-0001"));
    h.run_steps(2);
    h.get_by_label("Edit LLR-0001");
    {
        let form = h.state_mut().edit_mut().unwrap();
        form.title = "Ramp v2".into();
        form.text = "## Description\n\nThe ramp takes 150 ms.".into();
        form.parents = "HLR-0001, HLR-0002".into();
    }
    h.run_steps(2);
    h.get_by_label("Save").click();
    wait_until(&mut h, |app| app.info() == Some("LLR-0001 saved"));
    let text = file(&base, "llr/LLR-0001.md");
    assert!(text.contains("title: \"Ramp v2\""), "{text}");
    assert!(text.contains("The ramp takes 150 ms."), "{text}");
    assert!(text.contains("parent: [HLR-0001, HLR-0002]"), "{text}");
    assert!(
        text.contains("HLR-0002: "),
        "the new parent got a hash: {text}"
    );
    assert!(text.contains(&format!("tool_version: {}", env!("CARGO_PKG_VERSION"))));
}

/// TC-0060-02 — a status change needs the dialog; cancel changes nothing.
// VERIFIES: LLR-0056
#[test]
fn status_change_needs_the_dialog() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    let before = file(&base, "llr/LLR-0001.md");
    h.state_mut().begin_edit("LLR-0001");
    h.state_mut().edit_mut().unwrap().status = RequirementStatus::Approved;
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert_eq!(
        h.state().pending(),
        Some(&Pending::SaveStatus {
            id: "LLR-0001".into(),
            from: "draft".into(),
            to: "approved".into()
        })
    );
    h.get_by_label("Change the status of LLR-0001 from draft to approved?");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        file(&base, "llr/LLR-0001.md"),
        before,
        "cancel changes nothing"
    );

    h.get_by_label("Save").click();
    h.run_steps(2);
    h.get_by_label("Change status").click();
    wait_until(&mut h, |app| app.info() == Some("LLR-0001 saved"));
    assert!(file(&base, "llr/LLR-0001.md").contains("status: approved"));
}

/// TC-0060-03 — upstream requirements cannot be edited; a file changed on
/// disk is not overwritten; new requirements start as drafts.
// VERIFIES: LLR-0056
#[test]
fn read_only_conflicts_and_new_drafts() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    assert!(
        !h.state_mut().begin_edit("SYS:HLR-0001"),
        "upstream is read-only"
    );
    assert!(!h.state().can_edit("SYS:HLR-0001"));

    // Someone changes the file while the form is open.
    h.state_mut().begin_edit("LLR-0001");
    h.state_mut().edit_mut().unwrap().title = "Mine".into();
    let path = base.join("requirements/llr/LLR-0001.md");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("title: \"Ramp\"", "title: \"Theirs\"")).unwrap();
    h.state_mut().save_edit();
    wait_until(&mut h, |app| {
        app.snapshot()
            .is_some_and(|s| s.requirements.iter().any(|r| r.title == "Theirs"))
            && app.edit_mut_ref_title().is_some_and(|t| t == "Theirs")
    });
    assert!(
        file(&base, "llr/LLR-0001.md").contains("title: \"Theirs\""),
        "not overwritten"
    );
    h.get_by_label_contains("changed on disk since it was opened");

    // A new requirement is a draft.
    h.state_mut().begin_new();
    {
        let form = h.state_mut().new_mut().unwrap();
        form.kind = "LLR".into();
        form.title = "Release".into();
        form.parent = "HLR-0002".into();
    }
    h.run_steps(2);
    h.get_by_label("Create").click();
    wait_until(&mut h, |app| {
        app.info() == Some("LLR-0002 created as draft")
    });
    let created = file(&base, "llr/LLR-0002.md");
    assert!(
        created.contains("status: draft") && created.contains("parent: HLR-0002"),
        "{created}"
    );
}
