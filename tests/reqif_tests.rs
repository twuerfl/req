//! Integration tests for the ReqIF adapter.
// REQ: TST-0012
// REQ: TST-0034
// VERIFIES: LLR-0009
//!
//! TC-001 through TC-005 and TC-007 (TST-0012) compile and run in the default build.
//! TC-006 (TST-0012) and TC-001/TC-002 (TST-0034) are gated on `#[cfg(feature = "reqif")]`.

use req_engine::adapter::RequirementAdapter;
use req_engine::adapter::reqif::{ReqIfAdapter, ReqIfMapping};
use req_engine::{RequirementStatus, RequirementType};
use std::path::Path;

// ── TC-001 — can_handle accepts ReqIF extensions ──────────────────────────

#[test]
fn can_handle_accepts_reqif() {
    let adapter = ReqIfAdapter::new();
    assert!(adapter.can_handle(Path::new("spec.reqif")));
}

#[test]
fn can_handle_accepts_reqifz() {
    let adapter = ReqIfAdapter::new();
    assert!(adapter.can_handle(Path::new("spec.reqifz")));
}

#[test]
fn can_handle_rejects_other_extensions() {
    let adapter = ReqIfAdapter::new();
    assert!(!adapter.can_handle(Path::new("spec.json")));
    assert!(!adapter.can_handle(Path::new("spec.xml")));
    assert!(!adapter.can_handle(Path::new("spec.md")));
    assert!(!adapter.can_handle(Path::new("spec")));
}

// ── TC-002 — map_type maps known spec-type strings ────────────────────────

#[test]
fn map_type_hlr() {
    let adapter = ReqIfAdapter::new();
    assert_eq!(adapter.map_type("HLR"), RequirementType::Hlr);
    assert_eq!(adapter.map_type("HIGH"), RequirementType::Hlr);
}

#[test]
fn map_type_llr() {
    let adapter = ReqIfAdapter::new();
    assert_eq!(adapter.map_type("LLR"), RequirementType::Llr);
    assert_eq!(adapter.map_type("unknown_type"), RequirementType::Llr);
}

#[test]
fn map_type_tst() {
    let adapter = ReqIfAdapter::new();
    assert_eq!(adapter.map_type("TST"), RequirementType::Tst);
    assert_eq!(adapter.map_type("TEST"), RequirementType::Tst);
}

// ── TC-003 — map_status maps known status strings ─────────────────────────

#[test]
fn map_status_known_values() {
    let adapter = ReqIfAdapter::new();
    assert_eq!(adapter.map_status("approved"), RequirementStatus::Approved);
    assert_eq!(adapter.map_status("draft"), RequirementStatus::Draft);
    assert_eq!(
        adapter.map_status("deprecated"),
        RequirementStatus::Deprecated
    );
    assert_eq!(adapter.map_status("rejected"), RequirementStatus::Rejected);
}

#[test]
fn map_status_unknown_defaults_to_draft() {
    let adapter = ReqIfAdapter::new();
    assert_eq!(adapter.map_status("unknown"), RequirementStatus::Draft);
}

// ── TC-004 — ReqIfMapping::default() contains expected attribute names ────

#[test]
fn default_mapping_attribute_names() {
    let m = ReqIfMapping::default();
    assert_eq!(m.id_attribute, "ReqIF.ForeignID");
    assert_eq!(m.text_attribute, "ReqIF.Content");
    assert_eq!(m.title_attribute.as_deref(), Some("ReqIF.Name"));
    assert_eq!(m.status_attribute.as_deref(), Some("ReqIF.Status"));
}

#[test]
fn default_mapping_status_round_trips() {
    let m = ReqIfMapping::default();
    for status in ["approved", "draft", "deprecated", "rejected"] {
        let mapped = m.status_mapping.get(status);
        assert_eq!(
            mapped.map(|s| s.as_str()),
            Some(status),
            "mapping missing for {status}"
        );
    }
}

// ── TC-005 — read() without feature returns config error ──────────────────

#[cfg(not(feature = "reqif"))]
#[test]
fn read_without_feature_returns_config_error() {
    let adapter = ReqIfAdapter::new();
    let result = adapter.read(Path::new("spec.reqif"));
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("reqif"), "expected 'reqif' in error: {msg}");
}

