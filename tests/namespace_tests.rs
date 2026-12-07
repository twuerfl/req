//! Integration tests for namespaced requirement IDs (LLR-0043).
//!
//! Tags in generated source are split with `concat!` so that scanning this
//! repository does not pick them up as real tags.
// VERIFIES: TST-0046

use req_engine::config::Config;
use req_engine::{Error, ReqEngine, Requirement, RequirementStatus, RequirementType, Severity};
use req_lib::namespace::{
    canonical_id, canonicalize_requirement, foreign_namespace, is_valid_namespace, qualify_id,
    qualify_requirement, split_namespace,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn set_project_id(base: &Path, id: Option<&str>) {
    let path = Config::config_path(base);
    let mut config = Config::load(&path).unwrap();
    config.project_id = id.map(str::to_string);
    config.save(&path).unwrap();
}

/// Project with HLR-0001 and LLR-0001 (approved, LLR → HLR) and the given namespace.
fn setup(tmp: &TempDir, project_id: Option<&str>) -> ReqEngine {
    ReqEngine::init(tmp.path(), Some("ns")).unwrap();
    set_project_id(tmp.path(), project_id);
    let engine = ReqEngine::open(tmp.path()).unwrap();
    let hlr = engine
        .create_requirement(RequirementType::Hlr, "H", None, RequirementStatus::Approved)
        .unwrap();
    engine
        .create_requirement(
            RequirementType::Llr,
            "L",
            Some(&hlr.id),
            RequirementStatus::Approved,
        )
        .unwrap();
    engine
}

fn write_src(base: &Path, content: &str) {
    fs::create_dir_all(base.join("src")).unwrap();
    fs::write(base.join("src/lib.rs"), content).unwrap();
}

fn set_parent(engine: &ReqEngine, id: &str, parent: &str) {
    let req = engine.cache().get_requirement(id).unwrap().unwrap();
    let path = engine.requirement_path(&req);
    let content = fs::read_to_string(&path).unwrap();
    let old = format!("parent: {}", req.parent.as_deref().unwrap());
    assert!(content.contains(&old), "{content}");
    fs::write(
        &path,
        content.replacen(&old, &format!("parent: {parent}"), 1),
    )
    .unwrap();
}

fn messages(engine: &ReqEngine) -> Vec<(Severity, String)> {
    engine
        .validate()
        .unwrap()
        .into_iter()
        .map(|i| (i.severity, i.message))
        .collect()
}

/// TC-0046-01 — splitting, canonicalising and qualifying IDs.
// VERIFIES: LLR-0043
#[test]
fn split_canonical_and_qualify() {
    assert_eq!(split_namespace("BMS:LLR-0007"), (Some("BMS"), "LLR-0007"));
    assert_eq!(split_namespace("LLR-0007"), (None, "LLR-0007"));
    assert_eq!(split_namespace("bms:LLR-0007"), (None, "bms:LLR-0007"));
    assert_eq!(split_namespace("BMS:"), (None, "BMS:"));

    let local = Some("BMS");
    assert_eq!(canonical_id("BMS:LLR-0007", local), "LLR-0007");
    assert_eq!(canonical_id("SYS:HLR-0001", local), "SYS:HLR-0001");
    assert_eq!(canonical_id("LLR-0007", local), "LLR-0007");
    assert_eq!(canonical_id("BMS:LLR-0007", None), "BMS:LLR-0007");
    assert_eq!(qualify_id("LLR-0007", local), "BMS:LLR-0007");
    assert_eq!(qualify_id("SYS:HLR-0001", local), "SYS:HLR-0001");
    assert_eq!(qualify_id("LLR-0007", None), "LLR-0007");
    assert_eq!(foreign_namespace("SYS:HLR-0001", local), Some("SYS"));
    assert_eq!(foreign_namespace("BMS:HLR-0001", local), None);
    assert_eq!(foreign_namespace("HLR-0001", local), None);

    let mut r = Requirement::new("LLR-0002".into(), RequirementType::Llr, "x".into());
    r.set_parents(vec!["HLR-0001".into(), "SYS:HLR-0009".into()]);
    r.parent_hashes.insert("HLR-0001".into(), "h".into());
    qualify_requirement(&mut r, local);
    assert_eq!(r.id, "BMS:LLR-0002");
    assert_eq!(r.parents(), vec!["BMS:HLR-0001", "SYS:HLR-0009"]);
    assert!(r.parent_hashes.contains_key("BMS:HLR-0001"));
    canonicalize_requirement(&mut r, local);
    assert_eq!(r.id, "LLR-0002");
    assert_eq!(r.parents(), vec!["HLR-0001", "SYS:HLR-0009"]);
    assert!(r.parent_hashes.contains_key("HLR-0001"));
}

/// TC-0046-02 — valid and invalid `project_id` values.
// VERIFIES: LLR-0043
#[test]
fn project_id_is_validated() {
    for ok in ["BMS", "B", "SYS_2", "A1"] {
        assert!(is_valid_namespace(ok), "{ok}");
    }
    for bad in ["", "bms", "1BMS", "B:MS", "B-MS", "BMs", "_BMS"] {
        assert!(!is_valid_namespace(bad), "{bad}");
    }

    let tmp = TempDir::new().unwrap();
    ReqEngine::init(tmp.path(), Some("ns")).unwrap();
    set_project_id(tmp.path(), Some("bms"));
    let err = ReqEngine::open(tmp.path()).err().expect("must fail");
    assert!(matches!(err, Error::Config(_)), "{err:?}");
    assert!(err.to_string().contains("project_id"), "{err}");

    set_project_id(tmp.path(), Some("BMS"));
    let engine = ReqEngine::open(tmp.path()).unwrap();
    assert_eq!(engine.namespace(), Some("BMS"));
}

/// TC-0046-03 — references qualified with the local namespace resolve locally.
// VERIFIES: LLR-0043
#[test]
fn local_qualified_references_resolve() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    let engine = setup(&tmp, Some("BMS"));
    set_parent(&engine, "LLR-0001", "BMS:HLR-0001");
    write_src(
        base,
        concat!(
            "// RE",
            "Q: BMS:LLR-0001\nfn a() {}\n\n",
            "// VERIFIE",
            "S: BMS:LLR-0001\n#[test]\nfn t() {}\n"
        ),
    );
    engine.scan(None, true).unwrap();

    let llr = engine.cache().get_requirement("LLR-0001").unwrap().unwrap();
    assert_eq!(llr.parent.as_deref(), Some("HLR-0001"));
    let refs = engine.cache().get_all_code_refs().unwrap();
    assert!(refs.iter().all(|r| r.req_id == "LLR-0001"), "{refs:?}");
    let cov = engine.coverage().unwrap();
    assert_eq!((cov.llr_implemented, cov.llr_tested), (1, 1));
    assert!(messages(&engine).is_empty(), "{:?}", messages(&engine));

    // Engine (CLI/MCP) entry points accept qualified IDs.
    assert!(
        engine
            .trace_tree("BMS:LLR-0001")
            .unwrap()
            .contains("LLR-0001")
    );
    assert_eq!(
        engine.impact("BMS:HLR-0001").unwrap().requirement_id,
        "HLR-0001"
    );
    assert!(engine.export("json", Some("BMS:LLR-0001")).is_ok());
    let child = engine
        .create_requirement(
            RequirementType::Llr,
            "L2",
            Some("BMS:HLR-0001"),
            RequirementStatus::Draft,
        )
        .unwrap();
    assert_eq!(child.parent.as_deref(), Some("HLR-0001"));
    assert!(!engine.confirm("BMS:LLR-0001").unwrap());
    assert!(engine.trace_tree("OTHER:LLR-0001").is_err());
    let (ok, out) = run(base, &["trace", "BMS:LLR-0001"]);
    assert!(ok, "{out}");
    assert!(out.contains("LLR-0001"), "{out}");
}

