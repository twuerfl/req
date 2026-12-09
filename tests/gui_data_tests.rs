//! Tests for `req-gui` import, AI suggestions, export and maintenance
//! (LLR-0066, TST-0070).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
use req_gui::app::Pending;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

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
    h.state_mut().show_data();
    h.run_steps(2);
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

/// TC-0070-01 — import previews new and changed requirements; cancel
/// writes nothing.
// VERIFIES: LLR-0066
#[test]
fn import_with_preview() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let file = tmp.path().join("in.json");
    fs::write(
        &file,
        r#"[{"id":"HLR-0001","type":"hlr","title":"Top v2","status":"approved","text":""},
            {"id":"HLR-0005","type":"hlr","title":"New","status":"draft","text":""}]"#,
    )
    .unwrap();
    let mut h = harness(&base);
    h.state_mut().import_file(&file);
    wait_until(&mut h, |app| {
        matches!(app.pending(), Some(Pending::Import { .. }))
    });
    h.get_by_label(&format!(
        "Import {}? New: HLR-0005. Changed: HLR-0001.",
        file.display()
    ));
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!base.join("requirements/hlr/HLR-0005.md").exists());
    h.state_mut().import_file(&file);
    wait_until(&mut h, |app| {
        matches!(app.pending(), Some(Pending::Import { .. }))
    });
    h.get_by_label("Import").click();
    wait_until(&mut h, |app| {
        app.info()
            .is_some_and(|i| i.starts_with("imported 2 requirements"))
    });
    assert!(base.join("requirements/hlr/HLR-0005.md").exists());
}

/// TC-0070-02 — only the selected AI suggestion is imported, as draft.
// VERIFIES: LLR-0066
#[test]
fn selected_ai_suggestions() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let file = tmp.path().join("ai.json");
    fs::write(
        &file,
        r#"{"suggestions":[{"type":"llr","title":"Alpha","text":"","parent":"HLR-0001"},
                           {"type":"llr","title":"Beta","text":"","parent":"HLR-0001"}]}"#,
    )
    .unwrap();
    let mut h = harness(&base);
    h.state_mut().load_suggestions(&file);
    wait_until(&mut h, |app| app.has_suggestions());
    h.state_mut().suggestions_mut().unwrap()[1].0 = false;
    h.run_steps(2);
    h.get_by_label("Import selected…").click();
    h.run_steps(2);
    h.get_by_label("Import these suggestions as drafts?\nLLR \"Alpha\" below HLR-0001");
    h.get_by_label("Import suggestions").click();
    wait_until(&mut h, |app| {
        app.info()
            .is_some_and(|i| i.starts_with("imported 1 suggestion"))
    });
    let e = ReqEngine::open(&base).unwrap();
    e.scan(None, false).unwrap();
    let titles: Vec<(String, RequirementStatus)> = e
        .list_requirements(None)
        .unwrap()
        .into_iter()
        .map(|r| (r.title, r.status))
        .collect();
    assert!(
        titles.contains(&("Alpha".to_string(), RequirementStatus::Draft)),
        "{titles:?}"
    );
    assert!(!titles.iter().any(|(t, _)| t == "Beta"));
}

/// TC-0070-03 — exports equal `req export`.
// VERIFIES: LLR-0066
#[test]
fn exports_equal_the_cli() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    for format in ["json", "markdown"] {
        let out = tmp.path().join(format!("out.{format}"));
        h.state_mut().export_to(format, &out);
        wait_until(&mut h, |app| {
            app.info()
                .is_some_and(|i| i.starts_with(&format!("exported {format}")))
        });
        let expected = ReqEngine::open(&base)
            .unwrap()
            .export(format, None)
            .unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), expected, "{format}");
    }
}

/// TC-0070-04 — migrate lists the file and rewrites only after the dialog;
/// the provenance list equals the engine's.
// VERIFIES: LLR-0066
#[test]
fn migrate_and_provenance() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    // A hand-written file: no tool_version, fields in another order.
    let file = base.join("requirements/hlr/HLR-0002.md");
    fs::write(
        &file,
        "---\nstatus: draft\ntitle: \"Hand\"\ntype: hlr\nid: HLR-0002\n---\n\nText.\n",
    )
    .unwrap();
    let before = fs::read_to_string(&file).unwrap();
    let mut h = harness(&base);

    h.state_mut().check_provenance();
    wait_until(&mut h, |app| app.provenance().is_some());
    let engine: Vec<String> = ReqEngine::open(&base)
        .unwrap()
        .check_provenance()
        .unwrap()
        .iter()
        .map(|p| format!("{}: {} ({})", p.req_id, p.reason, p.file))
        .collect();
    assert_eq!(h.state().provenance().unwrap(), engine.as_slice());
    assert!(
        engine.iter().any(|l| l.starts_with("HLR-0002")),
        "{engine:?}"
    );

    h.state_mut().migrate_preview();
    wait_until(&mut h, |app| {
        matches!(app.pending(), Some(Pending::Migrate { .. }))
    });
    let Some(Pending::Migrate { files }) = h.state().pending().cloned() else {
        unreachable!()
    };
    assert!(
        files.iter().any(|f| f.ends_with("HLR-0002.md")),
        "{files:?}"
    );
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before,
        "cancel rewrites nothing"
    );
    h.state_mut().migrate_preview();
    wait_until(&mut h, |app| {
        matches!(app.pending(), Some(Pending::Migrate { .. }))
    });
    h.get_by_label("Migrate").click();
    wait_until(&mut h, |app| {
        app.info().is_some_and(|i| i.starts_with("migrated"))
    });
    assert_ne!(fs::read_to_string(&file).unwrap(), before);
}