// ── TC-006 — read() with feature rejects non-ReqIF extension ─────────────

#[cfg(feature = "reqif")]
#[test]
fn read_with_feature_rejects_wrong_extension() {
    let adapter = ReqIfAdapter::new();
    let result = adapter.read(Path::new("spec.json"));
    assert!(result.is_err());
}

// ── TC-007 — write() without feature returns config error ─────────────────

#[cfg(not(feature = "reqif"))]
#[test]
fn write_without_feature_returns_config_error() {
    let adapter = ReqIfAdapter::new();
    let result = adapter.write(&[], Path::new("out.reqif"));
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("reqif"), "expected 'reqif' in error: {msg}");
}

// ── TST-0034: Full roundtrip tests (require --features reqif) ─────────────

/// TC-001 — Import fixture .reqif file yields correctly typed requirements.
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn import_fixture_reqif_yields_correct_types() {
    use std::path::PathBuf;
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample.reqif");

    let adapter = ReqIfAdapter::new();
    let result = adapter.read(&fixture);
    assert!(result.is_ok(), "import failed: {:?}", result.err());

    let reqs = result.unwrap();
    assert!(
        !reqs.is_empty(),
        "expected at least one requirement from fixture"
    );

    for req in &reqs {
        assert!(
            matches!(
                req.req_type,
                RequirementType::Hlr | RequirementType::Llr | RequirementType::Tst
            ),
            "unexpected req_type for {}: {:?}",
            req.id,
            req.req_type
        );
    }
}

/// TC-002 — Export requirements to .reqif then re-import: IDs and titles survive.
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn reqif_roundtrip_preserves_ids_and_titles() {
    use req_lib::Requirement;
    use tempfile::TempDir;

    let dir = TempDir::new().unwrap();
    let out_path = dir.path().join("roundtrip.reqif");

    let mut hlr = Requirement::new(
        "HLR-RT-01".to_string(),
        RequirementType::Hlr,
        "Roundtrip high-level req".to_string(),
    );
    hlr.text = "HLR description".to_string();

    let mut llr = Requirement::new(
        "LLR-RT-01".to_string(),
        RequirementType::Llr,
        "Roundtrip low-level req".to_string(),
    );
    llr.text = "LLR description".to_string();

    let original = vec![hlr, llr];
    let adapter = ReqIfAdapter::new();

    adapter
        .write(&original, &out_path)
        .expect("export to .reqif should succeed");

    let imported = adapter
        .read(&out_path)
        .expect("re-import of exported .reqif should succeed");

    assert_eq!(
        imported.len(),
        original.len(),
        "roundtrip: requirement count mismatch"
    );

    let original_ids: Vec<&str> = original.iter().map(|r| r.id.as_str()).collect();
    for req in &imported {
        assert!(
            original_ids.contains(&req.id.as_str()),
            "roundtrip: imported id '{}' not in original set",
            req.id
        );
    }

    let original_titles: std::collections::HashMap<&str, &str> = original
        .iter()
        .map(|r| (r.id.as_str(), r.title.as_str()))
        .collect();
    for req in &imported {
        if let Some(&orig_title) = original_titles.get(req.id.as_str()) {
            assert_eq!(
                req.title, orig_title,
                "roundtrip: title mismatch for {}",
                req.id
            );
        }
    }
}

#[cfg(feature = "reqif")]
fn reqif_requirement(
    id: &str,
    req_type: RequirementType,
    title: &str,
    text: &str,
    status: RequirementStatus,
) -> req_lib::Requirement {
    let mut req = req_lib::Requirement::new(id.to_string(), req_type, title.to_string());
    req.text = text.to_string();
    req.status = status;
    req
}

