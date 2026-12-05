//! Integration tests for project-defined requirement kinds (LLR-0039).
// VERIFIES: TST-0042

use req_engine::adapter::reqif::ReqIfAdapter;
use req_engine::adapter::{JsonAdapter, RequirementAdapter};
use req_engine::config::Config;
use req_engine::{
    CodeRef, Error, KindRole, KindSet, KindSpec, KindSpecRole, ReqEngine, Requirement,
    RequirementStatus, RequirementType,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn spec(prefix: &str, parents: &[&str]) -> KindSpec {
    KindSpec {
        prefix: prefix.to_string(),
        name: None,
        role: KindSpecRole::Requirement,
        parents: parents.iter().map(|p| p.to_string()).collect(),
    }
}

fn verification(prefix: &str, parents: &[&str]) -> KindSpec {
    KindSpec {
        role: KindSpecRole::Verification,
        ..spec(prefix, parents)
    }
}

/// Five kinds: SYS → SUB → CMP → SW, plus the verification kind VT.
fn four_level_specs() -> Vec<KindSpec> {
    vec![
        KindSpec {
            name: Some("System Requirement".to_string()),
            ..spec("SYS", &[])
        },
        spec("SUB", &["SYS"]),
        spec("CMP", &["SUB"]),
        spec("SW", &["CMP"]),
        verification("VT", &["SW"]),
    ]
}

/// Initialise a project whose config defines `specs`.
fn project(tmp: &TempDir, specs: Vec<KindSpec>) -> PathBuf {
    let base = tmp.path();
    ReqEngine::init(base, Some("kinds")).unwrap();
    let path = Config::config_path(base);
    let mut config = Config::load(&path).unwrap();
    config.kinds = specs;
    config.save(&path).unwrap();
    base.to_path_buf()
}

fn create(
    engine: &ReqEngine,
    kind: &str,
    title: &str,
    parent: Option<&str>,
) -> Result<Requirement, Error> {
    let kind = engine.kinds().parse(kind).expect("kind of this project");
    engine.create_requirement(kind, title, parent, RequirementStatus::Approved)
}

// ── TC-0042-01: validation ───────────────────────────────────────────────────

/// TC-0042-01 — Invalid kind configurations are rejected with an actionable
/// message; an empty configuration yields the built-in kinds.
// VERIFIES: LLR-0039
#[test]
fn invalid_kind_configurations_are_rejected() {
    assert!(KindSet::from_specs(&[]).unwrap().is_builtin());

    let cases: Vec<(Vec<KindSpec>, &str)> = vec![
        (vec![spec("Sys", &[])], "uppercase ASCII letters only"),
        (vec![spec("SW1", &[])], "uppercase ASCII letters only"),
        (vec![spec("SYS", &[]), spec("SYS", &[])], "defined twice"),
        (vec![spec("SW", &["SYS"])], "unknown parent kind `SYS`"),
        (
            vec![verification("VT", &[]), spec("SW", &["VT"])],
            "verification kind `VT` as parent",
        ),
        (
            vec![spec("A", &["C"]), spec("B", &["A"]), spec("C", &["B"])],
            "cycle",
        ),
    ];
    for (specs, expected) in cases {
        let err = KindSet::from_specs(&specs).unwrap_err();
        assert!(err.contains(expected), "{specs:?}: {err}");
    }
}

/// TC-0042-01b — `ReqEngine::open` reports an invalid `[[kinds]]` section.
// VERIFIES: LLR-0039
#[test]
fn engine_open_reports_invalid_kind_config() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, vec![spec("SW", &["NOPE"])]);
    let err = ReqEngine::open(&base).err().expect("open must fail");
    let msg = err.to_string();
    assert!(msg.contains("[[kinds]]"), "{msg}");
    assert!(msg.contains("NOPE"), "{msg}");
}

// ── TC-0042-02: roles ────────────────────────────────────────────────────────

