//! Integration tests for faithful requirement data (LLR-0051).
// VERIFIES: TST-0055
//!
//! Source fixtures write tags as `REQ\u{3a}` so that scanning this repository
//! does not count them as real references.

use req_engine::config::{Config, UpstreamSpec};
use req_engine::{Error, ReqEngine, RequirementStatus, RequirementType};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn project() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path().join("p");
    fs::create_dir_all(&base).unwrap();
    ReqEngine::init(&base, Some("p")).unwrap();
    (tmp, base)
}

fn engine(base: &Path) -> ReqEngine {
    ReqEngine::open(base).unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=req-test",
            "-c",
            "user.email=req-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// TC-0055-01 — migrate keeps line endings and unknown fields, and never
/// rewrites an unparseable file.
// VERIFIES: LLR-0051
#[test]
fn migrate_keeps_data() {
    let (_t, base) = project();
    let legacy = base.join("requirements/llr/LLR-0001.md");
    fs::write(
        &legacy,
        "---\r\nid: LLR-0001\r\ntype: llr\r\ntitle: Legacy\r\nstatus: approved\r\nowner: alice\r\nsafety_level: ASIL-C\r\n---\r\n\r\nBody.\r\n",
    )
    .unwrap();
    let broken = base.join("requirements/llr/LLR-0002.md");
    let broken_text = "---\nid: LLR-0002\ntype: llr\ntitle: X\nstatus: aproved\n---\n";
    fs::write(&broken, broken_text).unwrap();

    let result = engine(&base).migrate(false).unwrap();
    assert!(
        result
            .errors
            .iter()
            .any(|e| e.contains("invalid status 'aproved'")),
        "{:?}",
        result.errors
    );
    let text = fs::read_to_string(&legacy).unwrap();
    assert!(
        !text.replace("\r\n", "").contains('\n'),
        "line endings changed"
    );
    assert!(
        text.contains("owner: \"alice\"") && text.contains("safety_level: \"ASIL-C\""),
        "{text}"
    );
    assert!(text.contains("status: approved"), "{text}");
    assert_eq!(
        fs::read_to_string(&broken).unwrap(),
        broken_text,
        "unparseable file rewritten"
    );

    let issues = engine(&base).validate().unwrap();
    assert!(
        issues
            .iter()
            .any(|i| i.message.contains("LLR-0002.md cannot be read")
                && i.message.contains("aproved")),
        "{issues:?}"
    );
}

/// TC-0055-02 — a missing status in a JSON import yields draft.
// VERIFIES: LLR-0051
#[test]
fn missing_status_is_draft() {
    let (_t, base) = project();
    let file = base.join("import.json");
    fs::write(
        &file,
        r#"[{"id":"HLR-0001","type":"hlr","title":"No status","text":""}]"#,
    )
    .unwrap();
    let imported = engine(&base).import(&file, "json", None).unwrap();
    assert_eq!(imported[0].status, RequirementStatus::Draft);
    assert!(
        fs::read_to_string(base.join("requirements/hlr/HLR-0001.md"))
            .unwrap()
            .contains("status: draft")
    );
}

/// TC-0055-03 — a non-UTF-8 source file is scanned.
// VERIFIES: LLR-0051
#[test]
fn non_utf8_sources_are_scanned() {
    let (_t, base) = project();
    let e = engine(&base);
    e.create_requirement(RequirementType::Hlr, "H", None, RequirementStatus::Approved)
        .unwrap();
    e.create_requirement(
        RequirementType::Llr,
        "L",
        Some("HLR-0001"),
        RequirementStatus::Approved,
    )
    .unwrap();
    fs::create_dir_all(base.join("src")).unwrap();
    let mut latin1 = b"/* Gr\xfc\xdfe */\n// REQ".to_vec();
    latin1.extend_from_slice(b"\x3a LLR-0001\nvoid f(void) {}\n");
    fs::write(base.join("src/latin.c"), latin1).unwrap();
    let result = e.scan(None, false).unwrap();
    assert_eq!(result.refs_found, 1);
    assert_eq!(e.coverage().unwrap().llr_implemented, 1);
}

/// TC-0055-04 — attributes are exported in key order.
// VERIFIES: LLR-0051
#[test]
fn attributes_are_exported_in_order() {
    let (_t, base) = project();
    let file = base.join("import.json");
    fs::write(
        &file,
        r#"[{"id":"HLR-0001","type":"hlr","title":"A","status":"draft","text":"",
            "attributes":{"zeta":"1","alpha":"2","mu":"3","beta":"4","omega":"5"}}]"#,
    )
    .unwrap();
    engine(&base).import(&file, "json", None).unwrap();
    let first = engine(&base).export("json", None).unwrap();
    for _ in 0..3 {
        assert_eq!(engine(&base).export("json", None).unwrap(), first);
    }
    let order: Vec<usize> = ["alpha", "beta", "mu", "omega", "zeta"]
        .iter()
        .map(|k| first.find(&format!("\"{k}\"")).unwrap())
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{first}");
    let md = fs::read_to_string(base.join("requirements/hlr/HLR-0001.md")).unwrap();
    assert!(md.find("alpha").unwrap() < md.find("zeta").unwrap(), "{md}");
}