/// TC-005 — Fixture import maps every attribute (id, title, text, status, type, UUID).
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn import_fixture_maps_all_fields() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample.reqif");
    let reqs = ReqIfAdapter::new().read(&fixture).unwrap();
    assert_eq!(reqs.len(), 2);

    let hlr = reqs.iter().find(|r| r.id == "HLR-FIXTURE-01").unwrap();
    assert_eq!(hlr.req_type, RequirementType::Hlr);
    assert_eq!(hlr.title, "Fixture High-Level Requirement");
    assert_eq!(hlr.text, "A high-level requirement for testing.");
    assert_eq!(hlr.status, RequirementStatus::Approved);
    assert_eq!(hlr.aliases, vec!["_obj_hlr1".to_string()]);

    let llr = reqs.iter().find(|r| r.id == "LLR-FIXTURE-01").unwrap();
    assert_eq!(llr.req_type, RequirementType::Llr);
    assert_eq!(llr.status, RequirementStatus::Draft);
    assert_eq!(llr.aliases, vec!["_obj_llr1".to_string()]);
}

/// TC-006 — Roundtrip preserves text verbatim (newlines, tabs, XML specials,
/// non-ASCII), status and type, for both .reqif and .reqifz.
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn reqif_roundtrip_preserves_content_status_and_type() {
    let original = vec![
        reqif_requirement(
            "HLR-0001",
            RequirementType::Hlr,
            "Quotes \" & <angle> brackets",
            "## Description\n\nLine one\r\n\tindented & <b>not html</b>\nÜmlaut ✓  ",
            RequirementStatus::Approved,
        ),
        reqif_requirement(
            "LLR-0001",
            RequirementType::Llr,
            "Low level",
            "",
            RequirementStatus::Deprecated,
        ),
        reqif_requirement(
            "TST-0001",
            RequirementType::Tst,
            "Test",
            "x",
            RequirementStatus::Rejected,
        ),
    ];

    let dir = tempfile::TempDir::new().unwrap();
    for name in ["out.reqif", "out.reqifz"] {
        let path = dir.path().join(name);
        let adapter = ReqIfAdapter::new();
        adapter.write(&original, &path).unwrap();
        let imported = adapter.read(&path).unwrap();
        assert_eq!(imported.len(), original.len(), "{name}: count");
        for (orig, back) in original.iter().zip(&imported) {
            assert_eq!(back.id, orig.id, "{name}: id");
            assert_eq!(back.title, orig.title, "{name}: title of {}", orig.id);
            assert_eq!(back.text, orig.text, "{name}: text of {}", orig.id);
            assert_eq!(back.status, orig.status, "{name}: status of {}", orig.id);
            assert_eq!(back.req_type, orig.req_type, "{name}: type of {}", orig.id);
        }
    }
}

