//! Integration tests for approval evidence (LLR-0047).
// VERIFIES: TST-0050

use req_engine::approvals::{approvers, evaluate};
use req_engine::bundle::{ApprovalInput, PublishOptions, read_bundle};
use req_engine::config::Config;
use req_engine::{
    ApprovalFinding, ApprovalRange, Error, HostChange, RangeCommit, ReqEngine, RequirementStatus,
    RequirementType, Review, Severity,
};
use req_host::{Host, HostApi, Retry, fetch, repository_from_url};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=req-test",
            "-c",
            "user.email=req-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, msg: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

fn review(user: &str, state: &str) -> Review {
    Review {
        user: user.into(),
        state: state.into(),
    }
}

fn change(commit: &str, request: Option<&str>, author: &str, reviews: Vec<Review>) -> HostChange {
    HostChange {
        commit: commit.into(),
        change: request.map(str::to_string),
        title: "Title".into(),
        author: Some(author.into()),
        reviews,
        merged_by: request.map(|_| "carol".to_string()),
        merged_at: request.map(|_| "2026-12-01T10:00:00Z".to_string()),
    }
}

/// TC-0050-01 — the latest review per reviewer counts.
// VERIFIES: LLR-0047
#[test]
fn review_reduction() {
    let reviews = vec![
        review("zoe", "APPROVED"),
        review("bob", "APPROVED"),
        review("bob", "COMMENTED"),
        review("ann", "APPROVED"),
        review("ann", "CHANGES_REQUESTED"),
        review("max", "CHANGES_REQUESTED"),
        review("max", "approved"),
        review("eve", "APPROVED"),
        review("eve", "DISMISSED"),
    ];
    assert_eq!(approvers(&reviews), ["bob", "max", "zoe"]);
    assert!(approvers(&[]).is_empty());
}

/// TC-0050-02 — findings per change.
// VERIFIES: LLR-0047
#[test]
fn evaluation() {
    let direct = evaluate(&change("a", None, "alice", vec![]));
    assert_eq!(direct.findings, [ApprovalFinding::NoReview]);
    let none = evaluate(&change(
        "b",
        Some("#1"),
        "alice",
        vec![review("bob", "COMMENTED")],
    ));
    assert_eq!(none.findings, [ApprovalFinding::NotApproved]);
    let own = evaluate(&change(
        "c",
        Some("#2"),
        "alice",
        vec![review("alice", "APPROVED")],
    ));
    assert_eq!(own.findings, [ApprovalFinding::SelfApproved]);
    assert_eq!(own.approvers, ["alice"]);
    let ok = evaluate(&change(
        "d",
        Some("#3"),
        "alice",
        vec![review("alice", "APPROVED"), review("bob", "APPROVED")],
    ));
    assert!(ok.findings.is_empty());
    assert_eq!(ok.approvers, ["alice", "bob"]);
    assert_eq!(ok.merged_by.as_deref(), Some("carol"));
}

struct Repo {
    _tmp: TempDir,
    dir: PathBuf,
    /// Commit recorded in the first bundle.
    base: String,
    /// Merge commit of the feature branch.
    merge: String,
    /// Direct commit on main.
    direct: String,
}

