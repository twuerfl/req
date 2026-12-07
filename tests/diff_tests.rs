//! Integration tests for the diff-based check (LLR-0042).
// VERIFIES: TST-0045

use req_engine::diff::{RequirementDiff, diff_requirements, validate_ref};
use req_engine::{ReqEngine, Requirement, RequirementStatus, RequirementType};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn git(base: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(base)
        .args([
            "-c",
            "user.name=req-test",
            "-c",
            "user.email=req-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit_all(base: &Path) {
    git(base, &["add", "-A"]);
    git(base, &["commit", "-q", "-m", "baseline"]);
}

/// Initialised project inside a fresh Git repository.
fn setup(tmp: &TempDir) -> ReqEngine {
    git(tmp.path(), &["init", "-q"]);
    fs::write(tmp.path().join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(tmp.path(), Some("diff")).unwrap();
    ReqEngine::open(tmp.path()).unwrap()
}

fn create(
    engine: &ReqEngine,
    t: RequirementType,
    title: &str,
    parent: Option<&str>,
    status: RequirementStatus,
) -> Requirement {
    engine.create_requirement(t, title, parent, status).unwrap()
}

fn edit_file(engine: &ReqEngine, req: &Requirement, from: &str, to: &str) {
    let path = engine.requirement_path(req);
    let content = fs::read_to_string(&path).unwrap();
    assert!(content.contains(from), "{from:?} not in {content}");
    fs::write(&path, content.replacen(from, to, 1)).unwrap();
}

fn req(id: &str, status: RequirementStatus) -> Requirement {
    let t = if id.starts_with("HLR") {
        RequirementType::Hlr
    } else {
        RequirementType::Llr
    };
    let mut r = Requirement::new(id.to_string(), t, format!("{id} title"));
    r.status = status;
    r
}

/// TC-0045-01 — a draft → approved change is a status transition and an approval.
// VERIFIES: LLR-0042
#[test]
fn status_transition_is_listed_as_approval() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = create(
        &engine,
        RequirementType::Hlr,
        "H",
        None,
        RequirementStatus::Approved,
    );
    let llr = create(
        &engine,
        RequirementType::Llr,
        "L",
        Some(&hlr.id),
        RequirementStatus::Draft,
    );
    commit_all(tmp.path());
    edit_file(&engine, &llr, "status: draft", "status: approved");

    let diff = engine.diff_against("HEAD").unwrap();
    assert_eq!(diff.base_ref, "HEAD");
    assert_eq!(diff.status_transitions.len(), 1, "{diff:?}");
    let t = &diff.status_transitions[0];
    assert_eq!(
        (t.id.as_str(), t.from, t.to),
        (
            "LLR-0001",
            RequirementStatus::Draft,
            RequirementStatus::Approved
        )
    );
    assert_eq!(diff.approvals, vec!["LLR-0001"]);
    assert!(diff.changed_approved.is_empty(), "{diff:?}");
    assert!(diff.added.is_empty() && diff.removed.is_empty());
}

/// TC-0045-02 — added, removed and changed approved requirements; a
/// `parent_hashes`-only change is not a content change.
// VERIFIES: LLR-0042
#[test]
fn added_removed_and_changed_requirements() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = create(
        &engine,
        RequirementType::Hlr,
        "Parent",
        None,
        RequirementStatus::Approved,
    );
    let llr1 = create(
        &engine,
        RequirementType::Llr,
        "Kept",
        Some(&hlr.id),
        RequirementStatus::Approved,
    );
    let llr2 = create(
        &engine,
        RequirementType::Llr,
        "Gone",
        Some(&hlr.id),
        RequirementStatus::Draft,
    );
    commit_all(tmp.path());

    let llr3 = create(
        &engine,
        RequirementType::Llr,
        "New",
        Some(&hlr.id),
        RequirementStatus::Approved,
    );
    fs::remove_file(engine.requirement_path(&llr2)).unwrap();
    edit_file(&engine, &hlr, "title: \"Parent\"", "title: \"Parent v2\"");
    let hash = llr1.parent_hashes[&hlr.id].clone();
    edit_file(&engine, &llr1, &hash, "0000000000000000");

    let diff = engine.diff_against("HEAD").unwrap();
    assert_eq!(diff.changed_approved, vec![hlr.id.clone()], "{diff:?}");
    assert_eq!(diff.removed.len(), 1);
    assert_eq!(
        (diff.removed[0].id.as_str(), diff.removed[0].status),
        (llr2.id.as_str(), RequirementStatus::Draft)
    );
    assert_eq!(diff.added.len(), 1);
    assert_eq!(
        (diff.added[0].id.as_str(), diff.added[0].status),
        (llr3.id.as_str(), RequirementStatus::Approved)
    );
    assert_eq!(diff.approvals, vec![llr3.id.clone()]);
    assert!(diff.status_transitions.is_empty());

    // Text and parent changes count as well.
    let mut a = req("LLR-0001", RequirementStatus::Approved);
    a.parent = Some("HLR-0001".into());
    let mut text = a.clone();
    text.text = "changed".into();
    let mut parent = a.clone();
    parent.parent = Some("HLR-0002".into());
    let mut crlf = a.clone();
    crlf.text = a.text.replace('\n', "\r\n");
    assert_eq!(
        diff_requirements(&[a.clone()], &[text])
            .changed_approved
            .len(),
        1
    );
    assert_eq!(
        diff_requirements(&[a.clone()], &[parent])
            .changed_approved
            .len(),
        1
    );
    assert!(diff_requirements(&[a], &[crlf]).changed_approved.is_empty());
}

/// TC-0045-03 — changed tracked and new untracked source files are listed;
/// requirement files and non-source files are not.
// VERIFIES: LLR-0042
#[test]
fn changed_source_files_are_listed() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    let engine = setup(&tmp);
    let hlr = create(
        &engine,
        RequirementType::Hlr,
        "H",
        None,
        RequirementStatus::Draft,
    );
    fs::create_dir_all(base.join("src")).unwrap();
    fs::write(base.join("src/lib.rs"), "fn a() {}\n").unwrap();
    fs::write(base.join("src/keep.rs"), "fn k() {}\n").unwrap();
    fs::write(base.join("notes.txt"), "a\n").unwrap();
    commit_all(base);

    fs::write(base.join("src/lib.rs"), "fn b() {}\n").unwrap();
    fs::write(base.join("src/new.py"), "x = 1\n").unwrap();
    fs::write(base.join("notes.txt"), "b\n").unwrap();
    fs::write(base.join("other.md"), "# x\n").unwrap();
    edit_file(&engine, &hlr, "status: draft", "status: approved");

    let diff = engine.diff_against("HEAD").unwrap();
    assert_eq!(diff.source_files_changed, vec!["src/lib.rs", "src/new.py"]);
    assert!(diff.approval_with_code());
}

