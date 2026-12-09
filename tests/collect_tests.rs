//! Integration tests for downstream collect and coverage across levels
//! (LLR-0046).
// VERIFIES: TST-0049
//!
//! Source fixtures write tags as `REQ\u{3a}` so that scanning this repository
//! does not count them as real references.

use req_engine::bundle::PublishOptions;
use req_engine::config::{Config, DownstreamSpec, UpstreamSpec};
use req_engine::downstream::{copy_path, lock_path, read_lock};
use req_engine::upstream::file_hash;
use req_engine::{Error, MissingReason, ReqEngine, RequirementStatus, RequirementType, Severity};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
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

fn commit_all(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "step"]);
}

fn edit_config(base: &Path, f: impl FnOnce(&mut Config)) {
    let path = Config::config_path(base);
    let mut config = Config::load(&path).unwrap();
    f(&mut config);
    config.save(&path).unwrap();
}

fn engine(dir: &Path) -> ReqEngine {
    ReqEngine::open(dir).unwrap()
}

/// A Git node `ns` in `<tmp>/<ns lowercase>`, optionally pulling `up`.
fn node(tmp: &TempDir, ns: &str, up: Option<&str>) -> PathBuf {
    let dir = tmp.path().join(ns.to_lowercase());
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    fs::write(dir.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&dir, Some(&ns.to_lowercase())).unwrap();
    edit_config(&dir, |c| {
        c.project_id = Some(ns.into());
        if let Some(up) = up {
            c.upstream = vec![UpstreamSpec {
                id: up.into(),
                source: format!("../{}", up.to_lowercase()),
            }];
        }
    });
    if up.is_some() {
        engine(&dir).pull(None, false).unwrap();
    }
    dir
}

fn add(dir: &Path, kind: RequirementType, title: &str, parent: Option<&str>) -> String {
    engine(dir)
        .create_requirement(kind, title, parent, RequirementStatus::Approved)
        .unwrap()
        .id
}

/// Tag `id` in `src/` and, if `verified`, in `tests/`.
fn implement(dir: &Path, id: &str, verified: bool) {
    let name = id.to_lowercase().replace('-', "_");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join(format!("src/{name}.rs")),
        format!("// REQ\u{3a} {id}\nfn {name}() {{\n    let x = 1;\n}}\n"),
    )
    .unwrap();
    let test = dir.join(format!("tests/{name}.rs"));
    if verified {
        fs::write(
            &test,
            format!("// VERIFIES\u{3a} {id}\n#[test]\nfn t() {{}}\n"),
        )
        .unwrap();
    } else if test.exists() {
        fs::remove_file(&test).unwrap();
    }
}

fn publish(dir: &Path) {
    commit_all(dir);
    engine(dir).publish(&PublishOptions::default()).unwrap();
    commit_all(dir);
}

fn link_down(dir: &Path, down: &str) {
    edit_config(dir, |c| {
        c.downstream.push(DownstreamSpec {
            id: down.into(),
            bundle: format!("../{0}/.req/bundle/{1}.json", down.to_lowercase(), down),
        })
    });
}

fn collect(dir: &Path) -> Vec<req_engine::downstream::CollectResult> {
    let r = engine(dir).collect(None).unwrap();
    commit_all(dir);
    r
}

/// SYS with HLR-0001; COMP pulls SYS and refines it with LLR-0001
/// (implemented and verified), publishes; SYS declares COMP downstream.
fn two_levels(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let sys = node(tmp, "SYS", None);
    add(&sys, RequirementType::Hlr, "Braking", None);
    commit_all(&sys);
    let comp = node(tmp, "COMP", Some("SYS"));
    add(
        &comp,
        RequirementType::Llr,
        "Brake driver",
        Some("SYS:HLR-0001"),
    );
    implement(&comp, "LLR-0001", true);
    publish(&comp);
    link_down(&sys, "COMP");
    commit_all(&sys);
    (sys, comp)
}