/// main: init (bundle published for it) → commit adding only the bundle →
/// merge of a two-commit feature branch → direct commit.
fn repo() -> Repo {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    fs::write(dir.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&dir, Some("bms")).unwrap();
    let path = Config::config_path(&dir);
    let mut config = Config::load(&path).unwrap();
    config.project_id = Some("BMS".into());
    config.save(&path).unwrap();
    ReqEngine::open(&dir)
        .unwrap()
        .create_requirement(
            RequirementType::Hlr,
            "Top",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    let base = commit(&dir, "init");
    ReqEngine::open(&dir)
        .unwrap()
        .publish(&PublishOptions::default())
        .unwrap();
    commit(&dir, "chore: bundle");

    git(&dir, &["checkout", "-q", "-b", "feature"]);
    fs::write(dir.join("a.txt"), "a").unwrap();
    commit(&dir, "feature 1");
    fs::write(dir.join("b.txt"), "b").unwrap();
    commit(&dir, "feature 2");
    git(&dir, &["checkout", "-q", "main"]);
    git(
        &dir,
        &[
            "-c",
            "user.name=req-test",
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge feature",
            "feature",
        ],
    );
    let merge = git(&dir, &["rev-parse", "HEAD"]);
    fs::write(dir.join("c.txt"), "c").unwrap();
    let direct = commit(&dir, "hotfix");
    Repo {
        _tmp: tmp,
        dir,
        base,
        merge,
        direct,
    }
}

fn engine(dir: &Path) -> ReqEngine {
    ReqEngine::open(dir).unwrap()
}

/// TC-0050-03 — the commit range.
// VERIFIES: LLR-0047
#[test]
fn commit_range() {
    let r = repo();
    let range = engine(&r.dir).approval_range(None, None).unwrap();
    assert_eq!(range.from.as_deref(), Some(r.base.as_str()));
    assert_eq!(range.to, r.direct);
    let commits: Vec<&str> = range.commits.iter().map(|c| c.commit.as_str()).collect();
    assert_eq!(commits, [r.merge.as_str(), r.direct.as_str()]);
    assert_eq!(range.commits[1].subject, "hotfix");
    assert_eq!(range.commits[1].author, "req-test");

    let since = engine(&r.dir).approval_range(Some(&r.merge), None).unwrap();
    assert_eq!(since.commits.len(), 1);

    // Right after a merge the range ends at the merge commit, not at the
    // last commit of the merged branch (first-parent content commit).
    git(&r.dir, &["checkout", "-q", "--detach", &r.merge]);
    let at_merge = engine(&r.dir).approval_range(Some(&r.base), None).unwrap();
    assert_eq!(at_merge.to, r.merge);
    let commits: Vec<&str> = at_merge.commits.iter().map(|c| c.commit.as_str()).collect();
    assert_eq!(commits, [r.merge.as_str()]);
    git(&r.dir, &["checkout", "-q", "main"]);

    git(&r.dir, &["checkout", "-q", "-b", "side", &r.base]);
    fs::write(r.dir.join("d.txt"), "d").unwrap();
    let side = commit(&r.dir, "side");
    git(&r.dir, &["checkout", "-q", "main"]);
    match engine(&r.dir).approval_range(Some(&side), None) {
        Err(Error::Git(msg)) => assert!(msg.contains("is not an ancestor"), "{msg}"),
        other => panic!("expected an ancestor error, got {other:?}"),
    }
    assert!(engine(&r.dir).approval_range(Some("-x"), None).is_err());

    // Without a committed bundle the start must be given.
    fs::remove_file(r.dir.join(".req/bundle/BMS.json")).unwrap();
    commit(&r.dir, "drop bundle");
    match engine(&r.dir).approval_range(None, None) {
        Err(Error::Config(msg)) => assert!(msg.contains("--since"), "{msg}"),
        other => panic!("expected a --since error, got {other:?}"),
    }
}

fn input(range: ApprovalRange, merge: &str, direct: &str) -> ApprovalInput {
    ApprovalInput {
        host: "github".into(),
        repository: "o/r".into(),
        changes: vec![
            change(merge, Some("#15"), "alice", vec![review("bob", "APPROVED")]),
            change(direct, None, "req-test", vec![]),
        ],
        range,
    }
}

fn publish(
    dir: &Path,
    approvals: ApprovalInput,
) -> req_engine::Result<req_engine::bundle::PublishResult> {
    engine(dir).publish(&PublishOptions {
        approvals: Some(approvals),
        ..Default::default()
    })
}

/// TC-0050-04 — publish records the approvals and reports findings.
// VERIFIES: LLR-0047
// VERIFIES: LLR-0053
#[test]
fn publish_with_approvals() {
    let r = repo();
    let range = engine(&r.dir).approval_range(None, None).unwrap();
    let first = publish(&r.dir, input(range.clone(), &r.merge, &r.direct)).unwrap();
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);
    assert_eq!(first.approval_findings.len(), 1);
    assert!(first.approval_findings[0].contains("no review (direct push)"));
    let (bundle, _) = read_bundle(&first.path).unwrap();
    let approvals = bundle.approvals.unwrap();
    assert_eq!(approvals.from.as_deref(), Some(r.base.as_str()));
    assert_eq!(approvals.to, r.direct);
    assert_eq!(approvals.changes[0].change.as_deref(), Some("#15"));
    assert_eq!(approvals.changes[0].approvers, ["bob"]);
    assert!(approvals.changes[0].findings.is_empty());
    assert_eq!(approvals.changes[1].findings, [ApprovalFinding::NoReview]);
    let again = publish(&r.dir, input(range.clone(), &r.merge, &r.direct)).unwrap();
    assert!(again.unchanged);

    // Findings are warnings of `req check` and fail `--fail-on unapproved`.
    assert!(
        engine(&r.dir)
            .validate()
            .unwrap()
            .iter()
            .any(|i| i.severity == Severity::Warning && i.message.contains("direct push"))
    );
    let (ok, out) = run(&r.dir, &["check", "--fail-on", "unapproved"]);
    assert!(!ok && out.contains("unapproved changes:"), "{out}");
    // The engine evaluates the rule the same way (LLR-0053, TC-0057-02).
    let v = engine(&r.dir)
        .rule_violations(&[req_engine::engine::FailOnRule::Unapproved], None)
        .unwrap();
    assert!(
        v.len() == 1 && v[0].starts_with("unapproved changes:"),
        "{v:?}"
    );

    // Another end commit or other commits are refused.
    let mut wrong_end = input(range.clone(), &r.merge, &r.direct);
    wrong_end.range.to = r.merge.clone();
    match publish(&r.dir, wrong_end) {
        Err(Error::Config(msg)) => assert!(msg.contains("approval range ends at"), "{msg}"),
        other => panic!("expected a range error, got {other:?}"),
    }
    let mut missing = input(range.clone(), &r.merge, &r.direct);
    missing.range.commits.remove(0);
    missing.changes.remove(0);
    match publish(&r.dir, missing) {
        Err(Error::Config(msg)) => assert!(msg.contains("does not match"), "{msg}"),
        other => panic!("expected a history error, got {other:?}"),
    }
    let mut short = input(range.clone(), &r.merge, &r.direct);
    short.changes.remove(0);
    match publish(&r.dir, short) {
        Err(Error::Config(msg)) => assert!(msg.contains("does not cover"), "{msg}"),
        other => panic!("expected a coverage error, got {other:?}"),
    }

    // A range that does not start at the previous bundle is reported.
    let later = engine(&r.dir).approval_range(Some(&r.merge), None).unwrap();
    let mut gap = input(later, &r.merge, &r.direct);
    gap.changes.remove(0);
    let result = publish(&r.dir, gap).unwrap();
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("previous bundle")),
        "{:?}",
        result.warnings
    );
}