/// TC-0042-02 — Roles and child kinds follow from the parent rules.
// VERIFIES: LLR-0039
#[test]
fn roles_are_derived_from_parent_rules() {
    let kinds = KindSet::from_specs(&four_level_specs()).unwrap();
    let role = |p: &str| kinds.from_prefix(p).unwrap().role();
    assert_eq!(role("SYS"), KindRole::TopLevel);
    assert_eq!(role("SUB"), KindRole::Intermediate);
    assert_eq!(role("CMP"), KindRole::Intermediate);
    assert_eq!(role("SW"), KindRole::Implementation);
    assert_eq!(role("VT"), KindRole::Verification);

    let sys = kinds.from_prefix("SYS").unwrap();
    assert_eq!(sys.def().children, &["SUB"]);
    assert_eq!(sys.name(), "System Requirement");
    assert_eq!(sys.as_str(), "sys");
    assert_eq!(kinds.from_prefix("SUB").unwrap().name(), "SUB");

    // Lookups go through the project's set only.
    assert_eq!(kinds.parse("sw"), kinds.from_prefix("SW"));
    assert!(kinds.parse("llr").is_none());
    assert!(KindSet::builtin().parse("sw").is_none());
    assert_eq!(
        kinds.parse_id("CMP-0012").map(|(k, n)| (k.id_prefix(), n)),
        Some(("CMP", 12))
    );
    assert!(kinds.parse_id("CMP-12a").is_none());

    // Building the same configuration twice yields equal kinds.
    let again = KindSet::from_specs(&four_level_specs()).unwrap();
    assert_eq!(kinds, again);
}

// ── TC-0042-03: four-level project end to end ────────────────────────────────

/// TC-0042-03 — A four-level hierarchy can be created, scanned, checked and
/// reported on; files live in per-kind directories.
// VERIFIES: LLR-0039
#[test]
fn four_level_project_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, four_level_specs());
    let engine = ReqEngine::open(&base).unwrap();

    let sys = create(&engine, "sys", "Vehicle", None).unwrap();
    let sub = create(&engine, "SUB", "Powertrain", Some(&sys.id)).unwrap();
    let cmp = create(&engine, "cmp", "Battery", Some(&sub.id)).unwrap();
    let sw = create(&engine, "sw", "Cell balancing", Some(&cmp.id)).unwrap();
    let vt = create(&engine, "vt", "Balancing test", Some(&sw.id)).unwrap();
    assert_eq!(
        [&sys.id, &sub.id, &cmp.id, &sw.id, &vt.id],
        ["SYS-0001", "SUB-0001", "CMP-0001", "SW-0001", "VT-0001"]
    );
    assert!(base.join("requirements/sub/SUB-0001.md").exists());

    // A built-in kind is not part of this project.
    let err = engine
        .create_requirement(RequirementType::Llr, "x", None, RequirementStatus::Draft)
        .unwrap_err();
    assert!(matches!(err, Error::InvalidRequirementType(_)), "{err:?}");

    let src = base.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "// REQ: SW-0001\nfn balance() -> u8 {\n    1 + 1\n}\n",
    )
    .unwrap();
    std::fs::write(
        src.join("t.rs"),
        "// VERIFIES: SW-0001\n#[test]\nfn t() {}\n",
    )
    .unwrap();
    let scan = engine.scan(Some(&src), true).unwrap();
    assert!(scan.undefined_refs.is_empty(), "{:?}", scan.undefined_refs);

    let gaps = engine.gaps().unwrap();
    assert!(gaps.is_empty(), "{gaps:?}");
    assert!(engine.validate().unwrap().is_empty());

    let coverage = engine.coverage().unwrap();
    assert_eq!(coverage.hlr_total, 3, "SYS, SUB and CMP expect children");
    assert_eq!(coverage.hlr_with_llr, 3);
    assert_eq!(coverage.llr_total, 1);
    assert_eq!(coverage.llr_implemented, 1);
    assert_eq!(coverage.llr_tested, 1);
    assert!(engine.cache().get_llrs_without_tests().unwrap().is_empty());

    let sub_kind = engine.kinds().parse("sub").unwrap();
    let subs = engine.list_requirements(Some(sub_kind)).unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].req_type, sub_kind);

    // The cache rebuilt from disk resolves the project kinds again.
    drop(engine);
    std::fs::remove_file(base.join(".req/cache.db")).unwrap();
    let engine = ReqEngine::open(&base).unwrap();
    engine.scan(Some(&src), true).unwrap();
    let cmp_req = engine.cache().get_requirement("CMP-0001").unwrap().unwrap();
    assert_eq!(cmp_req.req_type.role(), KindRole::Intermediate);
}

