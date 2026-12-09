//! Tests for `req-gui` audits and CI setup (LLR-0067, TST-0071).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
use req_gui::app::Pending;
use req_gui::worker::AuditRequest;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// HLR-0001 with LLR-0001 (approved, implemented in src/a.rs, criteria).
fn project(tmp: &TempDir) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(base.join("src")).unwrap();
    fs::create_dir_all(base.join(".git")).unwrap();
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
    e.update_requirement(
        "LLR-0001",
        &req_engine::RequirementUpdate {
            text: Some("## Acceptance Criteria\n\n- [ ] Ramps within 150 ms".into()),
            ..Default::default()
        },
    )
    .unwrap();
    fs::write(
        base.join("src/a.rs"),
        "// REQ\u{3a} LLR-0001\nfn a() {\n    let x = 1;\n}\n",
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
            "timed out: {:?} {:?}",
            h.state().info(),
            h.state().error()
        );
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

fn audit(h: &mut Harness<'static, ReqGuiApp>, request: AuditRequest, title: &str) -> String {
    h.state_mut().run_audit(request);
    let title = title.to_string();
    wait_until(h, move |app| app.audit().is_some_and(|(t, _)| t == title));
    h.state().audit().unwrap().1.to_string()
}

macro_rules! pretty {
    ($v:expr) => {
        serde_json::to_string_pretty(&$v).unwrap()
    };
}

/// TC-0071-01 — the audit view shows what `req audit` reports.
// VERIFIES: LLR-0067
#[test]
fn audits_equal_the_engine() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    let e = ReqEngine::open(&base).unwrap();
    e.scan(None, false).unwrap();

    assert_eq!(
        audit(&mut h, AuditRequest::Triviality, "Triviality"),
        pretty!(e.audit_triviality(None).unwrap())
    );
    assert_eq!(
        audit(
            &mut h,
            AuditRequest::Criteria("LLR-0001".into()),
            "Criteria of LLR-0001"
        ),
        pretty!(e.audit_criteria("LLR-0001").unwrap())
    );
    let cov = tmp.path().join("cov.json");
    fs::write(
        &cov,
        r#"{"data":[{"files":[{"filename":"src/a.rs","segments":[[1,0,3,true,true]]}]}]}"#,
    )
    .unwrap();
    assert_eq!(
        audit(
            &mut h,
            AuditRequest::Coverage(cov.clone()),
            &format!("Coverage from {}", cov.display())
        ),
        pretty!(e.audit_coverage(&cov).unwrap())
    );
    let mutants = tmp.path().join("mutants.json");
    fs::write(
        &mutants,
        r#"[{"file":"src/a.rs","line":2,"outcome":"Caught"}]"#,
    )
    .unwrap();
    assert_eq!(
        audit(
            &mut h,
            AuditRequest::Mutation(mutants.clone()),
            &format!("Mutation from {}", mutants.display())
        ),
        pretty!(e.audit_mutation(&mutants).unwrap())
    );
    let independence = audit(&mut h, AuditRequest::Independence, "Independence");
    if cfg!(not(feature = "git")) {
        assert!(
            independence.contains("git feature not enabled"),
            "{independence}"
        );
    }
    h.state_mut().select("LLR-0001");
    h.state_mut().show_audits();
    h.run_steps(2);
    h.get_by_label("Coverage report…");
    h.get_by_label("Criteria of LLR-0001").click();
    wait_until(&mut h, |app| {
        app.audit()
            .is_some_and(|(t, _)| t == "Criteria of LLR-0001")
    });
}

/// TC-0071-02 — CI configuration and hook are written or removed only after
/// a dialog and equal the CLI's files.
// VERIFIES: LLR-0067
#[test]
fn ci_and_hook_need_dialogs() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let workflow = base.join(".github/workflows/traceability.yml");
    let hook = base.join(".git/hooks/pre-commit");
    let mut h = harness(&base);

    h.state_mut().generate_ci("github");
    h.run_steps(2);
    let Some(Pending::GenerateCi { file, .. }) = h.state().pending().cloned() else {
        panic!("no dialog")
    };
    assert!(
        file.ends_with(".github/workflows/traceability.yml"),
        "{}",
        file.display()
    );
    h.get_by_label(&format!("Write {}?", file.display()));
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!workflow.exists());
    h.state_mut().generate_ci("github");
    h.run_steps(2);
    h.get_by_label("Write").click();
    h.run_steps(3);
    let expected_dir = tmp.path().join("cli");
    fs::create_dir_all(&expected_dir).unwrap();
    req_view::setup::generate_ci_workflow("github", &expected_dir).unwrap();
    assert_eq!(
        fs::read_to_string(&workflow).unwrap(),
        fs::read_to_string(expected_dir.join(".github/workflows/traceability.yml")).unwrap()
    );

    h.state_mut().hook(true);
    h.run_steps(2);
    h.get_by_label("Install hook").click();
    h.run_steps(3);
    assert!(hook.is_file());
    fs::create_dir_all(expected_dir.join(".git")).unwrap();
    req_view::setup::install_hook_in(&expected_dir, false).unwrap();
    assert_eq!(
        fs::read(&hook).unwrap(),
        fs::read(expected_dir.join(".git/hooks/pre-commit")).unwrap()
    );
    h.state_mut().hook(false);
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(hook.is_file(), "cancel keeps the hook");
    h.state_mut().hook(false);
    h.run_steps(2);
    h.get_by_label("Remove hook").click();
    h.run_steps(3);
    assert!(!hook.exists());
}

/// TC-0071-03 — `req_gui` does not depend on the CLI.
// VERIFIES: LLR-0067
#[test]
fn gui_does_not_depend_on_the_cli() {
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("req_gui/Cargo.toml"))
            .unwrap();
    assert!(!manifest.contains("req_cli") && !manifest.contains("req-trace"));
}