/// Fake host API: canned responses by path (a list is answered in order,
/// its last entry repeating), records the requested paths.
struct FakeApi {
    responses: RefCell<HashMap<String, Vec<Value>>>,
    requested: RefCell<Vec<String>>,
}

impl FakeApi {
    fn new(responses: Vec<(&str, Value)>) -> Self {
        Self::sequence(responses.into_iter().map(|(k, v)| (k, vec![v])).collect())
    }

    fn sequence(responses: Vec<(&str, Vec<Value>)>) -> Self {
        Self {
            responses: RefCell::new(
                responses
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
            requested: RefCell::new(Vec::new()),
        }
    }
}

impl HostApi for FakeApi {
    fn get(&self, path: &str) -> Result<Value, String> {
        self.requested.borrow_mut().push(path.to_string());
        let mut responses = self.responses.borrow_mut();
        let answers = responses
            .get_mut(path)
            .ok_or_else(|| format!("unexpected request {path}"))?;
        Ok(if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers[0].clone()
        })
    }
}

/// One lookup per commit, no waiting.
fn once() -> Retry {
    Retry {
        attempts: 1,
        delay: Duration::ZERO,
    }
}

fn range_of(commits: &[&str]) -> ApprovalRange {
    ApprovalRange {
        from: Some("start".into()),
        to: commits.last().unwrap().to_string(),
        commits: commits
            .iter()
            .map(|c| RangeCommit {
                commit: c.to_string(),
                subject: format!("subject {c}"),
                author: "Dev".into(),
            })
            .collect(),
    }
}