fn messages(dir: &Path) -> Vec<(Severity, String)> {
    engine(dir)
        .validate()
        .unwrap()
        .into_iter()
        .map(|i| (i.severity, i.message))
        .collect()
}

fn config_error<T: std::fmt::Debug>(result: req_engine::Result<T>, needle: &str) {
    match result {
        Err(Error::Config(msg)) | Err(Error::Parse(msg)) => {
            assert!(msg.contains(needle), "{msg}")
        }
        other => panic!("expected an error containing '{needle}', got {other:?}"),
    }
}

/// TC-0049-01 — collect copies the bundle and records it in the lock.
// VERIFIES: LLR-0046
#[test]
fn collect_and_lock() {
    let tmp = TempDir::new().unwrap();
    let (sys, comp) = two_levels(&tmp);
    assert!(
        messages(&sys).iter().any(|(s, m)| *s == Severity::Warning
            && m.contains("'COMP' is configured but not collected"))
    );

    let results = collect(&sys);
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert!(!r.unchanged && !r.outdated_baseline && r.outdated_links.is_empty());
    let source = fs::read(comp.join(".req/bundle/COMP.json")).unwrap();
    let copy = copy_path(&sys, "COMP");
    assert_eq!(fs::read(&copy).unwrap(), source);
    let lock = read_lock(&sys).unwrap();
    assert_eq!(lock.downstream[0].hash, file_hash(&source));
    assert_eq!(lock.downstream[0].source, "../comp/.req/bundle/COMP.json");
    assert_eq!(
        lock.downstream[0].commit.as_deref(),
        Some(r.commit.as_deref().unwrap())
    );
    let lock_bytes = fs::read(lock_path(&sys)).unwrap();
    assert!(messages(&sys).is_empty(), "{:?}", messages(&sys));

    let again = engine(&sys).collect(Some("COMP")).unwrap();
    assert!(again[0].unchanged);
    assert_eq!(fs::read(lock_path(&sys)).unwrap(), lock_bytes);
    config_error(engine(&sys).collect(Some("NOPE")), "no [[downstream]]");

    // Modified, stray and unconfigured copies are errors.
    fs::write(&copy, b"{}").unwrap();
    assert!(
        messages(&sys)
            .iter()
            .any(|(s, m)| *s == Severity::Error && m.contains("COMP.json was modified"))
    );
    fs::write(&copy, &source).unwrap();
    fs::write(copy_path(&sys, "STRAY"), b"{}").unwrap();
    assert!(
        messages(&sys)
            .iter()
            .any(|(s, m)| *s == Severity::Error && m.contains("STRAY.json has no entry"))
    );
    fs::remove_file(copy_path(&sys, "STRAY")).unwrap();
    edit_config(&sys, |c| c.downstream.clear());
    assert!(messages(&sys).iter().any(|(s, m)| *s == Severity::Error
        && m.contains("'COMP' is in downstream.lock but not configured")));

    edit_config(&sys, |c| c.project_id = None);
    config_error(engine(&sys).collect(None), "project_id");
}

