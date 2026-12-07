//! Integration tests for suspect-link detection (LLR-0041).
// VERIFIES: TST-0044

use req_engine::adapter::markdown::set_parent_hashes_in_content;
use req_engine::suspect::content_hash;
use req_engine::{ReqEngine, Requirement, RequirementStatus, RequirementType, Severity};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn setup(tmp: &TempDir) -> ReqEngine {
    ReqEngine::init(tmp.path(), Some("suspect")).unwrap();
    ReqEngine::open(tmp.path()).unwrap()
}

fn create(
    engine: &ReqEngine,
    t: RequirementType,
    title: &str,
    parent: Option<&str>,
) -> Requirement {
    engine
        .create_requirement(t, title, parent, RequirementStatus::Approved)
        .unwrap()
}

/// Replace `from` by `to` in a requirement's file.
fn edit_file(engine: &ReqEngine, req: &Requirement, from: &str, to: &str) {
    let path = engine.requirement_path(req);
    let content = fs::read_to_string(&path).unwrap();
    assert!(content.contains(from), "{from:?} not in {content}");
    fs::write(&path, content.replacen(from, to, 1)).unwrap();
}

// ── TC-0044-01: hash ─────────────────────────────────────────────────────────

/// TC-0044-01 — The content hash covers title, text and status and ignores
/// line endings and surrounding whitespace.
// VERIFIES: LLR-0041
#[test]
fn content_hash_covers_normative_content_only() {
    let mut r = Requirement::new("HLR-0001".into(), RequirementType::Hlr, "Title".into());
    r.text = "Line one\nLine two".into();
    let h = content_hash(&r);
    assert_eq!(h.len(), 16);
    assert!(h.chars().all(|c| c.is_ascii_hexdigit()));

    let mut crlf = r.clone();
    crlf.text = "Line one\r\nLine two\r\n\n".into();
    assert_eq!(content_hash(&crlf), h, "line endings must not matter");

    let mut other = r.clone();
    other.attributes.insert("k".into(), "v".into());
    other.aliases.push("_x".into());
    assert_eq!(content_hash(&other), h, "metadata is not normative");

    // Ticking acceptance criteria is not a content change (LLR-0041).
    let mut criteria = r.clone();
    criteria.text = "Line one\n\n- [ ] Criterion A\n  - [ ] nested".into();
    let unticked = content_hash(&criteria);
    criteria.text = "Line one\n\n- [x] Criterion A\n  - [X] nested".into();
    assert_eq!(
        content_hash(&criteria),
        unticked,
        "checkbox state is not normative"
    );
    criteria.text = "Line one\n\n- [x] Criterion B\n  - [X] nested".into();
    assert_ne!(
        content_hash(&criteria),
        unticked,
        "criterion text is normative"
    );

    for change in [
        |r: &mut Requirement| r.title = "Other".into(),
        |r: &mut Requirement| r.text = "Line one\nLine 2".into(),
        |r: &mut Requirement| r.status = RequirementStatus::Deprecated,
    ] {
        let mut changed = r.clone();
        change(&mut changed);
        assert_ne!(content_hash(&changed), h);
    }
}

// ── TC-0044-02: recorded on create ───────────────────────────────────────────

/// TC-0044-02 — Creating a child records the parent's hash in file and cache.
// VERIFIES: LLR-0041
#[test]
fn create_records_parent_hash() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = create(&engine, RequirementType::Hlr, "Parent", None);
    let llr = create(&engine, RequirementType::Llr, "Child", Some(&hlr.id));

    let hash = content_hash(&engine.cache().get_requirement(&hlr.id).unwrap().unwrap());
    assert_eq!(llr.parent_hashes.get(&hlr.id), Some(&hash));
    let file = fs::read_to_string(engine.requirement_path(&llr)).unwrap();
    assert!(
        file.contains(&format!(
            "\nparent: {}\nparent_hashes:\n  {}: {}\n",
            hlr.id, hlr.id, hash
        )),
        "{file}"
    );
    let cached = engine.cache().get_requirement(&llr.id).unwrap().unwrap();
    assert_eq!(cached.parent_hashes, llr.parent_hashes);
    assert!(engine.gaps().unwrap().suspect.is_empty());
    assert!(engine.gaps().unwrap().unconfirmed.is_empty());
}

// ── TC-0044-03: changed parent → suspect ─────────────────────────────────────

