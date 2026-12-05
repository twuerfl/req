//! Integration tests for multiple parents per requirement (LLR-0040).
// VERIFIES: TST-0043

use req_engine::adapter::{JsonAdapter, MarkdownAdapter, RequirementAdapter};
use req_engine::{CodeRef, ReqEngine, Requirement, RequirementStatus, RequirementType, Severity};
use std::path::PathBuf;
use tempfile::TempDir;

fn setup(tmp: &TempDir) -> ReqEngine {
    ReqEngine::init(tmp.path(), Some("multi")).unwrap();
    ReqEngine::open(tmp.path()).unwrap()
}

fn req(id: &str, t: RequirementType, parents: &[&str]) -> Requirement {
    let mut r = Requirement::new(id.to_string(), t, format!("Title {id}"));
    r.status = RequirementStatus::Approved;
    r.set_parents(parents.iter().map(|p| p.to_string()).collect());
    r
}

/// HLR-0001, HLR-0002 and LLR-0001 refining both.
fn seed_two_parents(engine: &ReqEngine) {
    engine
        .store_requirements(&[
            req("HLR-0001", RequirementType::Hlr, &[]),
            req("HLR-0002", RequirementType::Hlr, &[]),
            req("LLR-0001", RequirementType::Llr, &["HLR-0001", "HLR-0002"]),
        ])
        .unwrap();
}

// ── TC-0043-01: model and Markdown format ────────────────────────────────────

/// TC-0043-01 — `parents()` / `set_parents()` keep order and drop duplicates.
// VERIFIES: LLR-0040
#[test]
fn parents_accessors_keep_order_and_deduplicate() {
    let mut r = Requirement::new("LLR-0001".into(), RequirementType::Llr, "x".into());
    assert!(r.parents().is_empty());
    r.set_parents(vec![
        "HLR-0002".into(),
        "HLR-0001".into(),
        "HLR-0002".into(),
    ]);
    assert_eq!(r.parent.as_deref(), Some("HLR-0002"));
    assert_eq!(r.additional_parents, vec!["HLR-0001".to_string()]);
    assert_eq!(r.parents(), vec!["HLR-0002", "HLR-0001"]);
    r.set_parents(vec![]);
    assert_eq!(r.parent, None);
    assert!(r.additional_parents.is_empty());
}

/// TC-0043-02 — Markdown accepts `parent: X` and `parent: [X, Y]`; single
/// parents are written back unchanged, several as a YAML list.
// VERIFIES: LLR-0040
#[test]
fn markdown_reads_and_writes_parent_lists() {
    let adapter = MarkdownAdapter::new();
    let single = "---\nid: LLR-0001\ntype: llr\ntitle: \"S\"\nstatus: approved\nparent: HLR-0001\n---\n\nText\n";
    let r = adapter.parse_content(single, None).unwrap();
    assert_eq!(r.parents(), vec!["HLR-0001"]);
    let written = adapter.format_to_string(&r).unwrap();
    assert!(written.contains("\nparent: HLR-0001\n"), "{written}");

    for list in [
        "parent: [HLR-0001, HLR-0002]",
        "parent:\n  - HLR-0001\n  - HLR-0002",
    ] {
        let md = format!(
            "---\nid: LLR-0002\ntype: llr\ntitle: \"M\"\nstatus: approved\n{list}\n---\n\nText\n"
        );
        let r = adapter.parse_content(&md, None).unwrap();
        assert_eq!(r.parents(), vec!["HLR-0001", "HLR-0002"], "{list}");
        let written = adapter.format_to_string(&r).unwrap();
        assert!(
            written.contains("\nparent: [HLR-0001, HLR-0002]\n"),
            "{written}"
        );
        let again = adapter.parse_content(&written, None).unwrap();
        assert_eq!(again.parents(), r.parents());
    }
}

/// TC-0043-03 — JSON export omits `additional_parents` for single parents
/// and round-trips several parents.
// VERIFIES: LLR-0040
#[test]
fn json_round_trips_multiple_parents() {
    let single =
        serde_json::to_value(req("LLR-0001", RequirementType::Llr, &["HLR-0001"])).unwrap();
    assert!(single.get("additional_parents").is_none());

    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("r.json");
    let multi = req("LLR-0002", RequirementType::Llr, &["HLR-0001", "HLR-0002"]);
    std::fs::write(&path, serde_json::to_string(&vec![multi]).unwrap()).unwrap();
    let back = JsonAdapter::new().read(&path).unwrap();
    assert_eq!(back[0].parents(), vec!["HLR-0001", "HLR-0002"]);
}