// ── TC-0042-04: gap rules ────────────────────────────────────────────────────

/// TC-0042-04 — Missing children, missing parents and parents of a
/// non-permitted kind are reported with kind-specific messages.
// VERIFIES: LLR-0039
#[test]
fn gaps_and_parent_kind_mismatch_are_reported() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, four_level_specs());
    let engine = ReqEngine::open(&base).unwrap();

    let sys = create(&engine, "sys", "Top", None).unwrap();
    let sub = create(&engine, "sub", "No children", Some(&sys.id)).unwrap();
    // SW must refine a CMP, not a SYS.
    let wrong = create(&engine, "sw", "Wrong parent", Some(&sys.id)).unwrap();
    // SW without any parent.
    let orphan = create(&engine, "sw", "Orphan", None).unwrap();

    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.hlr_without_llr, vec![sub.id.clone()]);
    assert_eq!(gaps.llr_without_parent, vec![orphan.id.clone()]);
    assert_eq!(gaps.parent_kind_mismatch, vec![wrong.id.clone()]);
    assert_eq!(gaps.llr_without_code.len(), 2);

    let messages: Vec<String> = engine
        .validate()
        .unwrap()
        .into_iter()
        .map(|i| i.message)
        .collect();
    let expect = [
        format!("SUB '{}' has no CMP children", sub.id),
        format!("SW '{}' has no parent CMP", orphan.id),
        format!(
            "SW '{}' has parent SYS '{}'; allowed parent kinds: CMP",
            wrong.id, sys.id
        ),
        format!("SW '{}' is not implemented in code", wrong.id),
    ];
    for e in &expect {
        assert!(messages.contains(e), "missing {e:?} in {messages:#?}");
    }

    // The new JSON field appears only when it is non-empty.
    let json = serde_json::to_value(&gaps).unwrap();
    assert!(json.get("parent_kind_mismatch").is_some());
    let builtin_gaps = req_engine::TraceGaps::default();
    let json = serde_json::to_value(&builtin_gaps).unwrap();
    assert!(json.get("parent_kind_mismatch").is_none());
}

// ── TC-0042-05: ID allocation ────────────────────────────────────────────────

/// TC-0042-05 — ID numbering matches the exact prefix (kind `S` does not
/// count `SW-…` IDs).
// VERIFIES: LLR-0039
#[test]
fn id_allocation_uses_exact_prefix() {
    let kinds = KindSet::from_specs(&[spec("S", &[]), spec("SW", &["S"])]).unwrap();
    let s = kinds.from_prefix("S").unwrap();
    let existing = vec!["SW-0007".to_string(), "S-0002".to_string()];
    assert_eq!(Requirement::generate_id(s, &existing), "S-0003");
}

// ── TC-0042-06: adapters ─────────────────────────────────────────────────────

