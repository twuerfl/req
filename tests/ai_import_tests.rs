//! Integration tests for AI suggestion import and provenance tracking.
// REQ: TST-0007
// VERIFIES: LLR-0012

use req_engine::ai_import::{AiSuggestion, AiSuggestions, ImportOptions};
use req_engine::config::{Config, UpstreamSpec};
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use std::fs;
use std::path::Path;

fn suggestions(items: Vec<AiSuggestion>) -> AiSuggestions {
    AiSuggestions {
        source: Some("test-model".to_string()),
        generated_at: None,
        suggestions: items,
    }
}

fn suggestion(kind: &str, title: &str, id: Option<&str>, parent: Option<&str>) -> AiSuggestion {
    AiSuggestion {
        id: id.map(str::to_string),
        req_type: kind.to_string(),
        title: title.to_string(),
        text: format!("{title} text."),
        parent: parent.map(str::to_string),
        rationale: None,
    }
}

/// A fresh project; returns its directory guard and root.
fn project() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_path_buf();
    ReqEngine::init(&base, Some("p")).unwrap();
    (dir, base)
}

fn import(base: &Path, items: Vec<AiSuggestion>) -> req_engine::ai_import::ImportResult {
    ReqEngine::open(base)
        .unwrap()
        .import_ai(suggestions(items), ImportOptions::default())
        .unwrap()
}

fn titles(base: &Path, kind: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = fs::read_dir(base.join("requirements").join(kind))
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| {
            let text = fs::read_to_string(&p).unwrap();
            let title = text
                .lines()
                .find_map(|l| l.strip_prefix("title: "))
                .unwrap()
                .to_string();
            (p.file_name().unwrap().to_string_lossy().into_owned(), title)
        })
        .collect();
    out.sort();
    out
}

/// TC-001: All AI-imported requirements are forced to draft status.
// VERIFIES: TST-0007 TC-001
#[test]
fn test_import_forces_draft_status() {
    let (_d, base) = project();
    let result = import(
        &base,
        vec![suggestion("hlr", "AI-generated HLR", None, None)],
    );
    assert_eq!(result.imported.len(), 1);
    assert_eq!(result.imported[0].status, RequirementStatus::Draft);
    let on_disk = ReqEngine::open(&base)
        .unwrap()
        .cache()
        .get_requirement("HLR-0001")
        .unwrap()
        .unwrap();
    assert_eq!(on_disk.status, RequirementStatus::Draft);
    assert_eq!(on_disk.attributes["source"], "ai-suggestion");
    assert_eq!(on_disk.attributes["provenance"], "test-model");
}

/// TC-002: Provided IDs with invalid format (or of another kind) are rejected.
// VERIFIES: TST-0007 TC-002
#[test]
fn test_import_rejects_invalid_id_format() {
    let (_d, base) = project();
    let result = import(
        &base,
        vec![
            suggestion("hlr", "Bad ID", Some("INVALID-FORMAT"), None),
            suggestion("hlr", "Wrong kind", Some("TST-0001"), None),
        ],
    );
    assert!(result.imported.is_empty());
    assert_eq!(result.errors.len(), 2, "{:?}", result.errors);
}