/// TC-0045-04 — `approval-with-code` needs both approvals and source changes.
// VERIFIES: LLR-0042
#[test]
fn approval_with_code_rule() {
    let mut d = RequirementDiff::default();
    assert!(!d.approval_with_code());
    d.approvals = vec!["LLR-0001".into()];
    assert!(!d.approval_with_code());
    d.source_files_changed = vec!["src/lib.rs".into()];
    assert!(d.approval_with_code());
    d.approvals.clear();
    assert!(!d.approval_with_code());
}

/// TC-0045-05 — lists are sorted independent of input order; the CLI JSON
/// output contains the diff and the validation issues.
// VERIFIES: LLR-0042
#[test]
fn diff_is_deterministic_and_available_as_json() {
    use RequirementStatus::{Approved, Draft};
    let old = vec![
        req("LLR-0003", Draft),
        req("LLR-0001", Draft),
        req("LLR-0009", Approved),
        req("LLR-0007", Draft),
    ];
    let new = vec![
        req("LLR-0008", Approved),
        req("LLR-0003", Approved),
        req("LLR-0002", Approved),
        req("LLR-0001", Approved),
    ];
    let a = diff_requirements(&old, &new);
    let mut old_rev = old.clone();
    old_rev.reverse();
    let mut new_rev = new.clone();
    new_rev.reverse();
    assert_eq!(a, diff_requirements(&old_rev, &new_rev));
    let ids = |v: Vec<&str>| v.into_iter().map(String::from).collect::<Vec<_>>();
    assert_eq!(
        a.approvals,
        ids(vec!["LLR-0001", "LLR-0002", "LLR-0003", "LLR-0008"])
    );
    let t: Vec<_> = a.status_transitions.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(t, vec!["LLR-0001", "LLR-0003"]);
    let r: Vec<_> = a.removed.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(r, vec!["LLR-0007", "LLR-0009"]);
    let n: Vec<_> = a.added.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(n, vec!["LLR-0002", "LLR-0008"]);

    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = create(
        &engine,
        RequirementType::Hlr,
        "H",
        None,
        RequirementStatus::Draft,
    );
    commit_all(tmp.path());
    edit_file(&engine, &hlr, "status: draft", "status: approved");
    drop(engine);

    run(tmp.path(), &["scan"]);
    let (ok, out) = run(tmp.path(), &["check", "--diff", "HEAD", "--format", "json"]);
    assert!(ok, "{out}");
    let json: serde_json::Value = serde_json::from_str(&out).expect(&out);
    assert_eq!(json["diff"]["base_ref"], "HEAD");
    assert_eq!(json["diff"]["status_transitions"][0]["from"], "draft");
    assert_eq!(json["diff"]["status_transitions"][0]["to"], "approved");
    assert_eq!(json["diff"]["approvals"][0], "HLR-0001");
    assert!(json["issues"].is_array(), "{json}");
    let (_, again) = run(tmp.path(), &["check", "--diff", "HEAD", "--format", "json"]);
    assert_eq!(out, again);
}

