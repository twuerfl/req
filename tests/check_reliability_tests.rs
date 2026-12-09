//! Integration tests for reliable check results (LLR-0050).
// VERIFIES: TST-0054
//!
//! Source fixtures write tags as `REQ\u{3a}` so that scanning this repository
//! does not count them as real references.

use req_engine::{ReqEngine, RequirementStatus, RequirementType, Severity};
use req_mcp::server::ReqServer;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn project() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path().to_path_buf();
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
        "Low",
        Some("HLR-0001"),
        RequirementStatus::Approved,
    )
    .unwrap();
    fs::create_dir_all(base.join("src")).unwrap();
    fs::create_dir_all(base.join("tests")).unwrap();
    (tmp, base)
}

fn implement(base: &Path) {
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
}

fn engine(base: &Path) -> ReqEngine {
    ReqEngine::open(base).unwrap()
}

fn req_bin() -> PathBuf {
    let exe = if cfg!(windows) { "req.exe" } else { "req" };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("debug")
        .join(exe)
}

fn run(base: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(req_bin())
        .args(args)
        .arg("--base")
        .arg(base)
        .output()
        .expect("run req");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn errors(base: &Path) -> Vec<String> {
    engine(base)
        .validate()
        .unwrap()
        .into_iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| i.message)
        .collect()
}

/// TC-0054-01 — check without cache reports the repository state.
// VERIFIES: LLR-0050
#[test]
fn check_without_cache_reports_missing_implementation() {
    let (_t, base) = project();
    fs::remove_file(base.join(".req/cache.db")).unwrap();
    let (ok, out) = run(&base, &["check", "--strict"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("LLR 'LLR-0001' is not implemented in code"),
        "{out}"
    );

    fs::remove_file(base.join(".req/cache.db")).unwrap();
    let server = ReqServer::new(engine(&base));
    let text = format!(
        "{:?}",
        server
            .req_check(rmcp::handler::server::wrapper::Parameters(
                req_mcp::server::CheckInput::default()
            ))
            .unwrap()
            .content
    );
    assert!(text.contains("is not implemented in code"), "{text}");
}

/// TC-0054-02 — every scan rebuilds references from the sources.
// VERIFIES: LLR-0050
#[test]
fn scan_rebuilds_references() {
    let (_t, base) = project();
    implement(&base);
    let e = engine(&base);
    e.scan(None, false).unwrap();
    e.scan(None, false).unwrap();
    assert_eq!(
        e.cache().get_all_code_refs().unwrap().len(),
        1,
        "duplicated"
    );
    let c = e.coverage().unwrap();
    assert_eq!((c.llr_implemented, c.llr_tested), (1, 1));

    fs::write(base.join("src/a.rs"), "fn a() {}\n").unwrap();
    fs::remove_file(base.join("tests/t.rs")).unwrap();
    e.scan(None, false).unwrap();
    let c = e.coverage().unwrap();
    assert_eq!(
        (c.llr_implemented, c.llr_tested),
        (0, 0),
        "stale references counted"
    );
}

/// TC-0054-03 — a failing scan leaves the previous state intact.
// VERIFIES: LLR-0050
#[cfg(unix)]
#[test]
fn failing_scan_is_rolled_back() {
    use std::os::unix::fs::PermissionsExt;
    let (_t, base) = project();
    implement(&base);
    let e = engine(&base);
    e.scan(None, false).unwrap();
    let before = e.cache().get_all_code_refs().unwrap().len();

    let locked = base.join("src/locked.rs");
    fs::write(&locked, "fn b() {}\n").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&locked).is_ok() {
        return; // running with privileges that ignore file permissions
    }
    assert!(
        e.scan(None, false).is_err(),
        "scan must fail on an unreadable file"
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        e.cache().get_all_code_refs().unwrap().len(),
        before,
        "partial scan visible"
    );
    assert_eq!(e.coverage().unwrap().llr_implemented, 1);
}