/// TC-0050-05 — GitHub adapter against recorded responses.
// VERIFIES: LLR-0047
#[test]
fn github_adapter() {
    // Page 1 of the reviews is full (100 comments), page 2 holds a later
    // CHANGES_REQUESTED that revokes bob's approval: nothing is cut off.
    let mut page1: Vec<serde_json::Value> = (0..99)
        .map(|_| json!({ "user": { "login": "eve" }, "state": "COMMENTED" }))
        .collect();
    page1.insert(
        0,
        json!({ "user": { "login": "bob" }, "state": "APPROVED" }),
    );
    let api = FakeApi::new(vec![
        (
            "repos/o/r/commits/aaa/pulls",
            json!([
                { "number": 7, "title": "Draft", "user": { "login": "x" }, "merged_at": null },
                { "number": 8, "title": "Feature", "user": { "login": "alice" },
                  "merged_at": "2026-12-01T10:00:00Z", "merge_commit_sha": "aaa" }
            ]),
        ),
        (
            "repos/o/r/pulls/8",
            json!({ "merged_by": { "login": "carol" } }),
        ),
        (
            "repos/o/r/pulls/8/reviews?per_page=100&page=1",
            json!(page1),
        ),
        (
            "repos/o/r/pulls/8/reviews?per_page=100&page=2",
            json!([{ "user": { "login": "bob" }, "state": "CHANGES_REQUESTED" }]),
        ),
        ("repos/o/r/commits/bbb/pulls", json!([])),
        (
            "repos/o/r/commits/ccc/pulls",
            json!([{ "number": 9, "title": "Rebased", "user": { "login": "dan" },
                     "merged_at": "2026-12-02T10:00:00Z", "merge_commit_sha": "zzz" }]),
        ),
        (
            "repos/o/r/pulls/9/commits?per_page=100&page=1",
            json!([{ "sha": "yyy" }, { "sha": "ccc" }]),
        ),
        ("repos/o/r/pulls/9", json!({ "merged_by": null })),
        ("repos/o/r/pulls/9/reviews?per_page=100&page=1", json!([])),
        // A merged PR that does not contain the commit is not taken.
        (
            "repos/o/r/commits/ddd/pulls",
            json!([{ "number": 10, "title": "Other", "user": { "login": "dan" },
                     "merged_at": "2026-12-03T10:00:00Z", "merge_commit_sha": "xxx" }]),
        ),
        (
            "repos/o/r/pulls/10/commits?per_page=100&page=1",
            json!([{ "sha": "xxx" }]),
        ),
    ]);
    let changes = fetch(
        &api,
        Host::GitHub,
        "o/r",
        &range_of(&["aaa", "bbb", "ccc", "ddd"]),
        once(),
    )
    .unwrap();
    let a = &changes[0];
    assert_eq!(a.change.as_deref(), Some("#8"));
    assert_eq!(a.title, "Feature");
    assert_eq!(a.author.as_deref(), Some("alice"));
    assert_eq!(a.merged_by.as_deref(), Some("carol"));
    assert_eq!(a.merged_at.as_deref(), Some("2026-12-01T10:00:00Z"));
    assert_eq!(a.reviews.len(), 101);
    assert_eq!(evaluate(a).findings, [ApprovalFinding::NotApproved]);
    let b = &changes[1];
    assert_eq!(b.change, None);
    assert_eq!(b.title, "subject bbb");
    assert_eq!(b.author.as_deref(), Some("Dev"));
    assert_eq!(changes[2].change.as_deref(), Some("#9"));
    assert_eq!(
        evaluate(&changes[2]).findings,
        [ApprovalFinding::NotApproved]
    );
    assert_eq!(changes[3].change, None, "PR #10 does not contain ddd");
    assert_eq!(evaluate(&changes[3]).findings, [ApprovalFinding::NoReview]);
}

