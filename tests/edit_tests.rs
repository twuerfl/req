//! Tests for editing an existing requirement through the engine (LLR-0052,
//! TST-0056).

use req_engine::config::{Config, UpstreamSpec};
use req_engine::diff::DecisionKind;
use req_engine::{Error, ReqEngine, RequirementStatus, RequirementType, RequirementUpdate};
use std::fs;
use std::path::{Path, PathBuf};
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
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A Git project with HLR-0001, HLR-0002 (approved) and a draft LLR-0001
/// below HLR-0001, committed.
fn project(tmp: &TempDir) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(&base).unwrap();
    git(&base, &["init", "-q"]);
    fs::write(base.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&base, Some("p")).unwrap();
    let e = engine(&base);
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
        "Low",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    )
    .unwrap();
    commit(&base);
    base
}

fn commit(base: &Path) {
    git(base, &["add", "-A"]);
    git(base, &["commit", "-q", "--allow-empty", "-m", "step"]);
}

fn engine(base: &Path) -> ReqEngine {
    ReqEngine::open(base).unwrap()
}

fn file(base: &Path, rel: &str) -> PathBuf {
    base.join("requirements").join(rel)
}

fn update(
    base: &Path,
    id: &str,
    u: RequirementUpdate,
) -> req_engine::Result<req_engine::Requirement> {
    engine(base).update_requirement(id, &u)
}

/// TC-0056-01 — title, text, status and parents can each be changed alone.
// VERIFIES: LLR-0052
#[test]
fn fields_change_alone() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let before = engine(&base)
        .cache()
        .get_requirement("LLR-0001")
        .unwrap()
        .unwrap();

    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            title: Some("Low v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (r.title.as_str(), r.status, r.parents()),
        ("Low v2", before.status, vec!["HLR-0001"])
    );

    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            text: Some("## Description\n\nRamp.".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (r.title.as_str(), r.text.as_str()),
        ("Low v2", "## Description\n\nRamp.")
    );

    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            status: Some(RequirementStatus::Approved),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (r.status, r.text.as_str()),
        (RequirementStatus::Approved, "## Description\n\nRamp.")
    );

    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            parents: Some(vec!["HLR-0001".into(), "HLR-0002".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (r.parents(), r.title.as_str()),
        (vec!["HLR-0001", "HLR-0002"], "Low v2")
    );
    // The file reads back the same.
    let again = engine(&base);
    again.scan(None, false).unwrap();
    let read = again.cache().get_requirement("LLR-0001").unwrap().unwrap();
    assert_eq!(
        (read.title, read.text, read.status),
        (r.title, r.text, r.status)
    );
}

/// TC-0056-02 — unknown fields, CRLF and the rest of the file are kept;
/// `tool_version` is set.
// VERIFIES: LLR-0052
#[test]
fn file_stays_faithful() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let path = file(&base, "llr/LLR-0001.md");
    let original = fs::read_to_string(&path).unwrap();
    let crafted = original
        .replace("tool_version: ", "owner: \"brakes team\"\ntool_version: ")
        .replace(
            &format!("tool_version: {}", env!("CARGO_PKG_VERSION")),
            "tool_version: 0.0.9",
        )
        .replace('\n', "\r\n")
        + "\r\n## Description\r\n\r\nKeep me.\r\n";
    fs::write(&path, &crafted).unwrap();

    update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            title: Some("Renamed".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains("owner: \"brakes team\"\r\n"), "{after}");
    assert!(after.contains("title: \"Renamed\"\r\n"), "{after}");
    assert!(after.contains("Keep me.\r\n"), "{after}");
    assert!(
        after.contains(&format!("tool_version: {}\r\n", env!("CARGO_PKG_VERSION"))),
        "{after}"
    );
    assert!(
        !after.replace("\r\n", "").contains('\n'),
        "LF line endings appeared"
    );
    // Only the title and tool_version lines differ.
    let differ = crafted
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        (differ, crafted.lines().count()),
        (2, after.lines().count())
    );
}

/// TC-0056-03 — the four lifecycle transitions are accepted, others refused.
// VERIFIES: LLR-0052
#[test]
fn status_follows_the_lifecycle() {
    use RequirementStatus::{Approved, Deprecated, Draft, Rejected};
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let set = |id: &str, s| {
        update(
            &base,
            id,
            RequirementUpdate {
                status: Some(s),
                ..Default::default()
            },
        )
    };

    // HLR-0002: approved → draft and approved → … are checked on it.
    assert!(matches!(set("HLR-0002", Draft), Err(Error::Config(m)) if m.contains("lifecycle")));
    set("HLR-0002", Deprecated).unwrap();
    assert!(matches!(set("HLR-0002", Approved), Err(Error::Config(_))));
    assert!(matches!(set("HLR-0002", Draft), Err(Error::Config(_))));

    set("LLR-0001", Approved).unwrap();
    set("LLR-0001", Rejected).unwrap();
    assert!(matches!(set("LLR-0001", Approved), Err(Error::Config(_))));

    engine(&base)
        .create_requirement(RequirementType::Hlr, "Third", None, Draft)
        .unwrap();
    set("HLR-0003", Rejected).unwrap();
    engine(&base)
        .create_requirement(RequirementType::Hlr, "Fourth", None, Approved)
        .unwrap();
    set("HLR-0004", Rejected).unwrap();
}

