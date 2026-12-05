//! Integration tests for the requirement-kind abstraction (LLR-0038).
// VERIFIES: TST-0041

use req_engine::cache::Cache;
use req_engine::trace::TraceGraph;
use req_engine::{
    CodeRef, KindRole, Link, LinkType, Requirement, RequirementStatus, RequirementType,
};
use std::collections::HashSet;
use std::path::PathBuf;

/// TC-0041-01 — The built-in kinds keep their slugs, prefixes, roles and order.
// VERIFIES: LLR-0038
#[test]
fn builtin_kinds_have_expected_definitions() {
    let kinds: Vec<(&str, &str, KindRole)> = RequirementType::builtin()
        .iter()
        .map(|k| (k.as_str(), k.id_prefix(), k.role()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("hlr", "HLR", KindRole::TopLevel),
            ("llr", "LLR", KindRole::Implementation),
            ("tst", "TST", KindRole::Verification),
        ]
    );
    assert_eq!(RequirementType::Llr.def().name, "Low-Level Requirement");
}

/// TC-0041-02 — `from_str` is case-insensitive and accepts aliases;
/// `from_prefix` matches the exact ID prefix only.
// VERIFIES: LLR-0038
#[test]
fn kind_lookup_by_name_and_prefix() {
    assert_eq!(RequirementType::from_str("HLR"), Some(RequirementType::Hlr));
    assert_eq!(RequirementType::from_str("llr"), Some(RequirementType::Llr));
    assert_eq!(
        RequirementType::from_str("Test"),
        Some(RequirementType::Tst)
    );
    assert_eq!(RequirementType::from_str("sys"), None);

    assert_eq!(
        RequirementType::from_prefix("TST"),
        Some(RequirementType::Tst)
    );
    assert_eq!(RequirementType::from_prefix("tst"), None);
    assert_eq!(RequirementType::from_prefix("TEST"), None);
}

/// TC-0041-03 — Serialisation format is unchanged: lowercase slug, strict on
/// input, same error text as the former enum.
// VERIFIES: LLR-0038
#[test]
fn kind_serde_format_is_unchanged() {
    assert_eq!(
        serde_json::to_string(&RequirementType::Tst).unwrap(),
        r#""tst""#
    );
    let back: RequirementType = serde_json::from_str(r#""hlr""#).unwrap();
    assert_eq!(back, RequirementType::Hlr);

    for bad in [r#""HLR""#, r#""test""#, r#""sys""#] {
        let err = serde_json::from_str::<RequirementType>(bad).unwrap_err();
        assert!(
            err.to_string()
                .contains("expected one of `hlr`, `llr`, `tst`"),
            "{bad}: {err}"
        );
    }
}

/// TC-0041-04 — Kinds are cheap value types: `Copy`, hashable, and print like
/// the former enum variants.
// VERIFIES: LLR-0038
#[test]
fn kind_is_copy_hash_and_debug_compatible() {
    let t = RequirementType::Llr;
    let copy = t;
    assert_eq!(t, copy);
    let set: HashSet<RequirementType> = RequirementType::builtin().iter().copied().collect();
    assert_eq!(set.len(), 3);
    assert_eq!(format!("{:?}", RequirementType::Hlr), "Hlr");
    assert_eq!(format!("{}", RequirementType::Hlr), "hlr");
}

/// TC-0041-05 — The SQL coverage in the cache and the in-memory coverage of
/// the trace graph agree (both are now driven by kind roles).
// VERIFIES: LLR-0038
#[test]
fn cache_and_graph_coverage_agree() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(&dir.path().join("c.db"), 0).unwrap();

    let req = |id: &str, t: RequirementType, parent: Option<&str>| {
        let mut r = Requirement::new(id.to_string(), t, id.to_string());
        r.status = RequirementStatus::Approved;
        r.parent = parent.map(str::to_string);
        r
    };
    for r in [
        req("HLR-0001", RequirementType::Hlr, None),
        req("HLR-0002", RequirementType::Hlr, None),
        req("LLR-0001", RequirementType::Llr, Some("HLR-0001")),
        req("LLR-0002", RequirementType::Llr, Some("HLR-0001")),
        req("LLR-0003", RequirementType::Llr, None),
        req("TST-0001", RequirementType::Tst, Some("LLR-0001")),
    ] {
        cache.upsert_requirement(&r).unwrap();
    }
    for id in ["LLR-0001", "LLR-0003", "TST-0001"] {
        cache
            .insert_code_ref(&CodeRef {
                req_id: id.to_string(),
                file: PathBuf::from("src/lib.rs"),
                line: 1,
                line_end: None,
                symbol: None,
                hash: None,
            })
            .unwrap();
    }
    for target in ["LLR-0001", "TST-0001"] {
        cache
            .insert_link(&Link {
                source: "tests/t.rs".to_string(),
                target: target.to_string(),
                link_type: LinkType::Verifies,
            })
            .unwrap();
    }

    let from_cache = cache.calculate_coverage().unwrap();
    let from_graph = TraceGraph::from_cache(&cache).unwrap().calculate_coverage();
    assert_eq!(
        serde_json::to_value(&from_cache).unwrap(),
        serde_json::to_value(&from_graph).unwrap()
    );
    assert_eq!(from_cache.hlr_total, 2);
    assert_eq!(from_cache.hlr_with_llr, 1);
    assert_eq!(from_cache.llr_total, 3);
    assert_eq!(from_cache.llr_implemented, 2);
    assert_eq!(from_cache.llr_tested, 1);
    assert_eq!(
        cache.get_llrs_without_tests().unwrap(),
        vec!["LLR-0002".to_string(), "LLR-0003".to_string()]
    );
}