/// TC-0050-05 — a commit the host links to its request only after a delay
/// is looked up again instead of being reported as a direct push.
// VERIFIES: LLR-0047
#[test]
fn delayed_request_association_is_retried() {
    let pr = json!([{ "number": 1, "title": "Rebased", "user": { "login": "alice" },
                      "merged_at": "2026-12-06T19:20:40Z", "merge_commit_sha": "eee" }]);
    let responses = || {
        vec![
            (
                "repos/o/r/commits/eee/pulls",
                vec![json!([]), json!([]), pr.clone()],
            ),
            (
                "repos/o/r/pulls/1",
                vec![json!({ "merged_by": { "login": "alice" } })],
            ),
            (
                "repos/o/r/pulls/1/reviews?per_page=100&page=1",
                vec![json!([])],
            ),
        ]
    };
    let retry = Retry {
        attempts: 4,
        delay: Duration::ZERO,
    };
    let api = FakeApi::sequence(responses());
    let changes = fetch(&api, Host::GitHub, "o/r", &range_of(&["eee"]), retry).unwrap();
    assert_eq!(changes[0].change.as_deref(), Some("#1"));
    assert_eq!(api.requested.borrow().len(), 5); // 3 lookups + PR + reviews

    // A single lookup would have reported a direct push.
    let api = FakeApi::sequence(responses());
    let changes = fetch(&api, Host::GitHub, "o/r", &range_of(&["eee"]), once()).unwrap();
    assert_eq!(changes[0].change, None);
    // A real direct push costs exactly the configured number of lookups.
    let api = FakeApi::new(vec![("repos/o/r/commits/eee/pulls", json!([]))]);
    fetch(&api, Host::GitHub, "o/r", &range_of(&["eee"]), retry).unwrap();
    assert_eq!(api.requested.borrow().len(), 4);
    assert_eq!(Retry::default().attempts, 4);
}

/// TC-0050-06 — GitLab adapter against recorded responses.
// VERIFIES: LLR-0047
#[test]
fn gitlab_adapter() {
    let api = FakeApi::new(vec![
        (
            "projects/grp%2Fsub%2Fproj/repository/commits/ddd/merge_requests",
            json!([
                { "iid": 3, "state": "opened", "title": "Open" },
                { "iid": 4, "state": "merged", "title": "Squashed", "squash_commit_sha": "ddd",
                  "author": { "username": "alice" }, "merge_user": { "username": "bob" },
                  "merged_at": "2026-12-03T10:00:00Z" }
            ]),
        ),
        (
            "projects/grp%2Fsub%2Fproj/merge_requests/4/approvals",
            json!({ "approved_by": [ { "user": { "username": "alice" } },
                                     { "user": { "username": "bob" } } ] }),
        ),
    ]);
    let changes = fetch(
        &api,
        Host::GitLab,
        "grp/sub/proj",
        &range_of(&["ddd"]),
        once(),
    )
    .unwrap();
    let c = &changes[0];
    assert_eq!(c.change.as_deref(), Some("!4"));
    assert_eq!(c.author.as_deref(), Some("alice"));
    assert_eq!(c.merged_by.as_deref(), Some("bob"));
    assert_eq!(evaluate(c).approvers, ["alice", "bob"]);
    assert!(evaluate(c).findings.is_empty());
}

/// TC-0050-07 — network access stays outside the qualified core.
// VERIFIES: LLR-0047
#[test]
fn network_stays_outside_the_core() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for krate in ["req_engine", "req_mcp", "req_lib"] {
        let manifest = fs::read_to_string(root.join(krate).join("Cargo.toml")).unwrap();
        for dep in ["reqwest", "ureq", "hyper", "curl", "req_host"] {
            assert!(!manifest.contains(dep), "{krate} must not depend on {dep}");
        }
    }
    for entry in fs::read_dir(root.join("req_engine/src")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let src = fs::read_to_string(&path).unwrap();
            for program in ["\"gh\"", "\"glab\""] {
                assert!(!src.contains(program), "{} runs {program}", path.display());
            }
        }
    }

    for (url, expected) in [
        ("https://github.com/twuerfl/req.git", Some("twuerfl/req")),
        ("git@github.com:twuerfl/req.git", Some("twuerfl/req")),
        (
            "ssh://git@gitlab.example.com/grp/sub/proj",
            Some("grp/sub/proj"),
        ),
        ("https://gitlab.com/grp/proj/\n", Some("grp/proj")),
        ("https://github.com/onlyowner", None),
    ] {
        assert_eq!(repository_from_url(url).as_deref(), expected, "{url}");
    }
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

/// TC-0050-08 — CLI surface.
// VERIFIES: LLR-0047
#[test]
fn cli_surface() {
    let r = repo();
    let (ok, out) = run(
        &r.dir,
        &["approvals", "--host", "github", "--since", "HEAD"],
    );
    assert!(!ok && out.contains("use --repo"), "{out}");
    let (ok, out) = run(&r.dir, &["publish", "--since", "HEAD"]);
    assert!(!ok && out.contains("--approvals"), "{out}");
    let (ok, out) = run(&r.dir, &["publish", "--help"]);
    assert!(ok && out.contains("--approvals <HOST>"), "{out}");
}