/// TC-0049-02 — bundles with a broken chain are rejected, nothing written.
// VERIFIES: LLR-0046
#[test]
fn broken_chains_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let (sys, comp) = two_levels(&tmp);
    let bundle = comp.join(".req/bundle/COMP.json");
    let original = fs::read_to_string(&bundle).unwrap();
    let rejected = |text: String, needle: &str| {
        fs::write(&bundle, text).unwrap();
        config_error(engine(&sys).collect(None), needle);
        assert!(!copy_path(&sys, "COMP").exists());
        assert!(!lock_path(&sys).exists());
    };

    rejected(
        original.replace("\"project_id\": \"COMP\"", "\"project_id\": \"OTHER\""),
        "bundle is for project_id \"OTHER\"",
    );
    rejected(
        original.replace("\"id\": \"SYS\"", "\"id\": \"ELSE\""),
        "does not trace to 'SYS'",
    );
    rejected(
        original.replace("\"SYS:HLR-0001\": \"", "\"SYS:HLR-0099\": \""),
        "refines SYS:HLR-0099, which does not exist",
    );
    rejected(
        original.replace(
            &format!("\"bundle_version\": {}", req_lib::BUNDLE_VERSION),
            "\"bundle_version\": 1",
        ),
        "unsupported bundle_version 1",
    );
    // The baseline claim is checked against this project's history: a
    // forged content hash or an unknown commit is a broken hash chain.
    let edit = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut v: serde_json::Value = serde_json::from_str(&original).unwrap();
        f(&mut v);
        serde_json::to_string_pretty(&v).unwrap() + "\n"
    };
    rejected(
        edit(&|v| v["upstream"][0]["content"] = "0".repeat(64).into()),
        "content hash of 'SYS' does not match commit",
    );
    rejected(
        edit(&|v| v["upstream"][0]["commit"] = "0".repeat(40).into()),
        "which is not in this repository (broken hash chain)",
    );
    // A pull from uncommitted changes cannot be verified: a warning only.
    fs::write(&bundle, edit(&|v| v["upstream"][0]["dirty"] = true.into())).unwrap();
    let r = engine(&sys).collect(None).unwrap();
    assert!(r[0].warnings[0].contains("cannot be verified"), "{r:?}");
    assert!(
        messages(&sys)
            .iter()
            .any(|(s, m)| *s == Severity::Warning && m.contains("cannot be verified"))
    );
    fs::remove_file(copy_path(&sys, "COMP")).unwrap();
    fs::remove_file(lock_path(&sys)).unwrap();

    fs::write(&bundle, original).unwrap();
    let r = engine(&sys).collect(None).unwrap();
    assert!(r[0].warnings.is_empty(), "{r:?}");
}

/// TC-0049-03 — outdated baselines and links are reported until the
/// downstream catches up.
// VERIFIES: LLR-0046
// VERIFIES: LLR-0053
#[test]
fn outdated_baselines_and_links() {
    let tmp = TempDir::new().unwrap();
    let (sys, comp) = two_levels(&tmp);
    collect(&sys);

    // A metadata-only change keeps the baseline current: SYS gets an LLR,
    // COMP catches up, then SYS re-confirms the LLR (only its
    // `parent_hashes` entry changes, as after an upstream change).
    add(
        &sys,
        RequirementType::Llr,
        "Brake control",
        Some("HLR-0001"),
    );
    commit_all(&sys);
    engine(&comp).pull(None, false).unwrap();
    publish(&comp);
    let r = &collect(&sys)[0];
    assert!(!r.outdated_baseline, "{r:?}");
    let llr = sys.join("requirements/llr/LLR-0001.md");
    let original = fs::read_to_string(&llr).unwrap();
    let recorded = engine(&sys)
        .cache()
        .get_requirement("LLR-0001")
        .unwrap()
        .unwrap()
        .parent_hashes["HLR-0001"]
        .clone();
    fs::write(&llr, original.replace(&recorded, "0123456789abcdef")).unwrap();
    commit_all(&sys);
    let r = &collect(&sys)[0];
    assert!(!r.outdated_baseline && r.outdated_links.is_empty(), "{r:?}");
    fs::write(&llr, original).unwrap();
    commit_all(&sys);

    // A new approved requirement: baseline outdated, links still current.
    add(&sys, RequirementType::Hlr, "Steering", None);
    commit_all(&sys);
    let r = &collect(&sys)[0];
    assert!(r.outdated_baseline && r.outdated_links.is_empty(), "{r:?}");

    // Changing the parent makes the link outdated.
    let file = sys.join("requirements/hlr/HLR-0001.md");
    let mut md = fs::read_to_string(&file).unwrap();
    md.push_str("\nThe vehicle shall brake within 2 s.\n");
    fs::write(&file, md).unwrap();
    commit_all(&sys);
    let r = &collect(&sys)[0];
    assert_eq!(
        r.outdated_links,
        [("COMP:LLR-0001".to_string(), "HLR-0001".to_string())]
    );
    let msgs = messages(&sys);
    assert!(msgs.iter().any(|(s, m)| *s == Severity::Warning
        && m == "COMP:LLR-0001 refines an outdated version of HLR-0001"));
    assert!(
        msgs.iter()
            .any(|(s, m)| *s == Severity::Warning && m.contains("outdated baseline of 'SYS'"))
    );
    let gaps = engine(&sys).gaps().unwrap();
    assert_eq!(gaps.outdated_link.len(), 1);
    assert_eq!(gaps.outdated_link[0].child, "COMP:LLR-0001");
    // The engine evaluates `--fail-on outdated` the same way (LLR-0053, TC-0057-02).
    let v = engine(&sys)
        .rule_violations(&[req_engine::engine::FailOnRule::Outdated], None)
        .unwrap();
    assert_eq!(v, ["outdated links: HLR-0001 → COMP:LLR-0001"]);
    let (ok, out) = run(&sys, &["check", "--fail-on", "outdated"]);
    assert!(
        !ok && out.contains("outdated links: HLR-0001 → COMP:LLR-0001"),
        "{out}"
    );

    // The downstream pulls, reviews, confirms and re-publishes.
    engine(&comp).pull(None, false).unwrap();
    engine(&comp).confirm("LLR-0001").unwrap();
    publish(&comp);
    let r = &collect(&sys)[0];
    assert!(!r.outdated_baseline && r.outdated_links.is_empty(), "{r:?}");
    assert!(engine(&sys).gaps().unwrap().outdated_link.is_empty());
    let (ok, out) = run(&sys, &["check", "--fail-on", "outdated"]);
    assert!(ok, "{out}");
}

