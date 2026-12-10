//! Tests for the requirement history in `req-gui` (LLR-0068, TST-0072).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::{ReqEngine, RequirementStatus, RequirementType, RequirementUpdate};
use req_gui::ReqGuiApp;
use req_view::LineKind;
use req_view::history::HistoryEntry;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn git(dir: &Path, author: &str, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            &format!("user.name={author}"),
            "-c",
            "user.email=a@example.org",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(dir: &Path, author: &str, message: &str) {
    git(dir, author, &["add", "-A"]);
    git(dir, author, &["commit", "-q", "-m", message]);
}

/// HLR-0001 (draft, text "Line one"), without Git.
fn project(tmp: &TempDir) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(&base).unwrap();
    ReqEngine::init(&base, Some("p")).unwrap();
    let e = ReqEngine::open(&base).unwrap();
    e.create_requirement(RequirementType::Hlr, "Top", None, RequirementStatus::Draft)
        .unwrap();
    e.update_requirement(
        "HLR-0001",
        &RequirementUpdate {
            text: Some("Line one".into()),
            ..Default::default()
        },
    )
    .unwrap();
    base
}

/// Three commits: created (Alice) in another folder, moved (Bob), approved
/// with a changed line (Carol).
fn repository(tmp: &TempDir) -> PathBuf {
    let base = project(tmp);
    fs::write(base.join(".gitignore"), ".req/cache.db*\n").unwrap();
    git(&base, "x", &["init", "-q"]);
    let file = base.join("requirements/hlr/HLR-0001.md");
    let old = base.join("requirements/hlr/old/HLR-0001.md");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::rename(&file, &old).unwrap();
    commit(&base, "Alice", "create");
    fs::rename(&old, &file).unwrap();
    commit(&base, "Bob", "move");
    let t = fs::read_to_string(&file).unwrap();
    fs::write(
        &file,
        t.replace("status: draft", "status: approved")
            .replace("Line one", "Line two"),
    )
    .unwrap();
    commit(&base, "Carol", "approve");
    base
}

fn harness(base: &Path) -> Harness<'static, ReqGuiApp> {
    let mut h = Harness::builder()
        .with_size([1200.0, 1400.0])
        .build_ui_state(
            |ui, app: &mut ReqGuiApp| app.show(ui),
            ReqGuiApp::with_colours_path(base, None, None),
        );
    wait_until(&mut h, |app| app.snapshot().is_some());
    h.state_mut().select("HLR-0001");
    wait_until(&mut h, |app| app.history().is_some());
    h
}

fn wait_until(h: &mut Harness<'static, ReqGuiApp>, done: impl Fn(&ReqGuiApp) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "timed out: {:?}",
            h.state().error()
        );
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

fn entries(h: &Harness<'static, ReqGuiApp>) -> Vec<HistoryEntry> {
    h.state()
        .history()
        .unwrap()
        .expect("a Git repository")
        .to_vec()
}

/// TC-0072-01 — all commits, newest first, the rename followed.
// VERIFIES: LLR-0068
#[test]
fn commits_newest_first_across_a_rename() {
    let tmp = TempDir::new().unwrap();
    let base = repository(&tmp);
    let h = harness(&base);
    let e = entries(&h);
    let list: Vec<(&str, &str)> = e
        .iter()
        .map(|e| (e.author.as_str(), e.subject.as_str()))
        .collect();
    assert_eq!(
        list,
        [("Carol", "approve"), ("Bob", "move"), ("Alice", "create")]
    );
    assert!(e.iter().all(|e| e.commit.is_some() && e.date.len() == 10));
    for who in ["Carol: approve", "Bob: move", "Alice: create"] {
        h.get_by_label_contains(who);
    }
}

/// TC-0072-02 — an entry shows exactly what its commit changed.
// VERIFIES: LLR-0068
#[test]
fn an_entry_shows_its_changes() {
    let tmp = TempDir::new().unwrap();
    let base = repository(&tmp);
    let mut h = harness(&base);
    let e = entries(&h);
    let fields: Vec<(&str, &str, &str)> = e[0]
        .change
        .fields
        .iter()
        .map(|f| (f.field.as_str(), f.old.as_str(), f.new.as_str()))
        .collect();
    assert_eq!(fields, [("status", "draft", "approved")]);
    let changed: Vec<(LineKind, String)> = e[0]
        .change
        .text
        .iter()
        .flatten()
        .filter(|l| l.kind != LineKind::Context)
        .map(|l| (l.kind, l.segments.iter().map(|s| s.1.as_str()).collect()))
        .collect();
    assert_eq!(
        changed,
        [
            (LineKind::Removed, "Line one".to_string()),
            (LineKind::Added, "Line two".to_string())
        ]
    );
    assert!(
        e[1].change.fields.is_empty() && e[1].change.text.is_empty(),
        "the move changed nothing"
    );
    h.state_mut().open_history(0);
    h.run_steps(2);
    h.get_by_label("status: draft → approved");
}

/// TC-0072-03 — uncommitted changes on top as working copy.
// VERIFIES: LLR-0068
#[test]
fn working_copy_on_top() {
    let tmp = TempDir::new().unwrap();
    let base = repository(&tmp);
    let file = base.join("requirements/hlr/HLR-0001.md");
    let t = fs::read_to_string(&file).unwrap();
    fs::write(&file, t.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
    let mut h = harness(&base);
    let e = entries(&h);
    assert_eq!(
        (e[0].commit.as_deref(), e[0].subject.as_str()),
        (None, "Working copy")
    );
    assert_eq!(e.len(), 4);
    h.state_mut().open_history(0);
    h.run_steps(2);
    h.get_by_label("Working copy");
    h.get_by_label("title: Top → Top v2");
}

/// TC-0072-04 — outside a Git repository a note, nothing written.
// VERIFIES: LLR-0068
#[test]
fn no_repository_shows_a_note() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let h = harness(&base);
    assert_eq!(h.state().history(), Some(None));
    assert!(h.state().error().is_none());
    h.get_by_label("No history: not a Git repository or Git is not installed");
    assert!(!base.join(".git").exists());
}