/// TC-0045-06 — unknown references and references that look like options are
/// rejected without being passed to git as an option.
// VERIFIES: LLR-0042
#[test]
fn invalid_references_are_rejected() {
    assert!(validate_ref("").is_err());
    assert!(validate_ref("-x").is_err());
    assert!(validate_ref("--output=x").is_err());
    assert!(validate_ref("origin/main").is_ok());

    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    create(
        &engine,
        RequirementType::Hlr,
        "H",
        None,
        RequirementStatus::Draft,
    );
    commit_all(tmp.path());

    let err = engine.diff_against("no-such-ref").unwrap_err().to_string();
    assert!(err.contains("unknown Git reference"), "{err}");
    let target = tmp.path().join("leak.txt");
    let opt = format!("--output={}", target.display());
    assert!(engine.diff_against(&opt).is_err());
    assert!(!target.exists());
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

/// TC-0045-07 — `--fail-on` turns suspect links and approval-with-code into a
/// failing exit code; plain `check` stays green; the MCP tool reports the diff.
// VERIFIES: LLR-0042
#[test]
fn cli_fail_on_rules() {
    use req_mcp::server::{DiffInput, ReqServer};
    use rmcp::handler::server::wrapper::Parameters;

    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    {
        let engine = setup(&tmp);
        let hlr = create(
            &engine,
            RequirementType::Hlr,
            "Parent",
            None,
            RequirementStatus::Approved,
        );
        let llr = create(
            &engine,
            RequirementType::Llr,
            "Child",
            Some(&hlr.id),
            RequirementStatus::Draft,
        );
        commit_all(base);
        edit_file(&engine, &hlr, "title: \"Parent\"", "title: \"Parent v2\"");
        edit_file(&engine, &llr, "status: draft", "status: approved");
    }
    run(base, &["scan"]);

    let (ok, out) = run(base, &["check"]);
    assert!(ok, "suspect links only warn by default: {out}");
    let (ok, out) = run(base, &["check", "--fail-on", "suspect"]);
    assert!(!ok, "{out}");
    assert!(out.contains("suspect links: LLR-0001"), "{out}");

    let (ok, out) = run(base, &["check", "--fail-on", "approval-with-code"]);
    assert!(!ok, "{out}");
    assert!(out.contains("requires --diff"), "{out}");

    let (ok, out) = run(
        base,
        &["check", "--diff", "HEAD", "--fail-on", "approval-with-code"],
    );
    assert!(ok, "no source change yet: {out}");
    assert!(out.contains("status   LLR-0001: draft → approved"), "{out}");
    assert!(out.contains("HLR-0001 (approved requirement)"), "{out}");

    fs::create_dir_all(base.join("src")).unwrap();
    fs::write(base.join("src/lib.rs"), "fn a() {}\n").unwrap();
    let (ok, out) = run(
        base,
        &[
            "check",
            "--diff",
            "HEAD",
            "--fail-on",
            "suspect,approval-with-code",
        ],
    );
    assert!(!ok, "{out}");
    assert!(out.contains("approval with code: LLR-0001"), "{out}");
    assert!(out.contains("suspect links: LLR-0001"), "{out}");

    let server = ReqServer::new(ReqEngine::open(base).unwrap());
    let result = server
        .req_diff(Parameters(DiffInput {
            git_ref: "HEAD".into(),
        }))
        .unwrap();
    let text = format!("{:?}", result.content);
    assert!(text.contains("src/lib.rs"), "{text}");
}

/// TC-0045-08 — Git access is read-only and local: one helper, a fixed list
/// of read-only subcommands, nothing that writes or contacts a remote.
// VERIFIES: LLR-0042
#[test]
fn git_access_is_read_only_and_local() {
    use req_engine::diff::READ_ONLY_GIT_COMMANDS;
    assert_eq!(
        READ_ONLY_GIT_COMMANDS,
        [
            "diff",
            "log",
            "ls-files",
            "ls-tree",
            "merge-base",
            "rev-parse",
            "show",
            "status"
        ]
    );
    for forbidden in [
        "fetch",
        "pull",
        "push",
        "clone",
        "remote",
        "ls-remote",
        "submodule",
        "commit",
        "add",
        "checkout",
        "reset",
        "merge",
        "rebase",
        "tag",
        "config",
        "gc",
        "update-ref",
    ] {
        assert!(!READ_ONLY_GIT_COMMANDS.contains(&forbidden), "{forbidden}");
    }
    // Only the helper in diff.rs starts git (git2 is used read-only for blame).
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("req_engine/src");
    let mut spawners = Vec::new();
    for entry in walk(&src) {
        let text = std::fs::read_to_string(&entry).unwrap();
        if text.contains(concat!("Command::new(", "\"git\")")) {
            spawners.push(entry.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    assert_eq!(spawners, ["diff.rs"]);
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out.sort();
    out
}
