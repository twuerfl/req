//! Tests for the evaluations shared by all clients in the engine
//! (LLR-0053, TST-0057). Downstream refinement, `outdated` and `unapproved`
//! are checked in `collect_tests` and `approval_tests`, where those
//! situations are set up.

use req_engine::engine::FailOnRule;
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use std::fs;
use std::path::Path;
use std::process::Command;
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
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// TC-0057-01/02 — requirements without tests; `suspect` and
/// `approval-with-code` give a violation exactly when their condition holds.
// VERIFIES: LLR-0053
#[test]
fn engine_evaluates_tests_gap_and_rules() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    git(base, &["init", "-q"]);
    fs::write(base.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(base, Some("p")).unwrap();
    let e = ReqEngine::open(base).unwrap();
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
        RequirementStatus::Draft,
    )
    .unwrap();
    git(base, &["add", "-A"]);
    git(base, &["commit", "-q", "-m", "init"]);

    let e = ReqEngine::open(base).unwrap();
    e.scan(None, false).unwrap();
    assert_eq!(e.requirements_without_tests().unwrap(), ["LLR-0001"]);
    let all = [FailOnRule::Suspect, FailOnRule::ApprovalWithCode];
    let diff = e.diff_against("HEAD").unwrap();
    assert!(e.rule_violations(&all, Some(&diff)).unwrap().is_empty());

    // A changed parent: suspect.
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let text = fs::read_to_string(&hlr).unwrap();
    fs::write(&hlr, text.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
    // An approval together with a source change: approval with code.
    let llr = base.join("requirements/llr/LLR-0001.md");
    let text = fs::read_to_string(&llr).unwrap();
    fs::write(&llr, text.replace("status: draft", "status: approved")).unwrap();
    fs::create_dir_all(base.join("src")).unwrap();
    fs::write(base.join("src/a.rs"), "fn a() {}\n").unwrap();

    let e = ReqEngine::open(base).unwrap();
    e.scan(None, false).unwrap();
    let diff = e.diff_against("HEAD").unwrap();
    let v = e.rule_violations(&all, Some(&diff)).unwrap();
    assert_eq!(v.len(), 2, "{v:?}");
    assert_eq!(v[0], "suspect links: LLR-0001");
    assert!(
        v[1].starts_with("approval with code: LLR-0001 approved while 1 source file(s) changed"),
        "{v:?}"
    );
    // Without a diff, approval-with-code cannot apply.
    assert_eq!(e.rule_violations(&all, None).unwrap().len(), 1);
}