// ── TC-0043-04: cache ────────────────────────────────────────────────────────

/// TC-0043-04 — The cache stores all parents in order, rebuilds them from the
/// files, and fills the parent table for caches created before LLR-0040.
// VERIFIES: LLR-0040
#[test]
fn cache_stores_all_parents() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    seed_two_parents(&engine);
    let got = engine.cache().get_requirement("LLR-0001").unwrap().unwrap();
    assert_eq!(got.parents(), vec!["HLR-0001", "HLR-0002"]);
    assert_eq!(
        engine.cache().get_dependents("HLR-0002").unwrap(),
        vec!["LLR-0001".to_string()]
    );

    // Rebuild from disk.
    drop(engine);
    std::fs::remove_file(tmp.path().join(".req/cache.db")).unwrap();
    let engine = ReqEngine::open(tmp.path()).unwrap();
    engine.scan(None, true).unwrap();
    let got = engine.cache().get_requirement("LLR-0001").unwrap().unwrap();
    assert_eq!(got.parents(), vec!["HLR-0001", "HLR-0002"]);

    // A pre-LLR-0040 cache only knows requirements.parent.
    drop(engine);
    let db = rusqlite::Connection::open(tmp.path().join(".req/cache.db")).unwrap();
    db.execute("DELETE FROM requirement_parents", []).unwrap();
    drop(db);
    let engine = ReqEngine::open(tmp.path()).unwrap();
    assert_eq!(
        engine.cache().get_dependents("HLR-0001").unwrap(),
        vec!["LLR-0001".to_string()]
    );
}

// ── TC-0043-05: trace, impact, gaps, coverage ────────────────────────────────

/// TC-0043-05 — Trace, impact, gaps and coverage follow every parent.
// VERIFIES: LLR-0040
#[test]
fn trace_impact_gaps_and_coverage_follow_all_parents() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    seed_two_parents(&engine);
    engine
        .cache()
        .insert_code_ref(&CodeRef {
            req_id: "LLR-0001".into(),
            file: PathBuf::from("src/lib.rs"),
            line: 1,
            line_end: None,
            hash: None,
            symbol: None,
        })
        .unwrap();

    for hlr in ["HLR-0001", "HLR-0002"] {
        let impact = engine.impact(hlr).unwrap();
        assert!(
            impact
                .affected_requirements
                .contains(&"LLR-0001".to_string()),
            "{hlr}: {impact:?}"
        );
        let tree = engine.trace_tree(hlr).unwrap();
        assert!(tree.contains("- LLR-0001"), "{tree}");
    }
    let tree = engine.trace_tree("LLR-0001").unwrap();
    assert!(tree.contains("parents: HLR-0001, HLR-0002"), "{tree}");

    let graph = engine.graph().unwrap();
    let parents: Vec<&str> = graph
        .get_parents("LLR-0001")
        .into_iter()
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(parents, vec!["HLR-0001", "HLR-0002"]);

    let gaps = engine.gaps().unwrap();
    assert!(gaps.hlr_without_llr.is_empty(), "{gaps:?}");
    let coverage = engine.coverage().unwrap();
    assert_eq!(coverage.hlr_with_llr, 2);
    assert_eq!(graph.calculate_coverage().hlr_with_llr, 2);

    // One of two parents missing is reported.
    engine
        .store_requirements(&[req(
            "LLR-0002",
            RequirementType::Llr,
            &["HLR-0001", "HLR-0099"],
        )])
        .unwrap();
    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.llr_missing_parent, vec!["LLR-0002".to_string()]);
}

/// TC-0043-06 — Parent cycles are reported as errors and do not hang impact
/// analysis.
// VERIFIES: LLR-0040
#[test]
fn parent_cycles_are_reported() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    engine
        .store_requirements(&[
            req("HLR-0001", RequirementType::Hlr, &[]),
            req("LLR-0001", RequirementType::Llr, &["HLR-0001", "LLR-0002"]),
            req("LLR-0002", RequirementType::Llr, &["LLR-0001"]),
        ])
        .unwrap();

    let gaps = engine.gaps().unwrap();
    assert_eq!(
        gaps.parent_cycle,
        vec!["LLR-0001".to_string(), "LLR-0002".to_string()]
    );
    let issues = engine.validate().unwrap();
    assert!(issues.iter().any(|i| i.severity == Severity::Error
        && i.message == "LLR 'LLR-0001' is part of a parent cycle"));

    let impact = engine.impact("HLR-0001").unwrap();
    assert_eq!(
        impact.affected_requirements,
        vec!["HLR-0001", "LLR-0001", "LLR-0002"]
    );

    // Without cycles the JSON field is absent.
    let clean = req_engine::TraceGaps::default();
    assert!(
        serde_json::to_value(&clean)
            .unwrap()
            .get("parent_cycle")
            .is_none()
    );
}

