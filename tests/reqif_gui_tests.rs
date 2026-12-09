//! ReqIF outside the qualified core, in the CLI and in `req-gui`
//! (LLR-0063, TST-0067). Most cases need the `reqif` feature (Python with
//! the `reqif` package).

use std::fs;
use std::path::Path;

/// TC-0067-01 (part) — `req_engine` has no ReqIF code and no Python binding.
// VERIFIES: LLR-0063
#[test]
fn engine_has_no_reqif() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("req_engine/Cargo.toml")).unwrap();
    assert!(!manifest.contains("pyo3"), "req_engine depends on pyo3");
    assert!(
        !manifest.contains("reqif"),
        "req_engine has a reqif feature"
    );
    assert!(!root.join("req_engine/src/adapter/reqif.rs").exists());
}

/// TC-0067-03 — without the `reqif` feature the GUI shows no ReqIF button.
// VERIFIES: LLR-0063
#[cfg(not(feature = "reqif"))]
#[test]
fn gui_without_reqif_has_no_buttons() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    let tmp = tempfile::TempDir::new().unwrap();
    req_engine::ReqEngine::init(tmp.path(), Some("p")).unwrap();
    let mut h = Harness::builder()
        .with_size([1200.0, 800.0])
        .build_ui_state(
            |ui, app: &mut req_gui::ReqGuiApp| app.show(ui),
            req_gui::ReqGuiApp::with_colours_path(tmp.path(), None, None),
        );
    h.run_steps(3);
    h.get_by_label("New requirement");
    assert!(h.query_by_label("Import ReqIF…").is_none());
    assert!(h.query_by_label("Export ReqIF…").is_none());
}

#[cfg(feature = "reqif")]
mod with_reqif {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use req_engine::{ReqEngine, RequirementStatus, RequirementType};
    use req_gui::ReqGuiApp;
    use req_gui::app::Pending;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    /// HLR-0001, HLR-0002 and LLR-0001 (below HLR-0001), exported to
    /// `spec.reqif`; then HLR-0002 is removed and LLR-0001 renamed.
    fn project(tmp: &TempDir) -> (PathBuf, PathBuf) {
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
        let file = tmp.path().join("spec.reqif");
        assert_eq!(req_reqif::export(&e, &file, None).unwrap(), 3);
        fs::remove_file(base.join("requirements/hlr/HLR-0002.md")).unwrap();
        let llr = base.join("requirements/llr/LLR-0001.md");
        let t = fs::read_to_string(&llr).unwrap();
        fs::write(&llr, t.replace("title: \"Ramp\"", "title: \"Ramp v2\"")).unwrap();
        (base, file)
    }

    /// TC-0067-01 — export, preview and import of `req_reqif`.
    // VERIFIES: LLR-0063
    #[test]
    fn export_preview_import() {
        let tmp = TempDir::new().unwrap();
        let (base, file) = project(&tmp);
        let e = ReqEngine::open(&base).unwrap();
        let p = req_reqif::preview(&e, &file, None).unwrap();
        assert_eq!(
            (p.new, p.changed, p.unchanged),
            (
                vec!["HLR-0002".to_string()],
                vec!["LLR-0001".to_string()],
                vec!["HLR-0001".to_string()]
            )
        );
        assert!(
            !base.join("requirements/hlr/HLR-0002.md").exists(),
            "preview writes nothing"
        );
        assert_eq!(req_reqif::import(&e, &file, None, None).unwrap().len(), 3);
        assert!(base.join("requirements/hlr/HLR-0002.md").exists());
        assert!(
            fs::read_to_string(base.join("requirements/llr/LLR-0001.md"))
                .unwrap()
                .contains("title: \"Ramp\"")
        );
        // The import's source is recorded for staleness (LLR-0037).
        assert!(e.gaps_full().unwrap().import_stale.is_empty());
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
                start.elapsed() < Duration::from_secs(30),
                "timed out: {:?}",
                h.state().info()
            );
            std::thread::sleep(Duration::from_millis(50));
            h.step();
        }
        h.step();
    }

    /// TC-0067-02 — the GUI exports to the chosen file and imports only after
    /// a dialog listing the new and changed IDs.
    // VERIFIES: LLR-0063
    #[test]
    fn gui_export_and_import() {
        let tmp = TempDir::new().unwrap();
        let (base, file) = project(&tmp);
        let mut h = harness(&base);

        // Export (the file is chosen in the native dialog; set directly here).
        let out = tmp.path().join("out.reqif");
        h.get_by_label("Export ReqIF…").click();
        h.run_steps(2);
        h.state_mut().reqif_mut().unwrap().file = Some(out.clone());
        h.run_steps(2);
        h.get_by_label("Export").click();
        wait_until(&mut h, |app| {
            app.info()
                .is_some_and(|i| i.starts_with("exported 2 requirements"))
        });
        assert!(out.is_file());

        // Import: preview, dialog, cancel, then import.
        h.get_by_label("Import ReqIF…").click();
        h.run_steps(2);
        h.state_mut().reqif_mut().unwrap().file = Some(file.clone());
        h.run_steps(2);
        h.get_by_label("Import…").click();
        wait_until(&mut h, |app| {
            matches!(app.pending(), Some(Pending::ReqifImport { .. }))
        });
        h.get_by_label(&format!(
            "Import {}? New: HLR-0002. Changed: LLR-0001.",
            file.display()
        ));
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !base.join("requirements/hlr/HLR-0002.md").exists(),
            "cancel imports nothing"
        );

        h.get_by_label("Import ReqIF…").click();
        h.run_steps(2);
        h.state_mut().reqif_mut().unwrap().file = Some(file.clone());
        h.run_steps(2);
        h.get_by_label("Import…").click();
        wait_until(&mut h, |app| {
            matches!(app.pending(), Some(Pending::ReqifImport { .. }))
        });
        h.get_by_label("Import").click();
        wait_until(&mut h, |app| {
            app.info()
                .is_some_and(|i| i.starts_with("imported 3 requirements"))
        });
        assert!(base.join("requirements/hlr/HLR-0002.md").exists());
    }
}
