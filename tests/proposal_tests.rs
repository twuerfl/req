//! Tests for change proposals: engine (LLR-0060, TST-0064), MCP server
//! (LLR-0061, TST-0065) and CLI (LLR-0062, TST-0066).

use req_engine::diff::DecisionKind;
use req_engine::engine::FailOnRule;
use req_engine::proposals::ProposedChange;
use req_engine::{Error, ReqEngine, RequirementStatus, RequirementType};
use req_mcp::server::{CheckInput, ListInput, ProposeInput, ReqServer};
use req_view::LineKind;
use rmcp::handler::server::wrapper::Parameters;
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

/// HLR-0001 and HLR-0002 (approved); LLR-0001 (draft) below HLR-0001 with
/// a text; TST-0001 below LLR-0001. Committed.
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
        "Ramp",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    )
    .unwrap();
    let text = "## Description\n\nThe pressure shall reach its target within 100 ms.\n\nKept line.";
    e.update_requirement(
        "LLR-0001",
        &req_engine::RequirementUpdate {
            text: Some(text.into()),
            ..Default::default()
        },
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Tst,
        "Ramp tests",
        Some("LLR-0001"),
        RequirementStatus::Approved,
    )
    .unwrap();
    git(&base, &["add", "-A"]);
    git(&base, &["commit", "-q", "-m", "init"]);
    base
}

fn engine(base: &Path) -> ReqEngine {
    ReqEngine::open(base).unwrap()
}

fn change() -> ProposedChange {
    ProposedChange {
        text: Some(
            "## Description\n\nThe pressure shall reach its target within 150 ms.\n\nKept line."
                .into(),
        ),
        status: Some(RequirementStatus::Approved),
        parents: Some(vec!["HLR-0001".into(), "HLR-0002".into()]),
        ..Default::default()
    }
}