/// TC-0042-06 — JSON import, scanner and ReqIF type mapping understand
/// project kinds; the built-in adapters still reject them.
// VERIFIES: LLR-0039
#[test]
fn adapters_understand_project_kinds() {
    let kinds = KindSet::from_specs(&four_level_specs()).unwrap();
    let tmp = TempDir::new().unwrap();
    let json_path = tmp.path().join("reqs.json");
    let mut req = Requirement::new("CMP-0001".into(), kinds.parse("cmp").unwrap(), "C".into());
    req.parent = Some("SUB-0001".into());
    std::fs::write(&json_path, serde_json::to_string(&vec![req]).unwrap()).unwrap();

    let imported = JsonAdapter::with_kinds(kinds.clone())
        .read(&json_path)
        .unwrap();
    assert_eq!(imported[0].req_type.id_prefix(), "CMP");
    assert!(JsonAdapter::new().read(&json_path).is_err());

    let scanner = req_engine::scanner::CodeScanner::with_kinds(&kinds);
    let file = tmp.path().join("a.rs");
    std::fs::write(&file, "// REQ: SW-0003, CMP-0001\nfn f() {}\n").unwrap();
    let ids: Vec<String> = scanner
        .scan_file(&file)
        .unwrap()
        .into_iter()
        .map(|t| t.req_id)
        .collect();
    assert_eq!(ids, vec!["SW-0003".to_string(), "CMP-0001".to_string()]);

    let reqif = ReqIfAdapter::new().with_kinds(kinds.clone());
    assert_eq!(reqif.map_type("SUB").id_prefix(), "SUB");
    assert_eq!(reqif.map_type("System Requirement").id_prefix(), "SYS");
    // Unknown spec types fall back to the project's implementation kind.
    assert_eq!(reqif.map_type("High Level").id_prefix(), "SW");
    // Built-in projects keep the keyword heuristics.
    assert_eq!(
        ReqIfAdapter::new().map_type("High Level"),
        RequirementType::Hlr
    );
}

// ── TC-0042-07: CLI ──────────────────────────────────────────────────────────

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
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// TC-0042-07 — `req new`, `req list --type` and `req gaps` work with
/// project kinds and use role-based labels.
// VERIFIES: LLR-0039
#[test]
fn cli_supports_project_kinds() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, four_level_specs());

    let (ok, out) = run(&base, &["new", "sys", "Vehicle"]);
    assert!(ok, "{out}");
    let (ok, out) = run(&base, &["new", "sub", "Powertrain", "--parent", "SYS-0001"]);
    assert!(ok, "{out}");
    let (ok, out) = run(&base, &["new", "sw", "Orphan"]);
    assert!(ok, "{out}");
    assert!(out.contains("--parent <CMP-xxxx>"), "{out}");
    let (ok, out) = run(&base, &["new", "llr", "Not a kind here"]);
    assert!(!ok, "{out}");

    let (ok, out) = run(&base, &["list", "--type", "sub"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("SUB-0001") && !out.contains("SYS-0001"),
        "{out}"
    );

    let (_, out) = run(&base, &["gaps"]);
    assert!(out.contains("Requirements without children:"), "{out}");
    assert!(out.contains("Requirements without parent:"), "{out}");
    assert!(!out.contains("HLR"), "{out}");

    let (_, out) = run(&base, &["coverage"]);
    assert!(out.contains("Requirements to refine:"), "{out}");
    assert!(!out.contains("High-Level"), "{out}");
}

/// TC-0042-08 — Code references to project kinds are linked to requirements.
// VERIFIES: LLR-0039
#[test]
fn code_refs_to_project_kinds_are_stored() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp, four_level_specs());
    let engine = ReqEngine::open(&base).unwrap();
    create(&engine, "sw", "S", None).unwrap();
    engine
        .cache()
        .insert_code_ref(&CodeRef {
            req_id: "SW-0001".into(),
            file: PathBuf::from("src/x.rs"),
            line: 1,
            line_end: None,
            hash: None,
            symbol: None,
        })
        .unwrap();
    assert_eq!(engine.coverage().unwrap().llr_implemented, 1);
}