/// TC-007 — Re-exporting an imported requirement keeps its ReqIF identifier,
/// and identical input produces byte-identical output.
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn reqif_reexport_preserves_identifier_and_is_deterministic() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample.reqif");
    let adapter = ReqIfAdapter::new();
    let reqs = adapter.read(&fixture).unwrap();

    let dir = tempfile::TempDir::new().unwrap();
    let first = dir.path().join("a.reqif");
    let second = dir.path().join("b.reqif");
    adapter.write(&reqs, &first).unwrap();
    adapter.write(&reqs, &second).unwrap();

    let xml = std::fs::read_to_string(&first).unwrap();
    assert!(
        xml.contains(r#"IDENTIFIER="_obj_hlr1""#),
        "UUID lost:\n{xml}"
    );
    assert!(
        xml.contains(r#"IDENTIFIER="_obj_llr1""#),
        "UUID lost:\n{xml}"
    );
    assert_eq!(xml, std::fs::read_to_string(&second).unwrap());

    let again = adapter.read(&first).unwrap();
    assert_eq!(again[0].aliases, vec!["_obj_hlr1".to_string()]);
}

/// TC-008 — Through the engine (store, cache rebuild, scan, list) a re-export
/// keeps the imported ReqIF identifiers and is byte-identical across scans.
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn reqif_reexport_via_engine_keeps_identifiers_across_scans() {
    use req_engine::ReqEngine;

    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample.reqif");
    let dir = tempfile::TempDir::new().unwrap();
    let base = dir.path();
    ReqEngine::init(base, Some("reqif")).unwrap();
    let adapter = ReqIfAdapter::new();
    {
        let engine = ReqEngine::open(base).unwrap();
        engine
            .store_requirements(&adapter.read(&fixture).unwrap())
            .unwrap();
    }
    // Rebuild from the Markdown files only.
    std::fs::remove_file(base.join(".req/cache.db")).unwrap();

    let export = |name: &str| {
        let engine = ReqEngine::open(base).unwrap();
        engine.scan(None, false).unwrap();
        let path = base.join(name);
        adapter
            .write(&engine.list_requirements(None).unwrap(), &path)
            .unwrap();
        std::fs::read_to_string(path).unwrap()
    };
    let first = export("a.reqif");
    std::thread::sleep(std::time::Duration::from_millis(20));
    let second = export("b.reqif");

    assert!(first.contains(r#"IDENTIFIER="_obj_hlr1""#), "{first}");
    assert!(first.contains(r#"IDENTIFIER="_obj_llr1""#), "{first}");
    assert_eq!(first, second, "re-export after rescan must be identical");
}

/// TC-009 — Upper-case extensions are accepted and type/attribute names that
/// sanitise to the same XML ID still yield unique IDENTIFIERs.
// VERIFIES: TST-0034
#[cfg(feature = "reqif")]
#[test]
fn reqif_uppercase_extension_and_unique_identifiers() {
    let mapping = ReqIfMapping {
        hlr_type: Some("Sys Req".to_string()),
        llr_type: Some("Sys_Req".to_string()),
        ..ReqIfMapping::default()
    };
    let adapter = ReqIfAdapter::with_mapping(mapping);
    let reqs = vec![
        reqif_requirement(
            "HLR-0001",
            RequirementType::Hlr,
            "H",
            "h",
            RequirementStatus::Approved,
        ),
        reqif_requirement(
            "LLR-0001",
            RequirementType::Llr,
            "L",
            "l",
            RequirementStatus::Draft,
        ),
    ];
    let dir = tempfile::TempDir::new().unwrap();
    for name in ["OUT.REQIF", "OUT.REQIFZ"] {
        let path = dir.path().join(name);
        adapter.write(&reqs, &path).unwrap();
        let back = adapter.read(&path).unwrap();
        assert_eq!(back.len(), 2, "{name}");
        assert_eq!(back[0].req_type, RequirementType::Hlr, "{name}");
        assert_eq!(back[1].req_type, RequirementType::Llr, "{name}");
    }

    let xml = std::fs::read_to_string(dir.path().join("OUT.REQIF")).unwrap();
    let ids: Vec<&str> = xml
        .split("IDENTIFIER=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    let unique: std::collections::HashSet<&&str> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "duplicate IDENTIFIER in {ids:?}");
}

/// TC-0055-10 — a ReqIF object without an ID is an error, not `REQ-<n>`;
/// a ReqIF import records its source, so a later change is stale
/// (follow-up review B14).
// VERIFIES: LLR-0051
#[cfg(feature = "reqif")]
#[test]
fn reqif_import_needs_ids_and_tracks_its_source() {
    use req_engine::ReqEngine;
    use req_lib::Requirement;
    use tempfile::TempDir;

    let dir = TempDir::new().unwrap();
    let base = dir.path();
    ReqEngine::init(base, Some("p")).unwrap();
    let file = base.join("spec.reqif");
    let mut hlr = Requirement::new("HLR-0001".into(), RequirementType::Hlr, "Top".into());
    hlr.status = RequirementStatus::Draft;
    ReqIfAdapter::new().write(&[hlr], &file).unwrap();

    let no_id = ReqIfAdapter::with_mapping(ReqIfMapping {
        id_attribute: "NO-SUCH-ATTRIBUTE".into(),
        ..ReqIfMapping::default()
    });
    let err = no_id.read(&file).unwrap_err().to_string();
    assert!(err.contains("has no 'NO-SUCH-ATTRIBUTE' value"), "{err}");

    let engine = ReqEngine::open(base).unwrap();
    engine
        .import_read(ReqIfAdapter::new().read(&file).unwrap(), &file, None)
        .unwrap();
    assert!(engine.gaps_full().unwrap().import_stale.is_empty());
    let mut changed = Requirement::new("HLR-0001".into(), RequirementType::Hlr, "Top v2".into());
    changed.status = RequirementStatus::Draft;
    ReqIfAdapter::new().write(&[changed], &file).unwrap();
    engine.scan(None, false).unwrap();
    assert_eq!(engine.gaps_full().unwrap().import_stale, ["HLR-0001"]);
}