/// TC-0056-04 — new parents get a hash, removed lose it, kept suspect
/// parents stay suspect; unknown or unsafe parents are refused.
// VERIFIES: LLR-0052
#[test]
fn parent_hashes_follow_the_parents() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    // HLR-0001 changes: LLR-0001 becomes suspect.
    update(
        &base,
        "HLR-0001",
        RequirementUpdate {
            title: Some("Top v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(engine(&base).gaps().unwrap().suspect, ["LLR-0001"]);
    let old_hash = engine(&base)
        .cache()
        .get_requirement("LLR-0001")
        .unwrap()
        .unwrap()
        .parent_hashes["HLR-0001"]
        .clone();

    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            parents: Some(vec!["HLR-0001".into(), "HLR-0002".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        r.parent_hashes["HLR-0001"], old_hash,
        "kept parent must keep its hash"
    );
    assert!(r.parent_hashes.contains_key("HLR-0002"));
    assert_eq!(
        engine(&base).gaps().unwrap().suspect,
        ["LLR-0001"],
        "still suspect"
    );

    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            parents: Some(vec!["HLR-0002".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(r.parent_hashes.keys().collect::<Vec<_>>(), ["HLR-0002"]);
    assert!(engine(&base).gaps().unwrap().suspect.is_empty());
    let text = fs::read_to_string(file(&base, "llr/LLR-0001.md")).unwrap();
    assert!(
        text.contains("parent: HLR-0002\n") && !text.contains("HLR-0001"),
        "{text}"
    );

    let before = fs::read_to_string(file(&base, "llr/LLR-0001.md")).unwrap();
    for bad in ["HLR-0099", "../x", "LLR-0001"] {
        let r = update(
            &base,
            "LLR-0001",
            RequirementUpdate {
                parents: Some(vec![bad.into()]),
                ..Default::default()
            },
        );
        assert!(r.is_err(), "{bad}: {r:?}");
    }
    assert_eq!(
        fs::read_to_string(file(&base, "llr/LLR-0001.md")).unwrap(),
        before
    );
}

/// TC-0056-05 — unknown IDs, upstream requirements and empty updates are
/// refused; no file changes.
// VERIFIES: LLR-0052
#[test]
fn refusals_change_nothing() {
    let tmp = TempDir::new().unwrap();
    // An upstream project SYS, pulled into p.
    let sys = tmp.path().join("sys");
    fs::create_dir_all(&sys).unwrap();
    git(&sys, &["init", "-q"]);
    fs::write(sys.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&sys, Some("sys")).unwrap();
    let cfg = Config::config_path(&sys);
    let mut c = Config::load(&cfg).unwrap();
    c.project_id = Some("SYS".into());
    c.save(&cfg).unwrap();
    engine(&sys)
        .create_requirement(
            RequirementType::Hlr,
            "Sys",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    commit(&sys);
    let base = project(&tmp);
    let cfg = Config::config_path(&base);
    let mut c = Config::load(&cfg).unwrap();
    c.project_id = Some("P".into());
    c.upstream = vec![UpstreamSpec {
        id: "SYS".into(),
        source: sys.to_string_lossy().into_owned(),
    }];
    c.save(&cfg).unwrap();
    engine(&base).pull(None, false).unwrap();

    let snapshot = || {
        let mut all: Vec<(PathBuf, String)> = walk(&base.join("requirements"));
        all.sort();
        all
    };
    let before = snapshot();
    let title = || RequirementUpdate {
        title: Some("x".into()),
        ..Default::default()
    };
    assert!(matches!(
        update(&base, "LLR-0099", title()),
        Err(Error::RequirementNotFound(_))
    ));
    assert!(matches!(
        update(&base, "SYS:HLR-0001", title()),
        Err(Error::ReadOnly(_))
    ));
    let same = RequirementUpdate {
        title: Some("Low".into()),
        status: Some(RequirementStatus::Draft),
        ..Default::default()
    };
    assert!(
        matches!(update(&base, "LLR-0001", same), Err(Error::Config(m)) if m.contains("changes nothing"))
    );
    assert!(matches!(
        update(&base, "LLR-0001", RequirementUpdate::default()),
        Err(Error::Config(_))
    ));
    assert_eq!(snapshot(), before);

    // An upstream requirement is a valid new parent.
    let r = update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            parents: Some(vec!["SYS:HLR-0001".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(r.parent_hashes.contains_key("SYS:HLR-0001"), "{r:?}");
}

fn walk(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            let text = fs::read_to_string(&path).unwrap();
            out.push((path, text));
        }
    }
    out
}

/// TC-0056-06 — changing a parent makes its child suspect and is a
/// decision (the MCP part is in `decision_tests::mcp_offers_no_confirm`).
// VERIFIES: LLR-0052
#[test]
fn consequences_follow_the_existing_rules() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    update(
        &base,
        "HLR-0001",
        RequirementUpdate {
            text: Some("Brake within 150 ms.".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(engine(&base).gaps().unwrap().suspect, ["LLR-0001"]);
    update(
        &base,
        "LLR-0001",
        RequirementUpdate {
            status: Some(RequirementStatus::Approved),
            ..Default::default()
        },
    )
    .unwrap();
    let kinds: Vec<(DecisionKind, String)> = engine(&base)
        .diff_against("HEAD")
        .unwrap()
        .decisions
        .into_iter()
        .map(|d| (d.kind, d.id))
        .collect();
    assert!(
        kinds.contains(&(DecisionKind::Changed, "HLR-0001".into())),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&(DecisionKind::Status, "LLR-0001".into())),
        "{kinds:?}"
    );
}