/// TC-0049-04 — coverage across levels with paths and reasons.
// VERIFIES: LLR-0046
// VERIFIES: LLR-0053
// VERIFIES: LLR-0058
#[test]
fn coverage_across_levels() {
    let tmp = TempDir::new().unwrap();
    let (sys, comp) = two_levels(&tmp);
    // SYS: HLR-0002 refined locally by an implemented but unverified LLR,
    // HLR-0003 not refined, HLR-0004 with a deprecated child only.
    add(&sys, RequirementType::Hlr, "Local", None);
    let llr = add(&sys, RequirementType::Llr, "Local impl", Some("HLR-0002"));
    implement(&sys, &llr, false);
    add(&sys, RequirementType::Hlr, "Open", None);
    add(&sys, RequirementType::Hlr, "Retired", None);
    engine(&sys)
        .create_requirement(
            RequirementType::Llr,
            "Old",
            Some("HLR-0004"),
            RequirementStatus::Deprecated,
        )
        .unwrap();
    // COMP adds a second refinement of HLR-0001 that is not implemented.
    add(
        &comp,
        RequirementType::Llr,
        "Brake light",
        Some("SYS:HLR-0001"),
    );
    publish(&comp);
    collect(&sys);
    engine(&sys).scan(None, true).unwrap();

    let deep = engine(&sys).deep_coverage().unwrap();
    let reason = |id: &str| {
        deep[id]
            .missing
            .iter()
            .map(|m| m.reason)
            .collect::<Vec<_>>()
    };
    let paths = |id: &str| {
        deep[id]
            .missing
            .iter()
            .map(|m| m.path.join(" > "))
            .collect::<Vec<_>>()
    };
    assert!(!deep["HLR-0001"].covered);
    assert_eq!(paths("HLR-0001"), ["HLR-0001 > COMP:LLR-0002"]);
    assert_eq!(reason("HLR-0001"), [MissingReason::NotImplemented]);
    assert_eq!(reason("HLR-0002"), [MissingReason::NotVerified]);
    assert_eq!(paths("HLR-0003"), ["HLR-0003"]);
    assert_eq!(reason("HLR-0003"), [MissingReason::NotRefined]);
    assert_eq!(reason("HLR-0004"), [MissingReason::NotRefined]);
    // Fulfilment follows coverage across levels (LLR-0058, TC-0062-04).
    let f = engine(&sys).fulfilment().unwrap();
    assert_eq!(f["HLR-0001"].state, req_engine::Fulfilment::Partial);
    assert_eq!(f["HLR-0001"].reasons, ["not covered across levels"]);
    assert_eq!(
        f["HLR-0004"].state,
        req_engine::Fulfilment::Missing,
        "retired children do not count"
    );

    // COMP implements LLR-0002: HLR-0001 becomes covered.
    implement(&comp, "LLR-0002", true);
    publish(&comp);
    collect(&sys);
    let deep = engine(&sys).deep_coverage().unwrap();
    assert!(deep["HLR-0001"].covered && deep["HLR-0001"].missing.is_empty());
    let f = engine(&sys).fulfilment().unwrap();
    assert_eq!(
        f["HLR-0001"].state,
        req_engine::Fulfilment::Fulfilled,
        "{:?}",
        f["HLR-0001"]
    );

    let summary = engine(&sys).deep_summary().unwrap().unwrap();
    assert_eq!(summary.top_level, 4);
    assert_eq!(summary.covered, 1);
    assert_eq!(summary.downstream, ["COMP"]);
    let gaps = engine(&sys).gaps().unwrap();
    let missing: Vec<String> = gaps
        .not_covered
        .iter()
        .map(|m| m.path.join(" > "))
        .collect();
    assert_eq!(missing, ["HLR-0002 > LLR-0001", "HLR-0003", "HLR-0004"]);

    // A local requirement refined downstream needs no local code or tests.
    let mid = node(&tmp, "MID", Some("SYS"));
    let low = add(&mid, RequirementType::Llr, "Middle", Some("SYS:HLR-0001"));
    commit_all(&mid);
    assert_eq!(
        engine(&mid).gaps().unwrap().llr_without_code,
        [low.as_str()]
    );
    let leaf = node(&tmp, "LEAF", Some("MID"));
    add(
        &leaf,
        RequirementType::Llr,
        "Leaf",
        Some(&format!("MID:{low}")),
    );
    implement(&leaf, "LLR-0001", true);
    publish(&leaf);
    link_down(&mid, "LEAF");
    commit_all(&mid);
    // Without tests until the refinement is collected (LLR-0053, TC-0057-01).
    assert!(
        engine(&mid)
            .requirements_without_tests()
            .unwrap()
            .contains(&low)
    );
    collect(&mid);
    assert!(
        !engine(&mid)
            .requirements_without_tests()
            .unwrap()
            .contains(&low)
    );
    let gaps = engine(&mid).gaps().unwrap();
    assert!(gaps.llr_without_code.is_empty(), "{gaps:?}");
    let (_, out) = run(&mid, &["gaps"]);
    assert!(!out.contains("without test coverage"), "{out}");
}