/// TC-0044-03 — A changed parent marks its direct children suspect (gaps
/// and a warning in check); other links stay confirmed.
// VERIFIES: LLR-0041
#[test]
fn changed_parent_marks_direct_children_suspect() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let changed = create(&engine, RequirementType::Hlr, "Changed", None);
    let stable = create(&engine, RequirementType::Hlr, "Stable", None);
    let child = create(&engine, RequirementType::Llr, "Child", Some(&changed.id));
    let other = create(&engine, RequirementType::Llr, "Other", Some(&stable.id));
    let grandchild = create(&engine, RequirementType::Tst, "Test", Some(&child.id));

    edit_file(
        &engine,
        &changed,
        "title: \"Changed\"",
        "title: \"Changed again\"",
    );
    engine.scan(None, false).unwrap();

    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.suspect, vec![child.id.clone()]);
    assert!(!gaps.suspect.contains(&other.id));
    assert!(
        !gaps.suspect.contains(&grandchild.id),
        "only direct children"
    );
    assert!(!gaps.is_empty());

    let issue = engine
        .validate()
        .unwrap()
        .into_iter()
        .find(|i| {
            i.requirement_id.as_deref() == Some(child.id.as_str()) && i.message.contains("suspect")
        })
        .expect("suspect warning");
    assert_eq!(issue.severity, Severity::Warning);
    assert_eq!(
        issue.message,
        format!(
            "LLR '{}' is suspect: parent {} changed since it was confirmed (review, then `req confirm {}`)",
            child.id, changed.id, child.id
        )
    );

    // A status change is a normative change as well.
    edit_file(&engine, &stable, "status: approved", "status: deprecated");
    engine.scan(None, false).unwrap();
    assert!(engine.gaps().unwrap().suspect.contains(&other.id));
}

// ── TC-0044-04: confirm ──────────────────────────────────────────────────────

/// TC-0044-04 — `confirm` clears the suspect state and changes only the
/// `parent_hashes` block of the file.
// VERIFIES: LLR-0041
#[test]
fn confirm_updates_only_the_hash_block() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = create(&engine, RequirementType::Hlr, "Parent", None);
    let llr = create(&engine, RequirementType::Llr, "Child", Some(&hlr.id));
    edit_file(&engine, &hlr, "title: \"Parent\"", "title: \"Parent v2\"");
    engine.scan(None, false).unwrap();
    assert_eq!(engine.gaps().unwrap().suspect, vec![llr.id.clone()]);

    let path = engine.requirement_path(&llr);
    let before = fs::read_to_string(&path).unwrap();
    assert!(engine.confirm(&llr.id).unwrap());
    let after = fs::read_to_string(&path).unwrap();

    let changed: Vec<(&str, &str)> = before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert!(changed[0].0.starts_with(&format!("  {}: ", hlr.id)));
    assert_eq!(before.lines().count(), after.lines().count());

    assert!(engine.gaps().unwrap().suspect.is_empty());
    assert!(!engine.confirm(&llr.id).unwrap(), "already confirmed");
}

// ── TC-0044-05: legacy files ─────────────────────────────────────────────────

/// TC-0044-05 — Links without a stored hash are unconfirmed (gaps only, no
/// check issue) until `confirm_all` records them.
// VERIFIES: LLR-0041
#[test]
fn legacy_links_are_unconfirmed_until_confirmed() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = create(&engine, RequirementType::Hlr, "Parent", None);
    let llr = create(&engine, RequirementType::Llr, "Child", Some(&hlr.id));
    // Simulate a file written before LLR-0041.
    let path = engine.requirement_path(&llr);
    let mut legacy = llr.clone();
    legacy.parent_hashes.clear();
    let content = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        set_parent_hashes_in_content(&content, &legacy).unwrap(),
    )
    .unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("parent_hashes"));
    engine.scan(None, false).unwrap();

    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.unconfirmed, vec![llr.id.clone()]);
    assert!(gaps.suspect.is_empty());
    // Informational only: no check issue mentions the link.
    assert!(
        engine
            .validate()
            .unwrap()
            .iter()
            .all(|i| !i.message.contains("suspect") && !i.message.contains("confirm")),
    );

    assert_eq!(engine.confirm_all().unwrap(), vec![llr.id.clone()]);
    assert!(engine.gaps().unwrap().unconfirmed.is_empty());
    assert!(engine.confirm_all().unwrap().is_empty());
}

// ── TC-0044-06: several parents ──────────────────────────────────────────────

/// TC-0044-06 — With several parents, only the changed one is named.
// VERIFIES: LLR-0041
#[test]
fn only_changed_parent_is_reported() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let a = create(&engine, RequirementType::Hlr, "A", None);
    let b = create(&engine, RequirementType::Hlr, "B", None);
    let mut child = Requirement::new("LLR-0001".into(), RequirementType::Llr, "C".into());
    child.set_parents(vec![a.id.clone(), b.id.clone()]);
    engine.store_requirements(&[child.clone()]).unwrap();
    let stored = engine.cache().get_requirement("LLR-0001").unwrap().unwrap();
    assert_eq!(stored.parent_hashes.len(), 2);

    edit_file(&engine, &b, "title: \"B\"", "title: \"B2\"");
    engine.scan(None, false).unwrap();
    let issue = engine
        .validate()
        .unwrap()
        .into_iter()
        .find(|i| i.requirement_id.as_deref() == Some("LLR-0001") && i.message.contains("suspect"))
        .unwrap();
    assert!(
        issue.message.contains(&format!("parent {} changed", b.id)),
        "{}",
        issue.message
    );
    assert!(!issue.message.contains(&a.id), "{}", issue.message);
}

