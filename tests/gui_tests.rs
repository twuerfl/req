//! Tests for `req-gui` stage 1, reading and navigation (LLR-0054,
//! TST-0058). The window runs headless in an `egui_kittest` harness.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// HLR-0001 with LLR-0001 (implemented and verified) and LLR-0002 (no
/// code); then HLR-0001 changes, so both LLRs are suspect.
fn project(tmp: &TempDir) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(base.join("src")).unwrap();
    fs::create_dir_all(base.join("tests")).unwrap();
    ReqEngine::init(&base, Some("p")).unwrap();
    let e = ReqEngine::open(&base).unwrap();
    e.create_requirement(
        RequirementType::Hlr,
        "Braking",
        None,
        RequirementStatus::Approved,
    )
    .unwrap();
    for title in ["Ramp", "Release"] {
        e.create_requirement(
            RequirementType::Llr,
            title,
            Some("HLR-0001"),
            RequirementStatus::Approved,
        )
        .unwrap();
    }
    fs::write(
        base.join("src/a.rs"),
        "// REQ\u{3a} LLR-0001\nfn a() {\n    let x = 1;\n}\n",
    )
    .unwrap();
    fs::write(
        base.join("tests/t.rs"),
        "// VERIFIES\u{3a} LLR-0001\n#[test]\nfn t() {}\n",
    )
    .unwrap();
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let text = fs::read_to_string(&hlr).unwrap();
    fs::write(
        &hlr,
        text.replace("title: \"Braking\"", "title: \"Braking within 150 ms\""),
    )
    .unwrap();
    base
}

fn harness(base: &Path) -> Harness<'static, ReqGuiApp> {
    Harness::builder()
        .with_size([1200.0, 800.0])
        .build_ui_state(
            |ui, app: &mut ReqGuiApp| app.show(ui),
            ReqGuiApp::new(base, None),
        )
}

/// Step the harness until `done` holds (the worker runs in the
/// background), at most 20 seconds.
fn wait_until(h: &mut Harness<'static, ReqGuiApp>, done: impl Fn(&ReqGuiApp) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out");
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

fn req_json(base: &Path, args: &[&str]) -> serde_json::Value {
    let exe = if cfg!(windows) { "req.exe" } else { "req" };
    let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/debug")
        .join(exe);
    let out = Command::new(bin)
        .args(["-f", "json"])
        .args(args)
        .arg("--base")
        .arg(base)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

/// TC-0058-01 — the dashboard shows the figures of `req coverage` and
/// `req gaps`.
// VERIFIES: LLR-0054
#[test]
fn dashboard_matches_the_cli() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    wait_until(&mut h, |app| app.snapshot().is_some());

    let coverage = req_json(&base, &["coverage"]);
    let gaps = req_json(&base, &["gaps"]);
    let s = h.state().snapshot().unwrap();
    assert_eq!(
        s.coverage.llr_implemented as u64,
        coverage["llr_implemented"].as_u64().unwrap()
    );
    assert_eq!(
        s.coverage.llr_tested as u64,
        coverage["llr_tested"].as_u64().unwrap()
    );
    let suspect: Vec<String> = serde_json::from_value(gaps["suspect"].clone()).unwrap();
    assert_eq!(s.gaps.suspect, suspect);
    assert_eq!(suspect, ["LLR-0001", "LLR-0002"]);
    let without_tests: Vec<String> =
        serde_json::from_value(gaps["llr_without_tests"].clone()).unwrap();
    assert_eq!(s.without_tests, without_tests);

    // ... and the window shows them.
    let implemented = format!(
        "{} / {}",
        coverage["llr_implemented"], coverage["llr_total"]
    );
    assert!(h.query_all_by_label(&implemented).count() >= 1);
    h.get_by_label("Suspect links (2)");
    h.get_by_label_contains("LLR-0002 Release [approved] (suspect)");
}

/// TC-0058-02 — a changed requirement file is shown without a restart.
// VERIFIES: LLR-0054
#[test]
fn changed_files_are_shown() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let mut h = harness(&base);
    wait_until(&mut h, |app| app.snapshot().is_some());
    h.get_by_label_contains("LLR-0002 Release");

    let llr = base.join("requirements/llr/LLR-0002.md");
    let text = fs::read_to_string(&llr).unwrap();
    fs::write(
        &llr,
        text.replace("title: \"Release\"", "title: \"Release on pedal up\""),
    )
    .unwrap();
    wait_until(&mut h, |app| {
        app.snapshot().is_some_and(|s| {
            s.requirements
                .iter()
                .any(|r| r.title == "Release on pedal up")
        })
    });
    h.get_by_label_contains("LLR-0002 Release on pedal up");
}

/// TC-0058-03 — browsing every view changes no file of the project.
// VERIFIES: LLR-0054
#[test]
fn browsing_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let before = files(&base);
    let mut h = harness(&base);
    wait_until(&mut h, |app| app.snapshot().is_some());
    let ids: Vec<String> = h
        .state()
        .snapshot()
        .unwrap()
        .requirements
        .iter()
        .map(|r| r.id.clone())
        .collect();
    for id in &ids {
        h.state_mut().select(id);
        wait_until(&mut h, |_| true);
        std::thread::sleep(Duration::from_millis(100));
        h.step();
    }
    // The detail shows the engine's trace of the last one.
    h.get_by_label_contains(&format!("{}:", ids.last().unwrap()));
    h.get_by_label("Dashboard").click();
    h.run_steps(3);
    assert_eq!(files(&base), before);
}

/// Every project file except the rebuildable cache.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("cache.db"))
        {
            continue;
        }
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    out.sort();
    out
}
