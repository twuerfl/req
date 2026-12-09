//! Tests for `req-gui` stage 4, several repositories (LLR-0057, TST-0061).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use req_engine::config::{Config, DownstreamSpec, UpstreamSpec};
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_gui::ReqGuiApp;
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

fn commit(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "step"]);
}

fn node(tmp: &TempDir, ns: &str, f: impl FnOnce(&mut Config)) -> PathBuf {
    let dir = tmp.path().join(ns.to_lowercase());
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    fs::write(dir.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&dir, Some(&ns.to_lowercase())).unwrap();
    let path = Config::config_path(&dir);
    let mut c = Config::load(&path).unwrap();
    c.project_id = Some(ns.into());
    f(&mut c);
    c.save(&path).unwrap();
    dir
}

fn harness(base: &Path) -> Harness<'static, ReqGuiApp> {
    let mut h = Harness::builder()
        .with_size([1200.0, 900.0])
        .build_ui_state(
            |ui, app: &mut ReqGuiApp| app.show(ui),
            ReqGuiApp::with_colours_path(base, None, None),
        );
    wait_until(&mut h, |app| app.snapshot().is_some());
    h.state_mut().show_repositories();
    h.run_steps(2);
    h
}

fn wait_until(h: &mut Harness<'static, ReqGuiApp>, done: impl Fn(&ReqGuiApp) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out: info={:?}",
            h.state().info()
        );
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    h.step();
}

/// Click `button`, cancel the dialog, click again and confirm with `ok`.
fn decide(h: &mut Harness<'static, ReqGuiApp>, button: &str, ok: &str, before: impl Fn() -> bool) {
    h.get_by_label(button).click();
    h.run_steps(2);
    assert!(h.state().pending().is_some(), "{button} needs the dialog");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    std::thread::sleep(Duration::from_millis(300));
    assert!(before(), "cancel after {button} changed nothing");
    h.get_by_label(button).click();
    h.run_steps(2);
    h.get_by_label(ok).click();
}

/// TC-0061-01/02 — pull, publish and collect behind dialogs; the GUI shows
/// the same state as the engine and the CLI.
// VERIFIES: LLR-0057
#[test]
fn pull_publish_and_collect() {
    let tmp = TempDir::new().unwrap();
    let sys = node(&tmp, "SYS", |_| {});
    ReqEngine::open(&sys)
        .unwrap()
        .create_requirement(
            RequirementType::Hlr,
            "Braking",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    commit(&sys);
    let sys_path = sys.to_string_lossy().into_owned();
    let comp = node(&tmp, "COMP", |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: sys_path.clone(),
        }];
    });
    commit(&comp);

    // Pull SYS into COMP.
    let mut h = harness(&comp);
    let lock = comp.join(".req/upstream.lock");
    decide(&mut h, "Pull SYS…", "Pull", || !lock.exists());
    wait_until(&mut h, |app| app.info() == Some("pulled SYS"));
    wait_until(&mut h, |app| {
        app.snapshot().is_some_and(|s| !s.upstreams.is_empty())
    });
    let engine_lock = req_engine::upstream::read_lock(&comp).unwrap();
    assert_eq!(
        h.state().snapshot().unwrap().upstreams,
        engine_lock.upstream
    );
    let commit_short: String = engine_lock.upstream[0]
        .commit
        .clone()
        .unwrap()
        .chars()
        .take(12)
        .collect();
    h.get_by_label(&format!("SYS: commit {commit_short}"));
    drop(h);

    // COMP refines SYS:HLR-0001, implements and tests it, publishes.
    ReqEngine::open_with_wait(&comp, 10)
        .unwrap()
        .create_requirement(
            RequirementType::Llr,
            "Brake driver",
            Some("SYS:HLR-0001"),
            RequirementStatus::Approved,
        )
        .unwrap();
    fs::create_dir_all(comp.join("src")).unwrap();
    fs::create_dir_all(comp.join("tests")).unwrap();
    fs::write(
        comp.join("src/a.rs"),
        "// REQ\u{3a} LLR-0001\nfn a() {\n    let x = 1;\n}\n",
    )
    .unwrap();
    fs::write(
        comp.join("tests/t.rs"),
        "// VERIFIES\u{3a} LLR-0001\n#[test]\nfn t() {}\n",
    )
    .unwrap();
    commit(&comp);
    let mut h = harness(&comp);
    let bundle = comp.join(".req/bundle/COMP.json");
    decide(&mut h, "Publish…", "Publish", || !bundle.exists());
    wait_until(&mut h, |app| {
        app.info().is_some_and(|i| i.contains("ready to commit"))
    });
    assert!(bundle.is_file());
    drop(h);
    commit(&comp);

    // SYS collects COMP: coverage across levels.
    let p = Config::config_path(&sys);
    let mut c = Config::load(&p).unwrap();
    c.downstream = vec![DownstreamSpec {
        id: "COMP".into(),
        bundle: bundle.to_string_lossy().into_owned(),
    }];
    c.save(&p).unwrap();
    commit(&sys);
    let mut h = harness(&sys);
    let dlock = sys.join(".req/downstream.lock");
    decide(&mut h, "Collect COMP…", "Collect", || !dlock.exists());
    wait_until(&mut h, |app| app.info() == Some("collected COMP"));
    wait_until(&mut h, |app| {
        app.snapshot().is_some_and(|s| s.deep.is_some())
    });
    let engine_deep = ReqEngine::open_with_wait(&sys, 10)
        .unwrap()
        .deep_summary()
        .unwrap();
    assert_eq!(h.state().snapshot().unwrap().deep, engine_deep);
    h.get_by_label("Across levels: 1 / 1 covered");
}

/// TC-0061-03 — the GUI makes no network request: it depends neither on
/// `req_host` nor on an HTTP crate.
// VERIFIES: LLR-0057
#[test]
fn gui_has_no_network_dependency() {
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("req_gui/Cargo.toml"))
            .unwrap();
    for name in ["req_host", "reqwest", "ureq", "hyper", "curl"] {
        assert!(!manifest.contains(name), "req_gui depends on {name}");
    }
}