/// TC-0054-04 — tags on unknown IDs are reported by gaps and check.
// VERIFIES: LLR-0050
#[test]
fn tags_on_unknown_ids_are_reported() {
    let (_t, base) = project();
    fs::write(base.join("src/x.rs"), "// REQ\u{3a} LLR-9999\nfn x() {}\n").unwrap();
    let e = engine(&base);
    e.scan(None, false).unwrap();
    assert_eq!(e.gaps().unwrap().code_refs_undefined, ["LLR-9999"]);
    assert!(
        errors(&base)
            .iter()
            .any(|m| m == "Code references undefined requirement 'LLR-9999' at src/x.rs:2"),
        "{:?}",
        errors(&base)
    );
    let (ok, out) = run(&base, &["check"]);
    assert!(!ok && out.contains("LLR-9999"), "{out}");
    let (_, out) = run(&base, &["gaps"]);
    assert!(
        out.contains("Code tags on undefined requirements:"),
        "{out}"
    );
}

/// TC-0054-05 — duplicate IDs in requirement files are an error.
// VERIFIES: LLR-0050
#[test]
fn duplicate_ids_are_reported() {
    let (_t, base) = project();
    let original = base.join("requirements/llr/LLR-0001.md");
    let copy = base.join("requirements/llr/LLR-0001-copy.md");
    fs::write(
        &copy,
        fs::read_to_string(&original)
            .unwrap()
            .replace("\"Low\"", "\"Other\""),
    )
    .unwrap();
    let msgs = errors(&base);
    assert!(
        msgs.iter().any(
            |m| m.contains("'LLR-0001' is defined in more than one file")
                && m.contains("LLR-0001.md")
                && m.contains("LLR-0001-copy.md")
        ),
        "{msgs:?}"
    );
}

/// TC-0054-06 — a failed commit leaves no open transaction (follow-up B1).
// VERIFIES: LLR-0050
#[test]
fn failed_commit_is_rolled_back() {
    let (_t, base) = project();
    implement(&base);
    let e = engine(&base); // no busy timeout: a locked commit fails at once
    e.scan(None, false).unwrap();

    // Another connection holds a read lock: the scan cannot commit.
    let reader = rusqlite::Connection::open(base.join(".req/cache.db")).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM requirements", [], |r| r.get(0))
        .unwrap();
    assert!(
        e.scan(None, false).is_err(),
        "commit must fail while locked"
    );
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);

    // No transaction is left open: the next scan and a fresh engine work.
    e.scan(None, false).unwrap();
    assert_eq!(e.coverage().unwrap().llr_implemented, 1);
    assert!(engine(&base).scan(None, false).is_ok());
}

/// TC-0054-07 — deprecated and rejected requirements need no refinement,
/// code or tests: they are no gaps and are not counted.
// VERIFIES: LLR-0050
#[test]
fn deprecated_requirements_need_no_implementation() {
    let (_t, base) = project();
    implement(&base);
    let e = engine(&base);
    e.create_requirement(
        RequirementType::Llr,
        "Retired",
        Some("HLR-0001"),
        RequirementStatus::Deprecated,
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Hlr,
        "Refused",
        None,
        RequirementStatus::Rejected,
    )
    .unwrap();
    e.scan(None, false).unwrap();
    let gaps = e.gaps().unwrap();
    assert!(gaps.llr_without_code.is_empty(), "{gaps:?}");
    assert!(gaps.hlr_without_llr.is_empty(), "{gaps:?}");
    let c = e.coverage().unwrap();
    assert_eq!(
        (c.hlr_total, c.llr_total, c.llr_implemented, c.llr_tested),
        (1, 1, 1, 1)
    );
    assert!(e.cache().get_llrs_without_tests().unwrap().is_empty());
    let (ok, out) = run(&base, &["--strict", "check"]);
    assert!(ok, "{out}");
}