/// TC-0043-07 — With project kinds, each parent's kind is checked.
// VERIFIES: LLR-0040
#[test]
fn every_parent_kind_is_checked() {
    use req_engine::config::Config;
    use req_engine::{KindSpec, KindSpecRole};

    let tmp = TempDir::new().unwrap();
    ReqEngine::init(tmp.path(), Some("k")).unwrap();
    let path = Config::config_path(tmp.path());
    let mut config = Config::load(&path).unwrap();
    let spec = |p: &str, parents: &[&str]| KindSpec {
        prefix: p.into(),
        name: None,
        role: KindSpecRole::Requirement,
        parents: parents.iter().map(|s| s.to_string()).collect(),
    };
    config.kinds = vec![
        spec("SYS", &[]),
        spec("SUB", &["SYS"]),
        spec("SW", &["SUB"]),
    ];
    config.save(&path).unwrap();
    let engine = ReqEngine::open(tmp.path()).unwrap();
    let kind = |s: &str| engine.kinds().parse(s).unwrap();

    let mut sw = Requirement::new("SW-0001".into(), kind("sw"), "x".into());
    sw.set_parents(vec!["SUB-0001".into(), "SYS-0001".into()]);
    engine
        .store_requirements(&[
            Requirement::new("SYS-0001".into(), kind("sys"), "s".into()),
            {
                let mut r = Requirement::new("SUB-0001".into(), kind("sub"), "u".into());
                r.parent = Some("SYS-0001".into());
                r
            },
            sw,
        ])
        .unwrap();

    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.parent_kind_mismatch, vec!["SW-0001".to_string()]);
    let issues = engine.validate().unwrap();
    assert!(
        issues
            .iter()
            .any(|i| i.message
                == "SW 'SW-0001' has parent SYS 'SYS-0001'; allowed parent kinds: SUB"),
        "{issues:?}"
    );
}

// ── TC-0043-08: ReqIF relations ──────────────────────────────────────────────

/// TC-0043-08 — ReqIF export writes one SPEC-RELATION per parent and the
/// import restores all parents; relations can be disabled.
// VERIFIES: LLR-0040
#[cfg(feature = "reqif")]
#[test]
fn reqif_exports_one_relation_per_parent() {
    use req_engine::adapter::reqif::{ReqIfAdapter, ReqIfMapping};

    let reqs = vec![
        req("HLR-0001", RequirementType::Hlr, &[]),
        req("HLR-0002", RequirementType::Hlr, &[]),
        req("LLR-0001", RequirementType::Llr, &["HLR-0001", "HLR-0002"]),
    ];
    let tmp = TempDir::new().unwrap();
    for name in ["out.reqif", "out.reqifz"] {
        let path = tmp.path().join(name);
        let adapter = ReqIfAdapter::new();
        adapter.write(&reqs, &path).unwrap();
        let back = adapter.read(&path).unwrap();
        let llr = back.iter().find(|r| r.id == "LLR-0001").unwrap();
        assert_eq!(llr.parents(), vec!["HLR-0001", "HLR-0002"], "{name}");
    }
    let xml = std::fs::read_to_string(tmp.path().join("out.reqif")).unwrap();
    assert_eq!(
        xml.matches("<SPEC-RELATION IDENTIFIER=").count(),
        2,
        "{xml}"
    );
    assert!(xml.contains(r#"LONG-NAME="Parent""#), "{xml}");

    // Relations disabled, parents carried in an attribute instead.
    let mapping = ReqIfMapping {
        parent_relation: None,
        parent_attribute: Some("Parent IDs".to_string()),
        ..ReqIfMapping::default()
    };
    let adapter = ReqIfAdapter::with_mapping(mapping);
    let path = tmp.path().join("attr.reqif");
    adapter.write(&reqs, &path).unwrap();
    let xml = std::fs::read_to_string(&path).unwrap();
    assert!(!xml.contains("<SPEC-RELATION "), "{xml}");
    assert!(xml.contains("HLR-0001, HLR-0002"), "{xml}");
    let back = adapter.read(&path).unwrap();
    let llr = back.iter().find(|r| r.id == "LLR-0001").unwrap();
    assert_eq!(llr.parents(), vec!["HLR-0001", "HLR-0002"]);
}