fn requirement_files(base: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![base.join("requirements")];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((p.clone(), fs::read_to_string(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// TC-0064-01 — a proposal stores the change; the target stays; bad
/// proposals are refused.
// VERIFIES: LLR-0060
#[test]
fn proposing_changes_nothing_but_the_proposal() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let before = requirement_files(&base);
    let p = engine(&base)
        .propose_change("LLR-0001", &change(), "150 ms per HLR review", "mcp")
        .unwrap();
    assert_eq!(
        (
            p.name.as_str(),
            p.target.as_str(),
            p.origin.as_str(),
            p.stale
        ),
        ("LLR-0001-1", "LLR-0001", "mcp", false)
    );
    assert_eq!(p.change, change());
    let file = fs::read_to_string(base.join(".req/proposals/LLR-0001-1.md")).unwrap();
    assert!(
        file.contains("rationale: 150 ms per HLR review") && file.contains("within 150 ms"),
        "{file}"
    );
    assert_eq!(
        requirement_files(&base),
        before,
        "the target does not change"
    );
    let second = engine(&base)
        .propose_change(
            "LLR-0001",
            &ProposedChange {
                title: Some("Ramp v2".into()),
                ..Default::default()
            },
            "clearer",
            "cli",
        )
        .unwrap();
    assert_eq!(second.name, "LLR-0001-2");

    let e = engine(&base);
    let title = ProposedChange {
        title: Some("x".into()),
        ..Default::default()
    };
    assert!(matches!(
        e.propose_change("LLR-0099", &title, "r", "mcp"),
        Err(Error::RequirementNotFound(_))
    ));
    assert!(matches!(
        e.propose_change("SYS:HLR-0001", &title, "r", "mcp"),
        Err(Error::ReadOnly(_))
    ));
    assert!(
        e.propose_change("LLR-0001", &ProposedChange::default(), "r", "mcp")
            .is_err()
    );
    assert!(
        e.propose_change("LLR-0001", &title, "  ", "mcp").is_err(),
        "a rationale is required"
    );
    let back = ProposedChange {
        status: Some(RequirementStatus::Draft),
        ..Default::default()
    };
    assert!(
        e.propose_change("HLR-0001", &back, "r", "mcp").is_err(),
        "lifecycle is checked"
    );
    assert_eq!(e.proposals().unwrap().len(), 2);
}

/// TC-0064-02 — the preview and the diff of `req_view`.
// VERIFIES: LLR-0060
#[test]
fn preview_and_diff() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let e = engine(&base);
    let p = e.propose_change("LLR-0001", &change(), "r", "mcp").unwrap();
    let (old, new) = e.proposal_preview(&p.name).unwrap();
    assert_eq!(
        (old.status, new.status),
        (RequirementStatus::Draft, RequirementStatus::Approved)
    );
    let d = req_view::diff(&old, &new);
    let fields: Vec<(String, String, String)> = d
        .fields
        .iter()
        .map(|f| (f.field.clone(), f.old.clone(), f.new.clone()))
        .collect();
    assert_eq!(
        fields,
        [
            ("status".into(), "draft".into(), "approved".into()),
            ("parents".into(), String::new(), "HLR-0002".into())
        ]
    );
    assert_eq!(d.text.len(), 1, "one hunk");
    let hunk = &d.text[0];
    let removed = hunk.iter().find(|l| l.kind == LineKind::Removed).unwrap();
    let added = hunk.iter().find(|l| l.kind == LineKind::Added).unwrap();
    assert!(
        removed
            .segments
            .iter()
            .any(|(c, s)| *c && s.contains("100")),
        "{removed:?}"
    );
    assert!(
        added.segments.iter().any(|(c, s)| *c && s.contains("150")),
        "{added:?}"
    );
    assert!(
        added
            .segments
            .iter()
            .any(|(c, s)| !*c && s.contains("within")),
        "unchanged words are not marked"
    );
    assert!(
        hunk.iter().any(|l| l.kind == LineKind::Context
            && l.segments.iter().any(|(_, s)| s.contains("Kept line")))
    );
}

/// TC-0064-03 — accept applies and removes, reject removes, stale needs
/// an override.
// VERIFIES: LLR-0060
#[test]
fn accept_reject_and_stale() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let p = engine(&base)
        .propose_change("LLR-0001", &change(), "r", "mcp")
        .unwrap();
    let r = engine(&base).accept_proposal(&p.name, false).unwrap();
    assert_eq!(
        (r.status, r.parents()),
        (RequirementStatus::Approved, vec!["HLR-0001", "HLR-0002"])
    );
    assert!(r.text.contains("150 ms"));
    assert!(!base.join(".req/proposals/LLR-0001-1.md").exists());
    assert_eq!(
        engine(&base).gaps().unwrap().suspect,
        ["TST-0001"],
        "the child is suspect"
    );
    let decisions: Vec<(DecisionKind, String)> = engine(&base)
        .diff_against("HEAD")
        .unwrap()
        .decisions
        .into_iter()
        .map(|d| (d.kind, d.id))
        .collect();
    assert!(
        decisions.contains(&(DecisionKind::Status, "LLR-0001".into())),
        "{decisions:?}"
    );

    // Reject: the proposal goes, the requirement stays.
    let before = requirement_files(&base);
    let p = engine(&base)
        .propose_change(
            "HLR-0002",
            &ProposedChange {
                title: Some("Other v2".into()),
                ..Default::default()
            },
            "r",
            "mcp",
        )
        .unwrap();
    engine(&base).reject_proposal(&p.name).unwrap();
    assert_eq!(requirement_files(&base), before);
    assert!(engine(&base).proposals().unwrap().is_empty());

    // Stale: the target changes after the proposal.
    let p = engine(&base)
        .propose_change(
            "HLR-0002",
            &ProposedChange {
                title: Some("Other v3".into()),
                ..Default::default()
            },
            "r",
            "mcp",
        )
        .unwrap();
    engine(&base)
        .update_requirement(
            "HLR-0002",
            &req_engine::RequirementUpdate {
                text: Some("Changed meanwhile.".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(engine(&base).proposal(&p.name).unwrap().stale);
    assert!(
        matches!(engine(&base).accept_proposal(&p.name, false), Err(Error::Config(m)) if m.contains("stale"))
    );
    let r = engine(&base).accept_proposal(&p.name, true).unwrap();
    assert_eq!(
        (r.title.as_str(), r.text.as_str()),
        ("Other v3", "Changed meanwhile.")
    );
    assert!(matches!(
        engine(&base).reject_proposal("../x-1"),
        Err(Error::InvalidIdFormat(_))
    ));
}

fn text(result: rmcp::model::CallToolResult) -> String {
    result.content[0].as_text().unwrap().text.clone()
}

/// TC-0065-01/03 — proposing through MCP; MCP returns what the engine and
/// the CLI report.
// VERIFIES: LLR-0061
#[test]
fn mcp_proposals_and_read_parity() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    let before = requirement_files(&base);
    let server = ReqServer::new(engine(&base));
    let out = server
        .req_propose_change(Parameters(ProposeInput {
            id: "LLR-0001".into(),
            title: None,
            text: change().text,
            status: Some("approved".into()),
            parents: None,
            rationale: "150 ms".into(),
        }))
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(out)).unwrap();
    assert_eq!(
        (v["name"].as_str(), v["origin"].as_str()),
        (Some("LLR-0001-1"), Some("mcp"))
    );
    assert_eq!(v["diff"]["fields"][0]["field"], "status");
    let list: serde_json::Value =
        serde_json::from_str(&text(server.req_proposals().unwrap())).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(list[0]["diff"]["text"].is_array());
    assert_eq!(requirement_files(&base), before, "no requirement changed");

    // Read parity.
    let gaps: serde_json::Value = serde_json::from_str(&text(server.req_gaps().unwrap())).unwrap();
    let e = engine(&base);
    assert_eq!(
        gaps["llr_without_tests"],
        serde_json::json!(e.requirements_without_tests().unwrap())
    );
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let t = fs::read_to_string(&hlr).unwrap();
    fs::write(&hlr, t.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
    let check: serde_json::Value = serde_json::from_str(&text(
        server
            .req_check(Parameters(CheckInput {
                fail_on: Some(vec!["suspect".into()]),
                diff: None,
            }))
            .unwrap(),
    ))
    .unwrap();
    let e = engine(&base);
    e.scan(None, false).unwrap();
    assert_eq!(
        check["violations"],
        serde_json::json!(e.rule_violations(&[FailOnRule::Suspect], None).unwrap())
    );
    assert_eq!(check["violations"][0], "suspect links: LLR-0001");
    let plain: serde_json::Value = serde_json::from_str(&text(
        server.req_check(Parameters(CheckInput::default())).unwrap(),
    ))
    .unwrap();
    assert!(plain.is_array(), "without fail_on the result stays a list");
    assert!(
        server
            .req_check(Parameters(CheckInput {
                fail_on: Some(vec!["nonsense".into()]),
                diff: None
            }))
            .is_err()
    );
    let list: serde_json::Value = serde_json::from_str(&text(
        server
            .req_list(Parameters(ListInput {
                r#type: None,
                status: None,
            }))
            .unwrap(),
    ))
    .unwrap();
    let states = e.fulfilment().unwrap();
    for item in list.as_array().unwrap() {
        let id = item["id"].as_str().unwrap();
        assert_eq!(
            item["fulfilment"],
            serde_json::to_value(&states[id]).unwrap(),
            "{id}"
        );
    }
}

fn req_bin() -> PathBuf {
    let exe = if cfg!(windows) { "req.exe" } else { "req" };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/debug")
        .join(exe)
}

fn run(base: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(req_bin())
        .env("NO_COLOR", "1")
        .args(args)
        .arg("--base")
        .arg(base)
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

/// TC-0066-01/02/03 — the CLI lists, shows, accepts, rejects and approves.
// VERIFIES: LLR-0062
#[test]
fn cli_review_of_proposals() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    engine(&base)
        .propose_change("LLR-0001", &change(), "150 ms per review", "mcp")
        .unwrap();
    engine(&base)
        .propose_change(
            "HLR-0002",
            &ProposedChange {
                title: Some("Other v2".into()),
                ..Default::default()
            },
            "clearer",
            "mcp",
        )
        .unwrap();

    let (ok, out) = run(&base, &["proposals"]);
    assert!(
        ok && out.contains("LLR-0001-1  LLR-0001 from mcp") && out.contains("150 ms per review"),
        "{out}"
    );
    let (ok, out) = run(&base, &["-f", "json", "proposals"]);
    assert!(ok, "{out}");
    let list: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);

    let (ok, out) = run(&base, &["proposal", "show", "LLR-0001-1"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("status: draft → approved") && out.contains("parents: + HLR-0002"),
        "{out}"
    );
    assert!(
        out.contains("-The pressure shall reach its target within 100 ms."),
        "{out}"
    );
    assert!(
        out.contains("+The pressure shall reach its target within 150 ms."),
        "{out}"
    );
    let (ok, out) = run(&base, &["-f", "json", "proposal", "show", "LLR-0001-1"]);
    assert!(ok, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let e = engine(&base);
    let (old, new) = e.proposal_preview("LLR-0001-1").unwrap();
    assert_eq!(
        v["diff"],
        serde_json::to_value(req_view::diff(&old, &new)).unwrap()
    );
    let (ok, _) = run(&base, &["-f", "json", "proposal", "accept", "LLR-0001-1"]);
    assert!(!ok, "accept has no JSON output");

    // Stale until forced; reject keeps the requirement.
    let hlr2 = base.join("requirements/hlr/HLR-0002.md");
    let t = fs::read_to_string(&hlr2).unwrap();
    fs::write(&hlr2, t.clone() + "\nChanged meanwhile.\n").unwrap();
    let (ok, out) = run(&base, &["proposal", "accept", "HLR-0002-1"]);
    assert!(!ok && out.contains("stale"), "{out}");
    let (ok, out) = run(&base, &["proposal", "accept", "HLR-0002-1", "--force"]);
    assert!(ok, "{out}");
    let (ok, out) = run(&base, &["proposal", "accept", "LLR-0001-1"]);
    assert!(ok, "{out}");
    engine(&base)
        .propose_change(
            "HLR-0001",
            &ProposedChange {
                title: Some("x".into()),
                ..Default::default()
            },
            "r",
            "mcp",
        )
        .unwrap();
    let before = requirement_files(&base);
    let (ok, out) = run(&base, &["proposal", "reject", "HLR-0001-1"]);
    assert!(ok, "{out}");
    assert_eq!(requirement_files(&base), before);

    // Approve: drafts only.
    engine(&base)
        .create_requirement(
            RequirementType::Llr,
            "New",
            Some("HLR-0002"),
            RequirementStatus::Draft,
        )
        .unwrap();
    let (ok, out) = run(&base, &["approve", "LLR-0002"]);
    assert!(ok && out.contains("LLR-0002 approved"), "{out}");
    let (ok, out) = run(&base, &["approve", "LLR-0002"]);
    assert!(!ok && out.contains("not draft"), "{out}");
}