/// TC-0046-04 — foreign namespaces are reported once, as unknown namespace.
// VERIFIES: LLR-0043
#[test]
fn unknown_namespaces_are_reported_once() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    let engine = setup(&tmp, Some("BMS"));
    set_parent(&engine, "LLR-0001", "SYS:HLR-0001");
    write_src(
        base,
        concat!(
            "// RE",
            "Q: LLR-0001, SYS:LLR-0003\nfn a() {}\n",
            "// VERIFIE",
            "S: SYS:REQ-0004\n#[test]\nfn t() {}\n"
        ),
    );
    let scan = engine.scan(None, true).unwrap();
    // `REQ:` tags can only implement local requirements: a foreign one is an
    // undefined reference of the scan, like any unknown ID.
    assert_eq!(scan.undefined_refs, vec!["SYS:LLR-0003"]);

    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.unknown_namespace, vec!["SYS:HLR-0001", "SYS:REQ-0004"]);
    assert!(gaps.llr_missing_parent.is_empty(), "{gaps:?}");
    // ... and stays visible in gaps and check (LLR-0050).
    assert_eq!(gaps.code_refs_undefined, vec!["SYS:LLR-0003"], "{gaps:?}");
    assert!(gaps.undefined_ids.is_empty(), "{gaps:?}");

    let msgs = messages(&engine);
    let ns: Vec<_> = msgs
        .iter()
        .filter(|(_, m)| m.contains("unknown namespace"))
        .collect();
    assert_eq!(ns.len(), 2, "{msgs:?}");
    assert!(ns.iter().all(|(s, _)| *s == Severity::Error));
    assert!(
        msgs.iter()
            .any(|(_, m)| m == "'SYS:HLR-0001' is in unknown namespace 'SYS'"),
        "{msgs:?}"
    );
    // Foreign parents and VERIFIES tags are not reported twice; only the
    // foreign REQ tag is an undefined reference (LLR-0050).
    assert!(
        !msgs.iter().any(|(_, m)| m.contains("non-existent parent")
            || (m.contains("undefined") && !m.contains("'SYS:LLR-0003'"))
            || m.contains("does not exist")),
        "{msgs:?}"
    );
    assert!(msgs.iter().any(|(s, m)| *s == Severity::Error
        && m.starts_with("Code references undefined requirement 'SYS:LLR-0003' at ")));
    let (ok, out) = run(base, &["check"]);
    assert!(!ok, "{out}");
    let (_, out) = run(base, &["gaps"]);
    assert!(out.contains("IDs in unknown namespaces:"), "{out}");
}