/// TC-0054-08 — `scan --source <dir>` replaces only the references found
/// below that directory (follow-up review B6).
// VERIFIES: LLR-0050
#[test]
fn scan_of_one_directory_keeps_the_others() {
    let (_t, base) = project();
    implement(&base);
    let e = engine(&base);
    e.create_requirement(
        RequirementType::Llr,
        "Other",
        Some("HLR-0001"),
        RequirementStatus::Approved,
    )
    .unwrap();
    fs::create_dir_all(base.join("other")).unwrap();
    fs::write(
        base.join("other/b.rs"),
        "// REQ\u{3a} LLR-0002\nfn b() {}\n",
    )
    .unwrap();
    e.scan(None, false).unwrap();
    assert_eq!(e.coverage().unwrap().llr_implemented, 1);
    e.scan(Some(&base.join("other")), false).unwrap();
    assert_eq!(e.coverage().unwrap().llr_implemented, 2);
    // Rescanning the same directory under another spelling does not
    // duplicate its references.
    let before = e.cache().get_all_code_refs().unwrap().len();
    e.scan(Some(&base.join("src/../other")), false).unwrap();
    assert_eq!(e.cache().get_all_code_refs().unwrap().len(), before);
    // A full scan follows the configuration again.
    e.scan(None, false).unwrap();
    assert_eq!(e.coverage().unwrap().llr_implemented, 1);
}

/// TC-0054-09 — parallel `req check` runs wait for each other instead of
/// failing on the lock (follow-up review B7).
// VERIFIES: LLR-0050
#[test]
fn parallel_checks_wait_for_the_lock() {
    let (_t, base) = project();
    implement(&base);
    let runs: Vec<_> = (0..6)
        .map(|_| {
            let base = base.clone();
            std::thread::spawn(move || run(&base, &["check"]))
        })
        .collect();
    for r in runs {
        let (_, out) = r.join().unwrap();
        assert!(!out.to_lowercase().contains("locked"), "{out}");
    }
}

/// TC-0054-10 — with a relative `--base`, `scan --source` replaces the
/// references of a configured scan instead of duplicating them (follow-up
/// review 2, R1).
// VERIFIES: LLR-0050
#[test]
fn relative_base_does_not_duplicate_references() {
    let (t, base) = project();
    implement(&base);
    let name = base.file_name().unwrap().to_str().unwrap().to_string();
    let parent = base.parent().unwrap();
    let run_rel = |args: &[&str]| {
        let ok = Command::new(req_bin())
            .current_dir(parent)
            .args(["-b", &name])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "{args:?}");
    };
    run_rel(&["scan"]);
    let before = engine(&base).cache().get_all_code_refs().unwrap().len();
    run_rel(&["scan", "--source", &format!("{name}/src")]);
    assert_eq!(
        engine(&base).cache().get_all_code_refs().unwrap().len(),
        before
    );
    drop(t);
}

/// TC-0054-11 — reading commands show the repository state, not a stale
/// cache: after a parent changes, `gaps`, `trace`, `list` and `coverage`
/// (CLI and MCP) see it without a manual scan.
// VERIFIES: LLR-0050
#[test]
fn reading_commands_see_the_current_files() {
    use req_mcp::server::IdInput;
    use rmcp::handler::server::wrapper::Parameters;
    let (_t, base) = project();
    implement(&base);
    engine(&base).scan(None, false).unwrap();
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let text = fs::read_to_string(&hlr).unwrap();
    fs::write(&hlr, text.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
    fs::write(base.join("src/b.rs"), "// REQ\u{3a} LLR-0001\nfn b() {}\n").unwrap();

    let (_, gaps) = run(&base, &["gaps"]);
    assert!(gaps.contains("LLR-0001"), "{gaps}");
    let (_, trace) = run(&base, &["trace", "HLR-0001"]);
    assert!(trace.contains("Top v2"), "{trace}");
    let (_, list) = run(&base, &["list"]);
    assert!(list.contains("Top v2"), "{list}");
    let (_, trace) = run(&base, &["trace", "LLR-0001"]);
    // `b.rs` only: the separator is `\` on Windows.
    assert!(trace.contains("b.rs"), "{trace}");

    fs::write(&hlr, text.replace("title: \"Top\"", "title: \"Top v3\"")).unwrap();
    let server = ReqServer::new(engine(&base));
    let gaps = format!("{:?}", server.req_gaps().unwrap().content);
    assert!(gaps.contains("LLR-0001"), "{gaps}");
    let trace = server
        .req_trace(Parameters(IdInput {
            id: "HLR-0001".into(),
        }))
        .unwrap();
    assert!(format!("{:?}", trace.content).contains("Top v3"));
}
