//! Tests for `req-gui` stage 2, review (LLR-0055, TST-0059): suspect links
//! as diffs, confirmations and proposals behind a dialog, decision report.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::proposals::ProposedChange;
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
use req_gui::app::Pending;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=req-test",
            "-c",
            "user.email=req-test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// HLR-0001 "Top", HLR-0002 "Other" and LLR-0001 below HLR-0001, all
/// approved and committed (with `git`); then HLR-0001 is renamed, so
/// LLR-0001 is suspect.
fn project(tmp: &TempDir, with_git: bool) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(&base).unwrap();
    if with_git {
        git(&base, &["init", "-q"]);
        fs::write(base.join(".gitignore"), ".req/cache.db*\n").unwrap();
    }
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
        RequirementStatus::Approved,
    )
    .unwrap();
    if with_git {
        git(&base, &["add", "-A"]);
        git(&base, &["commit", "-q", "-m", "init"]);
    }
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let text = fs::read_to_string(&hlr).unwrap();
    fs::write(&hlr, text.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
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
    h.state_mut().show_review();
    h.run_steps(2);
    h
}

fn wait_until(h: &mut Harness<'static, ReqGuiApp>, done: impl Fn(&ReqGuiApp) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out");
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

fn file(base: &Path, rel: &str) -> String {
    fs::read_to_string(base.join("requirements").join(rel)).unwrap()
}

/// TC-0059-01 — a suspect child shows its parent's change as a diff;
/// without history the GUI says so.
// VERIFIES: LLR-0055
#[test]
fn suspect_parent_change_is_a_diff() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, true);
    let h = harness(&base);
    let links = &h.state().snapshot().unwrap().suspect_links;
    assert_eq!(links.len(), 1);
    assert_eq!(
        (links[0].child.as_str(), links[0].parent.as_str()),
        ("LLR-0001", "HLR-0001")
    );
    assert_eq!(links[0].confirmed.as_ref().unwrap().title, "Top");
    h.get_by_label("LLR-0001 → HLR-0001 changed");
    h.get_by_label("title: Top → Top v2");

    let tmp2 = TempDir::new().unwrap();
    let base2 = project(&tmp2, false);
    let h2 = harness(&base2);
    h2.get_by_label("No earlier version of HLR-0001 found in the Git history");
}

/// TC-0059-02 — confirming needs the dialog; cancel changes nothing.
// VERIFIES: LLR-0055
#[test]
fn confirming_needs_the_dialog() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, true);
    let mut h = harness(&base);
    let before = file(&base, "llr/LLR-0001.md");

    h.get_by_label("Confirm LLR-0001…").click();
    h.run_steps(2);
    assert_eq!(
        h.state().pending(),
        Some(&Pending::Confirm {
            child: "LLR-0001".into()
        })
    );
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(h.state().pending(), None);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        file(&base, "llr/LLR-0001.md"),
        before,
        "cancel changes nothing"
    );

    h.get_by_label("Confirm LLR-0001…").click();
    h.run_steps(2);
    h.get_by_label("Confirm").click();
    wait_until(&mut h, |app| app.info() == Some("LLR-0001 confirmed"));
    wait_until(&mut h, |app| {
        app.snapshot().is_some_and(|s| s.suspect_links.is_empty())
    });
    assert_ne!(file(&base, "llr/LLR-0001.md"), before);
}

/// TC-0059-03 — the decision report equals `req check --diff`.
// VERIFIES: LLR-0055
#[test]
fn decisions_match_check_diff() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, true);
    let mut h = harness(&base);
    h.state_mut().compare_with("HEAD");
    wait_until(&mut h, |app| app.report().is_some());
    let shown: Vec<(String, String)> = h
        .state()
        .report()
        .unwrap()
        .decisions
        .iter()
        .map(|d| (format!("{:?}", d.kind), d.id.clone()))
        .collect();
    let engine: Vec<(String, String)> = ReqEngine::open(&base)
        .unwrap()
        .diff_against("HEAD")
        .unwrap()
        .decisions
        .iter()
        .map(|d| (format!("{:?}", d.kind), d.id.clone()))
        .collect();
    assert_eq!(shown, engine);
    assert!(shown.iter().any(|(_, id)| id == "HLR-0001"), "{shown:?}");
    h.get_by_label("FAILED: suspect links: LLR-0001");
}

/// TC-0059-04 — proposals with diff; accept behind a dialog (with a stale
/// warning), reject removes.
// VERIFIES: LLR-0055
#[test]
fn proposals_are_reviewed() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, true);
    let e = ReqEngine::open(&base).unwrap();
    let title = |t: &str| ProposedChange {
        title: Some(t.into()),
        ..Default::default()
    };
    e.propose_change("HLR-0002", &title("Other v2"), "clearer name", "mcp")
        .unwrap();
    e.propose_change("LLR-0001", &title("Ramp v2"), "align", "mcp")
        .unwrap();
    let mut h = harness(&base);
    wait_until(&mut h, |app| {
        app.snapshot().is_some_and(|s| s.proposals.len() == 2)
    });
    h.get_by_label("HLR-0002-1 for HLR-0002 from mcp");
    h.get_by_label("Rationale: clearer name");
    h.get_by_label("title: Other → Other v2");

    // Accept: cancel first, then accept.
    h.get_by_label("Accept HLR-0002-1…").click();
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(file(&base, "hlr/HLR-0002.md").contains("title: \"Other\""));
    h.get_by_label("Accept HLR-0002-1…").click();
    h.run_steps(2);
    h.get_by_label("Accept").click();
    wait_until(&mut h, |app| {
        app.info()
            .is_some_and(|i| i.starts_with("HLR-0002-1 accepted"))
    });
    assert!(file(&base, "hlr/HLR-0002.md").contains("title: \"Other v2\""));

    // A stale proposal warns in the dialog.
    let llr = base.join("requirements/llr/LLR-0001.md");
    let t = fs::read_to_string(&llr).unwrap();
    fs::write(&llr, t + "\nChanged meanwhile.\n").unwrap();
    wait_until(&mut h, |app| {
        app.snapshot()
            .is_some_and(|s| s.proposals.iter().any(|p| p.proposal.stale))
    });
    h.get_by_label("Accept LLR-0001-1…").click();
    h.run_steps(2);
    assert_eq!(
        h.state().pending(),
        Some(&Pending::Accept {
            name: "LLR-0001-1".into(),
            stale: true
        })
    );
    h.get_by_label("Accept anyway");
    h.get_by_label("Cancel").click();
    h.run_steps(3);

    // Reject removes the proposal, the requirement stays.
    let before = file(&base, "llr/LLR-0001.md");
    h.get_by_label("Reject LLR-0001-1…").click();
    h.run_steps(2);
    h.get_by_label("Reject").click();
    wait_until(&mut h, |app| {
        app.snapshot().is_some_and(|s| s.proposals.is_empty())
    });
    assert_eq!(file(&base, "llr/LLR-0001.md"), before);
}