/// TC-003: LLR without parent is rejected; a valid parent is accepted.
// VERIFIES: TST-0007 TC-003
#[test]
fn test_import_parent_rules() {
    let (_d, base) = project();
    let result = import(&base, vec![suggestion("llr", "Orphan LLR", None, None)]);
    assert!(result.imported.is_empty());
    assert_eq!(result.skipped.len(), 1);
    let result = import(
        &base,
        vec![suggestion("llr", "Lost", None, Some("HLR-0009"))],
    );
    assert!(result.errors[0].contains("Parent 'HLR-0009' not found"));

    ReqEngine::open(&base)
        .unwrap()
        .create_requirement(
            RequirementType::Hlr,
            "Parent",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    let result = import(
        &base,
        vec![suggestion("llr", "Valid LLR", None, Some("HLR-0001"))],
    );
    assert_eq!(result.imported.len(), 1);
    assert_eq!(result.imported[0].parent.as_deref(), Some("HLR-0001"));
    assert!(
        result.imported[0].parent_hashes.contains_key("HLR-0001"),
        "parent hash recorded"
    );
}

/// TC-004: Existing IDs are rejected; IDs are generated when not provided.
// VERIFIES: TST-0007 TC-004
#[test]
fn test_import_rejects_duplicate_id() {
    let (_d, base) = project();
    import(&base, vec![suggestion("hlr", "Existing", None, None)]);
    let result = import(
        &base,
        vec![suggestion("hlr", "Duplicate", Some("HLR-0001"), None)],
    );
    assert!(result.imported.is_empty());
    assert_eq!(result.skipped[0].1, "ID already exists");
}

/// TC-001 dry-run: dry_run=true writes neither files nor cache.
// VERIFIES: TST-0007 TC-001
#[test]
fn test_import_dry_run_does_not_persist() {
    let (_d, base) = project();
    let engine = ReqEngine::open(&base).unwrap();
    let result = engine
        .import_ai(
            suggestions(vec![suggestion("hlr", "Dry-run HLR", None, None)]),
            ImportOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(result.imported.len(), 1);
    assert!(engine.cache().get_all_requirements().unwrap().is_empty());
    assert!(titles(&base, "hlr").is_empty());
}

/// TC-007: An existing requirement file is never overwritten, even when the
/// cache does not know it (fresh clone before the first scan).
// VERIFIES: TST-0007 TC-007
#[test]
fn test_import_never_overwrites_existing_files() {
    let (_d, base) = project();
    ReqEngine::open(&base)
        .unwrap()
        .create_requirement(
            RequirementType::Hlr,
            "Approved original",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    fs::remove_file(base.join(".req/cache.db")).unwrap();

    let result = import(&base, vec![suggestion("hlr", "AI suggestion", None, None)]);
    assert_eq!(result.imported[0].id, "HLR-0002");
    assert_eq!(
        titles(&base, "hlr"),
        [
            (
                "HLR-0001.md".to_string(),
                "\"Approved original\"".to_string()
            ),
            ("HLR-0002.md".to_string(), "\"AI suggestion\"".to_string()),
        ]
    );
    let result = import(
        &base,
        vec![suggestion("hlr", "Clash", Some("HLR-0001"), None)],
    );
    assert!(result.imported.is_empty());

    // The write path itself refuses an existing file (all or nothing).
    let engine = ReqEngine::open(&base).unwrap();
    let existing = engine.cache().get_requirement("HLR-0002").unwrap().unwrap();
    let mut fresh = existing.clone();
    fresh.id = "HLR-0003".to_string();
    assert!(engine.create_requirements(&[fresh, existing]).is_err());
    assert!(!base.join("requirements/hlr/HLR-0003.md").exists());
}

/// TC-008: IDs are unique within one batch.
// VERIFIES: TST-0007 TC-008
#[test]
fn test_import_ids_unique_within_batch() {
    let (_d, base) = project();
    let result = import(
        &base,
        vec![
            suggestion("hlr", "First", None, None),
            suggestion("hlr", "Second", None, None),
            suggestion("hlr", "Third", Some("HLR-0002"), None),
            suggestion("hlr", "Fourth", Some("HLR-0007"), None),
            suggestion("hlr", "Fifth", Some("HLR-0007"), None),
        ],
    );
    let ids: Vec<&str> = result.imported.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["HLR-0001", "HLR-0002", "HLR-0007"]);
    assert_eq!(result.skipped.len(), 2, "{:?}", result.skipped);
    assert_eq!(titles(&base, "hlr").len(), 3);
}

/// TC-009: Parents may be upstream or earlier in the batch; project-defined
/// kinds only accept permitted parent kinds.
// VERIFIES: TST-0007 TC-009
#[test]
fn test_import_parents_in_batch_upstream_and_kind_rules() {
    // Parent earlier in the same batch.
    let (_d, base) = project();
    let result = import(
        &base,
        vec![
            suggestion("hlr", "Top", Some("HLR-0005"), None),
            suggestion("llr", "Below", None, Some("HLR-0005")),
        ],
    );
    assert_eq!(result.imported.len(), 2, "{:?}", result.errors);
    assert!(result.imported[1].parent_hashes.contains_key("HLR-0005"));

    // Upstream parent from a pulled baseline.
    let tmp = tempfile::tempdir().unwrap();
    let sys = tmp.path().join("sys");
    let comp = tmp.path().join("comp");
    for (dir, ns) in [(&sys, "SYS"), (&comp, "COMP")] {
        ReqEngine::init(dir, Some("x")).unwrap();
        let path = Config::config_path(dir);
        let mut config = Config::load(&path).unwrap();
        config.project_id = Some(ns.into());
        if ns == "COMP" {
            config.upstream = vec![UpstreamSpec {
                id: "SYS".into(),
                source: "../sys".into(),
            }];
        }
        config.save(&path).unwrap();
    }
    ReqEngine::open(&sys)
        .unwrap()
        .create_requirement(
            RequirementType::Hlr,
            "System",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    ReqEngine::open(&comp).unwrap().pull(None, false).unwrap();
    let result = import(
        &comp,
        vec![suggestion("llr", "Refines", None, Some("SYS:HLR-0001"))],
    );
    assert_eq!(result.imported.len(), 1, "{:?}", result.errors);
    assert!(
        result.imported[0]
            .parent_hashes
            .contains_key("SYS:HLR-0001")
    );

    // Kind rules of project-defined kinds.
    let (_k, kinds) = project();
    fs::write(
        kinds.join(".req/config.toml"),
        "[[kinds]]\nprefix = \"SYS\"\n\n[[kinds]]\nprefix = \"SUB\"\nparents = [\"SYS\"]\n\n[[kinds]]\nprefix = \"SW\"\nparents = [\"SUB\"]\n",
    )
    .unwrap();
    let result = import(
        &kinds,
        vec![
            suggestion("sys", "System", None, None),
            suggestion("sw", "Skips a level", None, Some("SYS-0001")),
        ],
    );
    assert_eq!(result.imported.len(), 1);
    assert!(
        result.errors[0].contains("has kind SYS, permitted: SUB"),
        "{:?}",
        result.errors
    );
}

/// TC-005: `--interactive` asks per suggestion; `y` imports, `n` skips and
/// `q` stops (the rest is not imported).
// VERIFIES: TST-0007 TC-005
#[test]
fn test_import_ai_interactive() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let exe = if cfg!(windows) { "req.exe" } else { "req" };
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/debug")
        .join(exe);
    let (_d, base) = project();
    let file = base.join("suggestions.json");
    let batch = suggestions(vec![
        suggestion("hlr", "Accepted", None, None),
        suggestion("hlr", "Skipped", None, None),
        suggestion("hlr", "Quit here", None, None),
        suggestion("hlr", "Never asked", None, None),
    ]);
    fs::write(&file, serde_json::to_string(&batch).unwrap()).unwrap();

    let mut child = Command::new(bin)
        .args(["import-ai", "--interactive"])
        .arg(&file)
        .arg("--base")
        .arg(&base)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"yes\nn\nq\ny\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        stdout.matches("Import? [y/n/q(uit)]").count(),
        3,
        "{stdout}"
    );

    let names: Vec<String> = titles(&base, "hlr").into_iter().map(|(_, t)| t).collect();
    assert_eq!(names, ["\"Accepted\""]);
}