/// TC-0049-05 — collected requirements appear in the trace.
// VERIFIES: LLR-0046
#[test]
fn trace_shows_downstream_children() {
    let tmp = TempDir::new().unwrap();
    let (sys, _comp) = two_levels(&tmp);
    collect(&sys);
    let tree = engine(&sys).trace_tree("HLR-0001").unwrap();
    assert!(
        tree.contains("children:") && tree.contains("COMP:LLR-0001"),
        "{tree}"
    );
    let child = engine(&sys).trace_tree("COMP:LLR-0001").unwrap();
    assert!(
        child.contains("Brake driver") && child.contains("parent: HLR-0001"),
        "{child}"
    );
}

/// TC-0049-06 — a four-level chain TOP → SYS → SUB → COMP.
// VERIFIES: LLR-0046
#[test]
fn four_levels() {
    let tmp = TempDir::new().unwrap();
    let top = node(&tmp, "TOP", None);
    add(&top, RequirementType::Hlr, "Vehicle", None);
    commit_all(&top);
    let sys = node(&tmp, "SYS", Some("TOP"));
    add(&sys, RequirementType::Llr, "System", Some("TOP:HLR-0001"));
    commit_all(&sys);
    let sub = node(&tmp, "SUB", Some("SYS"));
    add(
        &sub,
        RequirementType::Llr,
        "Subsystem",
        Some("SYS:LLR-0001"),
    );
    commit_all(&sub);
    let comp = node(&tmp, "COMP", Some("SUB"));
    add(
        &comp,
        RequirementType::Llr,
        "Component",
        Some("SUB:LLR-0001"),
    );
    implement(&comp, "LLR-0001", true);
    publish(&comp);

    let chain = [(&sub, "COMP"), (&sys, "SUB"), (&top, "SYS")];
    for (dir, down) in chain {
        link_down(dir, down);
        commit_all(dir);
    }
    let republish = || {
        for (dir, _) in chain {
            collect(dir);
            if *dir != top {
                publish(dir);
            }
        }
    };
    republish();
    let summary = engine(&top).deep_summary().unwrap().unwrap();
    assert_eq!((summary.top_level, summary.covered), (1, 1));
    assert!(engine(&top).gaps().unwrap().not_covered.is_empty());
    assert!(messages(&top).is_empty(), "{:?}", messages(&top));

    // COMP drops its test: TOP sees the full path down to the leaf.
    implement(&comp, "LLR-0001", false);
    publish(&comp);
    republish();
    let gaps = engine(&top).gaps().unwrap();
    assert_eq!(gaps.not_covered.len(), 1);
    assert_eq!(
        gaps.not_covered[0].path,
        ["HLR-0001", "SYS:LLR-0001", "SUB:LLR-0001", "COMP:LLR-0001"]
    );
    assert_eq!(gaps.not_covered[0].reason, MissingReason::NotVerified);
    let summary = engine(&top).deep_summary().unwrap().unwrap();
    assert_eq!(summary.covered, 0);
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

/// TC-0049-07 — `req collect`, coverage and gaps on the CLI; `req_collect`
/// via MCP.
// VERIFIES: LLR-0046
#[test]
fn cli_and_mcp_collect() {
    use req_mcp::server::{CollectInput, ReqServer};
    use rmcp::handler::server::wrapper::Parameters;

    let tmp = TempDir::new().unwrap();
    let (sys, _comp) = two_levels(&tmp);
    add(&sys, RequirementType::Hlr, "Open", None);
    let (ok, out) = run(&sys, &["collect"]);
    assert!(ok, "{out}");
    assert!(out.contains("COMP: 1 requirements"), "{out}");
    let (ok, out) = run(&sys, &["--format", "json", "collect"]);
    assert!(ok, "{out}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json[0]["unchanged"], true);

    let (ok, out) = run(&sys, &["coverage"]);
    assert!(ok, "{out}");
    assert!(out.contains("Across levels (with COMP):"), "{out}");
    assert!(out.contains("Covered:     1 (50.0%)"), "{out}");
    let (ok, out) = run(&sys, &["--format", "json", "coverage"]);
    assert!(ok, "{out}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["across_levels"]["top_level"], 2);
    let (_, out) = run(&sys, &["gaps"]);
    assert!(out.contains("Not covered across levels:"), "{out}");
    assert!(out.contains("  - HLR-0002: not refined"), "{out}");

    let server = ReqServer::new(ReqEngine::open(&sys).unwrap());
    let result = server
        .req_collect(Parameters(CollectInput {
            id: Some("COMP".into()),
        }))
        .unwrap();
    let text = format!("{:?}", result.content);
    assert!(text.contains("COMP"), "{text}");
}