/// TC-0046-05 — exports are qualified; a JSON round trip yields local IDs.
// VERIFIES: LLR-0043
#[test]
fn exports_are_qualified_and_round_trip() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp, Some("BMS"));
    write_src(tmp.path(), concat!("// RE", "Q: LLR-0001\nfn a() {}\n"));
    engine.scan(None, true).unwrap();

    let json = engine.export("json", None).unwrap();
    let reqs: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let ids: Vec<_> = reqs.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["BMS:HLR-0001", "BMS:LLR-0001"]);
    assert_eq!(reqs[1]["parent"], "BMS:HLR-0001");
    assert!(
        reqs[1]["parent_hashes"].get("BMS:HLR-0001").is_some(),
        "{json}"
    );

    let md = engine.export("markdown", None).unwrap();
    assert!(md.contains("id: BMS:LLR-0001"), "{md}");
    assert!(md.contains("parent: BMS:HLR-0001"), "{md}");

    let ai: serde_json::Value =
        serde_json::from_str(&engine.export("ai-context", None).unwrap()).unwrap();
    let ai_text = ai.to_string();
    assert!(ai_text.contains("\"BMS:LLR-0001\""), "{ai_text}");
    assert!(!ai_text.contains("\"LLR-0001\""), "{ai_text}");

    // Round trip into a second project with the same namespace.
    let tmp2 = TempDir::new().unwrap();
    ReqEngine::init(tmp2.path(), Some("ns2")).unwrap();
    set_project_id(tmp2.path(), Some("BMS"));
    let other = ReqEngine::open(tmp2.path()).unwrap();
    let file = tmp2.path().join("export.json");
    fs::write(&file, &json).unwrap();
    let imported = other.import(&file, "json", None).unwrap();
    let ids: Vec<_> = imported.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["HLR-0001", "LLR-0001"]);
    let llr = other.cache().get_requirement("LLR-0001").unwrap().unwrap();
    assert_eq!(llr.parent.as_deref(), Some("HLR-0001"));
    assert!(tmp2.path().join("requirements/llr/LLR-0001.md").exists());
}

/// TC-0046-06 — without `project_id` exports and IDs are unchanged, and a
/// qualified ID is an unknown namespace.
// VERIFIES: LLR-0043
#[test]
fn without_project_id_nothing_changes() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp, None);
    assert_eq!(engine.namespace(), None);
    let json = engine.export("json", None).unwrap();
    let reqs: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(reqs[1]["id"], "LLR-0001");
    assert_eq!(reqs[1]["parent"], "HLR-0001");
    let cfg = fs::read_to_string(Config::config_path(tmp.path())).unwrap();
    assert!(!cfg.contains("project_id"), "{cfg}");

    set_parent(&engine, "LLR-0001", "BMS:HLR-0001");
    engine.scan(None, true).unwrap();
    assert_eq!(
        engine.gaps().unwrap().unknown_namespace,
        vec!["BMS:HLR-0001"]
    );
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
