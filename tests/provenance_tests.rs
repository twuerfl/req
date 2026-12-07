//! Integration tests for provenance (LLR-0013): `tool_version` on every
//! write and `req check-provenance`.
// VERIFIES: TST-0052

use req_engine::ai_import::{AiSuggestion, AiSuggestions, ImportOptions};
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_mcp::server::ReqServer;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const VERSION_LINE: &str = concat!("tool_version: ", env!("CARGO_PKG_VERSION"));

fn project() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path().to_path_buf();
    ReqEngine::init(&base, Some("p")).unwrap();
    (tmp, base)
}

fn engine(base: &Path) -> ReqEngine {
    ReqEngine::open(base).unwrap()
}

fn file(base: &Path, rel: &str) -> PathBuf {
    base.join("requirements").join(rel)
}

fn strip_tool_version(path: &Path) {
    let text = fs::read_to_string(path).unwrap();
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let kept: Vec<&str> = text
        .split(nl)
        .filter(|l| !l.starts_with("tool_version:"))
        .collect();
    fs::write(path, kept.join(nl)).unwrap();
}

/// TC-0052-01 — create, import, AI import, migrate and confirm write
/// `tool_version`; an unchanged file is left alone.
// VERIFIES: LLR-0013
#[test]
fn tool_version_on_every_write() {
    let (_t, base) = project();
    let e = engine(&base);
    e.create_requirement(
        RequirementType::Hlr,
        "Top",
        None,
        RequirementStatus::Approved,
    )
    .unwrap();
    e.create_requirement(
        RequirementType::Llr,
        "Low",
        Some("HLR-0001"),
        RequirementStatus::Approved,
    )
    .unwrap();
    let json = base.join("import.json");
    fs::write(
        &json,
        r#"[{"id":"HLR-0002","type":"hlr","title":"Imported","status":"draft","text":""}]"#,
    )
    .unwrap();
    e.import(&json, "json", None).unwrap();
    e.import_ai(
        AiSuggestions {
            source: None,
            generated_at: None,
            suggestions: vec![AiSuggestion {
                id: None,
                req_type: "hlr".into(),
                title: "Suggested".into(),
                text: String::new(),
                parent: None,
                rationale: None,
            }],
        },
        ImportOptions::default(),
    )
    .unwrap();
    for rel in [
        "hlr/HLR-0001.md",
        "llr/LLR-0001.md",
        "hlr/HLR-0002.md",
        "hlr/HLR-0003.md",
    ] {
        let text = fs::read_to_string(file(&base, rel)).unwrap();
        assert!(text.contains(VERSION_LINE), "{rel}: {text}");
    }
    assert!(e.check_provenance().unwrap().is_empty());

    // migrate rewrites a file without tool_version.
    strip_tool_version(&file(&base, "hlr/HLR-0002.md"));
    e.migrate(false).unwrap();
    assert!(
        fs::read_to_string(file(&base, "hlr/HLR-0002.md"))
            .unwrap()
            .contains(VERSION_LINE)
    );

    // confirm adds (or updates) tool_version when it changes the file, and
    // keeps CRLF line endings.
    let llr = file(&base, "llr/LLR-0001.md");
    strip_tool_version(&llr);
    let crlf = fs::read_to_string(&llr).unwrap().replace('\n', "\r\n");
    fs::write(&llr, crlf).unwrap();
    let hlr = file(&base, "hlr/HLR-0001.md");
    fs::write(
        &hlr,
        fs::read_to_string(&hlr)
            .unwrap()
            .replace("title: \"Top\"", "title: \"Top v2\""),
    )
    .unwrap();
    let e = engine(&base);
    e.scan(None, false).unwrap();
    assert!(e.confirm("LLR-0001").unwrap());
    let after = fs::read_to_string(&llr).unwrap();
    assert!(after.contains(&format!("{VERSION_LINE}\r\n")), "{after:?}");
    assert!(
        !after.replace("\r\n", "").contains('\n'),
        "line endings kept"
    );

    // An outdated version is replaced; a confirm without change touches nothing.
    fs::write(&llr, after.replace(VERSION_LINE, "tool_version: 0.0.1")).unwrap();
    fs::write(
        &hlr,
        fs::read_to_string(&hlr)
            .unwrap()
            .replace("Top v2", "Top v3"),
    )
    .unwrap();
    let e = engine(&base);
    e.scan(None, false).unwrap();
    assert!(e.confirm("LLR-0001").unwrap());
    let confirmed = fs::read(&llr).unwrap();
    assert!(String::from_utf8_lossy(&confirmed).contains(VERSION_LINE));
    assert!(!e.confirm("LLR-0001").unwrap());
    assert_eq!(fs::read(&llr).unwrap(), confirmed);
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

/// TC-0052-02 and TC-0052-03 — `req check-provenance` (text, JSON, strict)
/// and the MCP tool list exactly the files without `tool_version`.
// VERIFIES: LLR-0013
#[test]
fn check_provenance_cli_and_mcp() {
    let (_t, base) = project();
    let e = engine(&base);
    for title in ["One", "Two", "Three"] {
        e.create_requirement(RequirementType::Hlr, title, None, RequirementStatus::Draft)
            .unwrap();
    }
    let (ok, out) = run(&base, &["check-provenance", "--strict"]);
    assert!(ok, "{out}");

    // HLR-0002: tool_version only in the body does not count.
    let two = file(&base, "hlr/HLR-0002.md");
    strip_tool_version(&two);
    fs::write(
        &two,
        fs::read_to_string(&two).unwrap() + "\ntool_version: in the text\n",
    )
    .unwrap();
    let violations = e.check_provenance().unwrap();
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].req_id, "HLR-0002");
    assert_eq!(violations[0].file, "requirements/hlr/HLR-0002.md");
    assert_eq!(violations[0].reason, "missing tool_version");

    let (ok, out) = run(&base, &["check-provenance"]);
    assert!(ok, "without --strict: {out}");
    assert!(
        out.contains("HLR-0002: missing tool_version (requirements/hlr/HLR-0002.md)"),
        "{out}"
    );
    let (ok, out) = run(&base, &["check-provenance", "--strict"]);
    assert!(!ok, "{out}");
    let (_, out) = run(&base, &["--format", "json", "check-provenance"]);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json[0]["req_id"], "HLR-0002");
    assert_eq!(json[0]["file"], "requirements/hlr/HLR-0002.md");

    let server = ReqServer::new(engine(&base));
    let result = server.req_check_provenance().unwrap();
    let text = format!("{:?}", result.content);
    assert!(
        text.contains("HLR-0002") && !text.contains("HLR-0001"),
        "{text}"
    );
}