/// TC-0055-05 — one schema version row however often the cache is opened.
// VERIFIES: LLR-0051
#[test]
fn schema_version_is_stored_once() {
    let (_t, base) = project();
    for _ in 0..4 {
        drop(engine(&base));
    }
    let conn = rusqlite::Connection::open(base.join(".req/cache.db")).unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

/// TC-0055-06 — an ignored upstream requirement file counts as uncommitted.
// VERIFIES: LLR-0051
#[test]
fn ignored_upstream_files_are_dirty() {
    let tmp = TempDir::new().unwrap();
    let sys = tmp.path().join("sys");
    fs::create_dir_all(&sys).unwrap();
    git(&sys, &["init", "-q"]);
    fs::write(sys.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&sys, Some("sys")).unwrap();
    let path = Config::config_path(&sys);
    let mut config = Config::load(&path).unwrap();
    config.project_id = Some("SYS".into());
    config.save(&path).unwrap();
    engine(&sys)
        .create_requirement(
            RequirementType::Hlr,
            "Tracked",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    git(&sys, &["add", "-A"]);
    git(&sys, &["commit", "-q", "-m", "init"]);
    // An approved requirement that Git ignores: not part of any commit.
    engine(&sys)
        .create_requirement(
            RequirementType::Hlr,
            "Ignored",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    fs::write(
        sys.join(".git/info/exclude"),
        "requirements/hlr/HLR-0002.md\n",
    )
    .unwrap();

    let (_t2, comp) = project();
    let comp_cfg = Config::config_path(&comp);
    let mut config = Config::load(&comp_cfg).unwrap();
    config.project_id = Some("COMP".into());
    config.upstream = vec![UpstreamSpec {
        id: "SYS".into(),
        source: sys.to_string_lossy().into_owned(),
    }];
    config.save(&comp_cfg).unwrap();
    match engine(&comp).pull(None, false) {
        Err(Error::Git(msg)) => assert!(msg.contains("uncommitted"), "{msg}"),
        other => panic!("expected a dirty refusal, got {other:?}"),
    }
    let r = engine(&comp).pull(None, true).unwrap();
    assert!(r[0].dirty);
}

fn req_bin() -> PathBuf {
    let exe = if cfg!(windows) { "req.exe" } else { "req" };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("debug")
        .join(exe)
}

/// An upstream project `SYS` with one tracked approved HLR, committed.
fn upstream(tmp: &TempDir) -> PathBuf {
    let sys = tmp.path().join("sys");
    fs::create_dir_all(&sys).unwrap();
    git(&sys, &["init", "-q"]);
    fs::write(sys.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&sys, Some("sys")).unwrap();
    let path = Config::config_path(&sys);
    let mut config = Config::load(&path).unwrap();
    config.project_id = Some("SYS".into());
    config.save(&path).unwrap();
    engine(&sys)
        .create_requirement(
            RequirementType::Hlr,
            "Tracked",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    git(&sys, &["add", "-A"]);
    git(&sys, &["commit", "-q", "-m", "init"]);
    sys
}

/// A project `COMP` with `sys` as its upstream.
fn downstream_of(sys: &Path) -> (TempDir, PathBuf) {
    let (t, comp) = project();
    let cfg = Config::config_path(&comp);
    let mut config = Config::load(&cfg).unwrap();
    config.project_id = Some("COMP".into());
    config.upstream = vec![UpstreamSpec {
        id: "SYS".into(),
        source: sys.to_string_lossy().into_owned(),
    }];
    config.save(&cfg).unwrap();
    (t, comp)
}

/// TC-0055-07 — a file in an ignored upstream directory counts as
/// uncommitted (follow-up review, finding 18).
// VERIFIES: LLR-0051
#[test]
fn ignored_upstream_directories_are_dirty() {
    let tmp = TempDir::new().unwrap();
    let sys = upstream(&tmp);
    let ign = sys.join("requirements/hlr/ign");
    fs::create_dir_all(&ign).unwrap();
    fs::copy(
        sys.join("requirements/hlr/HLR-0001.md"),
        ign.join("HLR-0009.md"),
    )
    .unwrap();
    let text = fs::read_to_string(ign.join("HLR-0009.md")).unwrap();
    fs::write(
        ign.join("HLR-0009.md"),
        text.replace("HLR-0001", "HLR-0009"),
    )
    .unwrap();
    fs::write(sys.join(".git/info/exclude"), "requirements/hlr/ign/\n").unwrap();
    let (_t, comp) = downstream_of(&sys);
    match engine(&comp).pull(None, false) {
        Err(Error::Git(msg)) => assert!(msg.contains("uncommitted"), "{msg}"),
        other => panic!("expected a dirty refusal, got {other:?}"),
    }
}

/// TC-0055-08 — hidden upstream directories are not pulled, so the pulled
/// project stays checkable (follow-up review B5); a REQ tag on a pulled ID
/// is not undefined (B4).
// VERIFIES: LLR-0051
// VERIFIES: LLR-0050
#[test]
fn pulled_upstreams_stay_checkable() {
    let tmp = TempDir::new().unwrap();
    let sys = upstream(&tmp);
    let archive = sys.join("requirements/.archive");
    fs::create_dir_all(&archive).unwrap();
    let text = fs::read_to_string(sys.join("requirements/hlr/HLR-0001.md")).unwrap();
    fs::write(
        archive.join("HLR-0002.md"),
        text.replace("HLR-0001", "HLR-0002"),
    )
    .unwrap();
    git(&sys, &["add", "-A"]);
    git(&sys, &["commit", "-q", "-m", "archive"]);

    let (_t, comp) = downstream_of(&sys);
    engine(&comp).pull(None, false).unwrap();
    let lock = fs::read_to_string(comp.join(".req/upstream.lock")).unwrap();
    assert!(!lock.contains(".archive"), "{lock}");

    fs::create_dir_all(comp.join("src")).unwrap();
    fs::write(
        comp.join("src/a.rs"),
        "// REQ\u{3a} SYS:HLR-0001\nfn a() {}\n",
    )
    .unwrap();
    let e = engine(&comp);
    e.scan(None, false).unwrap();
    assert!(e.gaps().unwrap().code_refs_undefined.is_empty());
    let issues = e.validate().unwrap();
    assert!(
        !issues.iter().any(|i| i.message.contains("undefined")),
        "{issues:?}"
    );
    engine(&comp).pull(None, false).unwrap();
}

/// TC-0055-09 — migrate does not rewrite a file whose unknown fields hold a
/// list or mapping, and fails when files were not migrated; check-provenance
/// lists unparseable files (follow-up review, finding 8).
// VERIFIES: LLR-0051
#[test]
fn migrate_reports_what_it_cannot_keep() {
    let (_t, base) = project();
    engine(&base)
        .create_requirement(
            RequirementType::Hlr,
            "Top",
            None,
            RequirementStatus::Approved,
        )
        .unwrap();
    let file = base.join("requirements/hlr/HLR-0001.md");
    let nested = fs::read_to_string(&file).unwrap().replacen(
        "---\n",
        "---\nowners:\n  - alice\n  - bob\n",
        1,
    );
    fs::write(&file, &nested).unwrap();
    fs::write(
        base.join("requirements/hlr/HLR-0002.md"),
        "no frontmatter\n",
    )
    .unwrap();

    let out = Command::new(req_bin())
        .args(["migrate", "--base"])
        .arg(&base)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("owners"), "{text}");
    assert_eq!(fs::read_to_string(&file).unwrap(), nested);

    let violations = engine(&base).check_provenance().unwrap();
    assert!(
        violations
            .iter()
            .any(|v| v.file.ends_with("HLR-0002.md") && v.reason.contains("cannot be parsed")),
        "{violations:?}"
    );
}