// ── TC-0044-07: import ───────────────────────────────────────────────────────

/// TC-0044-07 — Importing records parent hashes (parents may be part of the
/// same import).
// VERIFIES: LLR-0041
#[test]
fn import_records_parent_hashes() {
    let tmp = TempDir::new().unwrap();
    let engine = setup(&tmp);
    let hlr = Requirement::new("HLR-0001".into(), RequirementType::Hlr, "H".into());
    let mut llr = Requirement::new("LLR-0001".into(), RequirementType::Llr, "L".into());
    llr.parent = Some("HLR-0001".into());
    let json = tmp.path().join("in.json");
    fs::write(
        &json,
        serde_json::to_string(&vec![hlr.clone(), llr]).unwrap(),
    )
    .unwrap();

    engine.import(&json, "json", None).unwrap();
    let stored = engine.cache().get_requirement("LLR-0001").unwrap().unwrap();
    let parent = engine.cache().get_requirement("HLR-0001").unwrap().unwrap();
    assert_eq!(
        stored.parent_hashes.get("HLR-0001"),
        Some(&content_hash(&parent))
    );
    let file = fs::read_to_string(tmp.path().join("requirements/llr/LLR-0001.md")).unwrap();
    assert!(file.contains("parent_hashes:"), "{file}");
}

// ── TC-0044-08: frontmatter editing ──────────────────────────────────────────

/// TC-0044-08 — The hash block is inserted after a (block-list) `parent`
/// field, replaced in place, removed when empty, and CRLF is preserved.
// VERIFIES: LLR-0041
#[test]
fn hash_block_editing_preserves_the_rest_of_the_file() {
    let content = "---\r\nid: LLR-0001\r\ntype: llr\r\nparent:\r\n  - HLR-0001\r\n  - HLR-0002\r\nstatus: approved\r\n---\r\n\r\nBody\r\n";
    let mut req = Requirement::new("LLR-0001".into(), RequirementType::Llr, "x".into());
    req.parent_hashes.insert("HLR-0001".into(), "aaaa".into());
    req.parent_hashes.insert("HLR-0002".into(), "bbbb".into());

    let once = set_parent_hashes_in_content(content, &req).unwrap();
    assert_eq!(
        once,
        "---\r\nid: LLR-0001\r\ntype: llr\r\nparent:\r\n  - HLR-0001\r\n  - HLR-0002\r\nparent_hashes:\r\n  HLR-0001: aaaa\r\n  HLR-0002: bbbb\r\nstatus: approved\r\n---\r\n\r\nBody\r\n"
    );

    req.parent_hashes.insert("HLR-0002".into(), "cccc".into());
    let twice = set_parent_hashes_in_content(&once, &req).unwrap();
    assert_eq!(twice, once.replace("bbbb", "cccc"));

    req.parent_hashes.clear();
    assert_eq!(set_parent_hashes_in_content(&twice, &req).unwrap(), content);

    assert!(set_parent_hashes_in_content("no frontmatter", &req).is_err());
}

// ── TC-0044-09: CLI and MCP ──────────────────────────────────────────────────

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

/// TC-0044-09 — `req gaps` lists suspect links, `req check --strict` fails
/// on them, and `req confirm` clears them.
// VERIFIES: LLR-0041
#[test]
fn cli_reports_and_confirms_suspect_links() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    {
        let engine = setup(&tmp);
        let hlr = create(&engine, RequirementType::Hlr, "Parent", None);
        create(&engine, RequirementType::Llr, "Child", Some(&hlr.id));
        create(&engine, RequirementType::Llr, "Child 2", Some(&hlr.id));
        edit_file(&engine, &hlr, "title: \"Parent\"", "title: \"Parent v2\"");
    }

    let (_, out) = run(base, &["scan"]);
    let (_, out2) = run(base, &["gaps"]);
    assert!(
        out2.contains("Suspect links (parent changed since confirmation):"),
        "{out}{out2}"
    );
    assert!(out2.contains("  - LLR-0001"), "{out2}");
    let (ok, out) = run(base, &["check", "--strict"]);
    assert!(!ok, "{out}");
    assert!(out.contains("is suspect"), "{out}");

    let (ok, out) = run(base, &["confirm", "LLR-0001"]);
    assert!(ok, "{out}");
    assert!(out.contains("LLR-0001 confirmed"), "{out}");
    let (ok, out) = run(base, &["confirm"]);
    assert!(!ok, "ID or --all required: {out}");

    // Confirming is a person's decision: CLI only, not offered via MCP
    // (LLR-0048).
    let (ok, out) = run(base, &["confirm", "--all"]);
    assert!(ok && out.contains("LLR-0002"), "{out}");

    let (_, out) = run(base, &["check"]);
    assert!(!out.contains("suspect"), "{out}");
}
