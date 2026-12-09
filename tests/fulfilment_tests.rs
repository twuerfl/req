//! Tests for the fulfilment state per requirement (LLR-0058, TST-0062).
//! Requirements refined downstream are covered in `collect_tests`.

use req_engine::{Fulfilment, FulfilmentState, ReqEngine, RequirementStatus, RequirementType};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn project(tmp: &TempDir) -> PathBuf {
    let base = tmp.path().join("p");
    fs::create_dir_all(base.join("src")).unwrap();
    fs::create_dir_all(base.join("tests")).unwrap();
    ReqEngine::init(&base, Some("p")).unwrap();
    base
}

fn add(
    base: &Path,
    kind: RequirementType,
    title: &str,
    parent: Option<&str>,
    s: RequirementStatus,
) -> String {
    ReqEngine::open(base)
        .unwrap()
        .create_requirement(kind, title, parent, s)
        .unwrap()
        .id
}

fn tag(base: &Path, file: &str, tag: &str, id: &str) {
    let name = file.replace(['/', '.'], "_");
    fs::write(
        base.join(file),
        format!("// {tag}\u{3a} {id}\nfn {name}() {{\n    let x = 1;\n}}\n"),
    )
    .unwrap();
}

fn states(base: &Path) -> BTreeMap<String, FulfilmentState> {
    let e = ReqEngine::open(base).unwrap();
    e.scan(None, false).unwrap();
    e.fulfilment().unwrap()
}

fn state(base: &Path, id: &str) -> (Fulfilment, Vec<String>) {
    let s = states(base).remove(id).unwrap();
    (s.state, s.reasons)
}

use RequirementStatus::{Approved, Deprecated, Draft};

/// TC-0062-01 — implemented kinds: no code, code without test, both.
// VERIFIES: LLR-0058
#[test]
fn implemented_kinds() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    add(&base, RequirementType::Hlr, "Top", None, Approved);
    let llr = add(
        &base,
        RequirementType::Llr,
        "Low",
        Some("HLR-0001"),
        Approved,
    );
    assert_eq!(
        state(&base, &llr),
        (Fulfilment::Missing, vec!["no code".into()])
    );
    tag(&base, "src/a.rs", "REQ", &llr);
    assert_eq!(
        state(&base, &llr),
        (Fulfilment::Partial, vec!["no verifying test".into()])
    );
    tag(&base, "tests/t.rs", "VERIFIES", &llr);
    assert_eq!(state(&base, &llr), (Fulfilment::Fulfilled, vec![]));
}

/// TC-0062-02 — refined kinds follow their children; retired children do
/// not count.
// VERIFIES: LLR-0058
#[test]
fn refined_kinds() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    add(&base, RequirementType::Hlr, "Top", None, Approved);
    assert_eq!(
        state(&base, "HLR-0001"),
        (Fulfilment::Missing, vec!["no children".into()])
    );
    let a = add(&base, RequirementType::Llr, "A", Some("HLR-0001"), Approved);
    tag(&base, "src/a.rs", "REQ", &a);
    assert_eq!(
        state(&base, "HLR-0001"),
        (Fulfilment::Partial, vec![format!("child {a} partial")])
    );
    tag(&base, "tests/a.rs", "VERIFIES", &a);
    add(
        &base,
        RequirementType::Llr,
        "Old",
        Some("HLR-0001"),
        Deprecated,
    );
    assert_eq!(state(&base, "HLR-0001"), (Fulfilment::Fulfilled, vec![]));
}

/// TC-0062-03 — verification kinds, retired, suspect links and drafts.
// VERIFIES: LLR-0058
#[test]
fn verification_retired_suspect_and_draft() {
    let tmp = TempDir::new().unwrap();
    let base = project(&tmp);
    add(&base, RequirementType::Hlr, "Top", None, Approved);
    let llr = add(
        &base,
        RequirementType::Llr,
        "Low",
        Some("HLR-0001"),
        Approved,
    );
    tag(&base, "src/a.rs", "REQ", &llr);
    tag(&base, "tests/a.rs", "VERIFIES", &llr);
    // A TST counts as verified through its parent LLR, as tests tag the LLR.
    let tst = add(&base, RequirementType::Tst, "Test", Some(&llr), Approved);
    assert_eq!(state(&base, &tst).0, Fulfilment::Fulfilled);
    let bare = add(
        &base,
        RequirementType::Llr,
        "Untested",
        Some("HLR-0001"),
        Approved,
    );
    tag(&base, "src/u.rs", "REQ", &bare);
    let tst2 = add(&base, RequirementType::Tst, "Test 2", Some(&bare), Approved);
    assert_eq!(
        state(&base, &tst2),
        (Fulfilment::Missing, vec!["no verifying test".into()])
    );
    tag(&base, "tests/b.rs", "VERIFIES", &tst2);
    assert_eq!(state(&base, &tst2).0, Fulfilment::Fulfilled);

    let old = add(&base, RequirementType::Hlr, "Old", None, Deprecated);
    assert_eq!(
        state(&base, &old),
        (Fulfilment::Retired, vec!["deprecated".into()])
    );

    // The parent changes: the complete LLR becomes partial, naming it.
    let hlr = base.join("requirements/hlr/HLR-0001.md");
    let text = fs::read_to_string(&hlr).unwrap();
    fs::write(&hlr, text.replace("title: \"Top\"", "title: \"Top v2\"")).unwrap();
    assert_eq!(
        state(&base, &llr),
        (
            Fulfilment::Partial,
            vec!["parent HLR-0001 changed (suspect)".into()]
        )
    );

    // A complete draft is partial.
    let draft = add(
        &base,
        RequirementType::Llr,
        "Draft",
        Some("HLR-0001"),
        Draft,
    );
    tag(&base, "src/d.rs", "REQ", &draft);
    tag(&base, "tests/d.rs", "VERIFIES", &draft);
    assert_eq!(
        state(&base, &draft),
        (Fulfilment::Partial, vec!["draft".into()])
    );
    // Every local requirement has exactly one state.
    let all = states(&base);
    assert_eq!(
        all.len(),
        ReqEngine::open(&base)
            .unwrap()
            .list_requirements(None)
            .unwrap()
            .len()
    );
}
