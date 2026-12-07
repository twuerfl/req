//! Integration tests for upstream baselines (LLR-0044).
// VERIFIES: TST-0047

use req_engine::config::{Config, UpstreamSpec};
use req_engine::upstream::{baseline_hash, file_hash, lock_path, read_lock};
use req_engine::{Error, ReqEngine, Requirement, RequirementStatus, RequirementType, Severity};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=req-test",
            "-c",
            "user.email=req-test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn edit_config(base: &Path, f: impl FnOnce(&mut Config)) {
    let path = Config::config_path(base);
    let mut config = Config::load(&path).unwrap();
    f(&mut config);
    config.save(&path).unwrap();
}

fn create(
    engine: &ReqEngine,
    t: RequirementType,
    title: &str,
    parent: Option<&str>,
    status: RequirementStatus,
) -> Requirement {
    engine.create_requirement(t, title, parent, status).unwrap()
}

struct Fixture {
    _tmp: TempDir,
    up: PathBuf,
    local: PathBuf,
}

impl Fixture {
    fn engine(&self) -> ReqEngine {
        ReqEngine::open(&self.local).unwrap()
    }

    fn upstream_file(&self, rel: &str) -> PathBuf {
        self.up.join("requirements").join(rel)
    }

    fn external_file(&self, rel: &str) -> PathBuf {
        self.local.join("requirements/external/SYS").join(rel)
    }

    fn commit_upstream(&self) {
        git(&self.up, &["add", "-A"]);
        git(&self.up, &["commit", "-q", "-m", "upstream"]);
    }
}

/// Upstream `SYS` (Git): HLR-0001 approved, HLR-0002 draft, HLR-0003
/// deprecated. Local project `COMP` with `[[upstream]] SYS = "../sys"`.
fn fixture(git_upstream: bool) -> Fixture {
    let tmp = TempDir::new().unwrap();
    let up = tmp.path().join("sys");
    let local = tmp.path().join("comp");
    fs::create_dir_all(&up).unwrap();
    fs::create_dir_all(&local).unwrap();

    if git_upstream {
        git(&up, &["init", "-q"]);
        fs::write(up.join(".gitignore"), ".req/cache.db*\n").unwrap();
    }
    ReqEngine::init(&up, Some("sys")).unwrap();
    edit_config(&up, |c| c.project_id = Some("SYS".into()));
    {
        let engine = ReqEngine::open(&up).unwrap();
        use RequirementStatus::*;
        create(&engine, RequirementType::Hlr, "Braking", None, Approved);
        create(&engine, RequirementType::Hlr, "Draft", None, Draft);
        create(&engine, RequirementType::Hlr, "Old", None, Deprecated);
    }

    ReqEngine::init(&local, Some("comp")).unwrap();
    edit_config(&local, |c| {
        c.project_id = Some("COMP".into());
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }];
    });
    let f = Fixture {
        _tmp: tmp,
        up,
        local,
    };
    if git_upstream {
        f.commit_upstream();
    }
    f
}

fn messages(engine: &ReqEngine) -> Vec<(Severity, String)> {
    engine
        .validate()
        .unwrap()
        .into_iter()
        .map(|i| (i.severity, i.message))
        .collect()
}

/// TC-0047-01 — invalid upstream configuration is rejected.
// VERIFIES: LLR-0044
#[test]
fn upstream_configuration_is_validated() {
    let f = fixture(true);
    for (id, extra) in [("sys", false), ("COMP", false), ("SYS", true)] {
        edit_config(&f.local, |c| {
            c.upstream = vec![UpstreamSpec {
                id: id.into(),
                source: "../sys".into(),
            }];
            if extra {
                c.upstream.push(c.upstream[0].clone());
            }
        });
        let err = ReqEngine::open(&f.local).err().expect(id);
        assert!(matches!(err, Error::Config(_)), "{id}: {err:?}");
        assert!(err.to_string().contains("[[upstream]]"), "{err}");
    }

    edit_config(&f.local, |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }];
    });
    edit_config(&f.up, |c| c.project_id = Some("OTHER".into()));
    let err = f.engine().pull(None, true).unwrap_err().to_string();
    assert!(err.contains("project_id is \"OTHER\""), "{err}");
    assert!(f.engine().pull(Some("NOPE"), false).is_err());
}

/// TC-0047-02 — pull copies approved/deprecated files byte for byte and
/// writes a deterministic lock.
// VERIFIES: LLR-0044
#[test]
fn pull_writes_baseline_and_lock() {
    let f = fixture(true);
    let results = f.engine().pull(None, false).unwrap();
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(r.id, "SYS");
    assert_eq!(r.files, 2);
    assert_eq!(r.added, vec!["hlr/HLR-0001.md", "hlr/HLR-0003.md"]);

    for rel in ["hlr/HLR-0001.md", "hlr/HLR-0003.md"] {
        assert_eq!(
            fs::read(f.external_file(rel)).unwrap(),
            fs::read(f.upstream_file(rel)).unwrap(),
            "{rel} must be byte-identical"
        );
    }
    assert!(!f.external_file("hlr/HLR-0002.md").exists(), "draft pulled");
    assert!(
        !f.external_file("external").exists(),
        "upstream's external pulled"
    );
    let attrs = fs::read_to_string(f.local.join("requirements/external/.gitattributes")).unwrap();
    assert!(attrs.contains("* -text"), "{attrs}");

    let lock = read_lock(&f.local).unwrap();
    let up = &lock.upstream[0];
    assert_eq!(
        up.commit.as_deref(),
        Some(git(&f.up, &["rev-parse", "HEAD"]).as_str())
    );
    assert!(!up.dirty);
    assert_eq!(
        up.files["hlr/HLR-0001.md"],
        file_hash(&fs::read(f.upstream_file("hlr/HLR-0001.md")).unwrap())
    );
    assert_eq!(up.files["hlr/HLR-0001.md"].len(), 64, "256-bit hash");
    assert_eq!(up.baseline, baseline_hash(&up.files));

    let lock_text = fs::read_to_string(lock_path(&f.local)).unwrap();
    assert!(
        lock_text.starts_with("# Generated by `req pull`"),
        "{lock_text}"
    );
    let again = f.engine().pull(Some("SYS"), false).unwrap();
    assert!(again[0].added.is_empty() && again[0].changed.is_empty());
    assert_eq!(fs::read_to_string(lock_path(&f.local)).unwrap(), lock_text);
}

/// TC-0047-03 — dirty upstreams need --allow-dirty; non-Git upstreams work.
// VERIFIES: LLR-0044
#[test]
fn dirty_and_non_git_upstreams() {
    let f = fixture(true);
    let path = f.upstream_file("hlr/HLR-0001.md");
    let content = fs::read_to_string(&path).unwrap();
    fs::write(&path, content.replace("Braking", "Braking v2")).unwrap();

    let err = f.engine().pull(None, false).unwrap_err();
    assert!(matches!(err, Error::Git(_)), "{err:?}");
    assert!(err.to_string().contains("--allow-dirty"), "{err}");
    let r = f.engine().pull(None, true).unwrap();
    assert!(r[0].dirty);
    assert!(read_lock(&f.local).unwrap().upstream[0].dirty);
    let lock_text = fs::read_to_string(lock_path(&f.local)).unwrap();
    assert!(lock_text.contains("dirty = true"), "{lock_text}");

    let plain = fixture(false);
    let r = plain.engine().pull(None, false).unwrap();
    assert_eq!(r[0].commit, None);
    assert_eq!(r[0].files, 2);
    let lock_text = fs::read_to_string(lock_path(&plain.local)).unwrap();
    assert!(!lock_text.contains("commit"), "{lock_text}");
}

/// TC-0047-04 — external requirements serve as parents, are context only,
/// and deprecated ones warn.
// VERIFIES: LLR-0044
#[test]
fn external_requirements_as_parents() {
    let f = fixture(true);
    f.engine().pull(None, false).unwrap();
    let engine = f.engine();

    let llr = create(
        &engine,
        RequirementType::Llr,
        "Brake driver",
        Some("SYS:HLR-0001"),
        RequirementStatus::Approved,
    );
    assert_eq!(llr.parent.as_deref(), Some("SYS:HLR-0001"));
    assert!(llr.parent_hashes.contains_key("SYS:HLR-0001"), "{llr:?}");
    let old = create(
        &engine,
        RequirementType::Llr,
        "Legacy",
        Some("SYS:HLR-0003"),
        RequirementStatus::Approved,
    );
    assert!(
        engine
            .create_requirement(
                RequirementType::Llr,
                "x",
                Some("SYS:HLR-0099"),
                RequirementStatus::Draft
            )
            .is_err()
    );
    engine.scan(None, true).unwrap();

    let gaps = engine.gaps().unwrap();
    assert!(gaps.unknown_namespace.is_empty(), "{gaps:?}");
    assert!(gaps.llr_missing_parent.is_empty(), "{gaps:?}");
    assert!(
        gaps.hlr_without_llr.is_empty(),
        "external HLRs have no expectations"
    );
    assert!(
        gaps.unconfirmed.is_empty() && gaps.suspect.is_empty(),
        "{gaps:?}"
    );
    assert_eq!(gaps.deprecated_parent, vec![old.id.clone()]);
    let cov = engine.coverage().unwrap();
    assert_eq!((cov.hlr_total, cov.llr_total), (0, 2));

    let msgs = messages(&engine);
    assert!(
        msgs.iter().any(|(s, m)| *s == Severity::Warning
            && m == &format!(
                "LLR '{}' traces to deprecated upstream requirement SYS:HLR-0003",
                old.id
            )),
        "{msgs:?}"
    );
    assert!(!msgs.iter().any(|(s, _)| *s == Severity::Error), "{msgs:?}");

    let json = engine.export("json", None).unwrap();
    assert!(!json.contains("\"id\": \"SYS:"), "{json}");
    assert!(json.contains("\"parent\": \"SYS:HLR-0001\""), "{json}");
    assert!(engine.trace_tree(&llr.id).unwrap().contains("SYS:HLR-0001"));
    assert!(
        engine
            .impact("SYS:HLR-0001")
            .unwrap()
            .affected_requirements
            .contains(&llr.id)
    );

    // A missing ID in a known namespace is a missing parent.
    let path = engine.requirement_path(&llr);
    let content = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        content.replacen("parent: SYS:HLR-0001", "parent: SYS:HLR-0099", 1),
    )
    .unwrap();
    engine.scan(None, true).unwrap();
    let gaps = engine.gaps().unwrap();
    assert_eq!(gaps.llr_missing_parent, vec![llr.id.clone()]);
    assert!(gaps.unknown_namespace.is_empty());
}

/// TC-0047-05 — `req check` compares external/ with the lock.
// VERIFIES: LLR-0044
#[test]
fn check_verifies_external_against_lock() {
    let f = fixture(true);
    f.engine().pull(None, false).unwrap();
    let engine = f.engine();
    assert!(messages(&engine).is_empty(), "{:?}", messages(&engine));

    // The content hash in the lock is checked against the pulled files.
    let lock_file = lock_path(&f.local);
    let original = fs::read_to_string(&lock_file).unwrap();
    let lock = read_lock(&f.local).unwrap();
    assert_eq!(lock.upstream[0].content.len(), 64);
    fs::write(
        &lock_file,
        original.replace(&lock.upstream[0].content, &"0".repeat(64)),
    )
    .unwrap();
    assert!(messages(&engine).iter().any(|(s, m)| *s == Severity::Error
        && m == "upstream.lock: content hash of 'SYS' does not match its files"));
    fs::write(&lock_file, original).unwrap();

    let one = f.external_file("hlr/HLR-0001.md");
    fs::write(&one, fs::read_to_string(&one).unwrap() + "\nedited\n").unwrap();
    fs::remove_file(f.external_file("hlr/HLR-0003.md")).unwrap();
    fs::write(f.external_file("hlr/extra.md"), "x").unwrap();
    fs::create_dir_all(f.local.join("requirements/external/FOO")).unwrap();

    let errors: Vec<String> = messages(&engine)
        .into_iter()
        .filter(|(s, _)| *s == Severity::Error)
        .map(|(_, m)| m)
        .collect();
    for expected in [
        "external/SYS/hlr/HLR-0001.md was modified (does not match upstream.lock)",
        "external/SYS/hlr/HLR-0003.md is missing (locked in upstream.lock)",
        "external/SYS/hlr/extra.md is not in upstream.lock",
        "external/FOO has no entry in upstream.lock",
    ] {
        assert!(
            errors.iter().any(|e| e == expected),
            "{expected}: {errors:?}"
        );
    }

    edit_config(&f.local, |c| c.upstream.clear());
    let msgs = messages(&f.engine());
    assert!(
        msgs.iter()
            .any(|(_, m)| m == "upstream 'SYS' is in upstream.lock but not configured"),
        "{msgs:?}"
    );
}

/// TC-0047-06 — an upstream change makes confirmed children suspect.
// VERIFIES: LLR-0044
#[test]
fn upstream_update_marks_children_suspect() {
    let f = fixture(true);
    f.engine().pull(None, false).unwrap();
    let engine = f.engine();
    let llr = create(
        &engine,
        RequirementType::Llr,
        "Brake driver",
        Some("SYS:HLR-0001"),
        RequirementStatus::Approved,
    );
    assert!(engine.gaps().unwrap().suspect.is_empty());

    let path = f.upstream_file("hlr/HLR-0001.md");
    let content = fs::read_to_string(&path).unwrap();
    fs::write(&path, content.replace("Braking", "Braking within 2 s")).unwrap();
    f.commit_upstream();
    let r = engine.pull(None, false).unwrap();
    assert_eq!(r[0].changed, vec!["hlr/HLR-0001.md"]);

    engine.scan(None, false).unwrap();
    assert_eq!(engine.gaps().unwrap().suspect, vec![llr.id.clone()]);
    assert!(engine.confirm(&llr.id).unwrap());
    assert!(engine.gaps().unwrap().suspect.is_empty());
}

/// TC-0047-07 — external requirements are read-only.
// VERIFIES: LLR-0044
#[test]
fn external_requirements_are_read_only() {
    let f = fixture(true);
    f.engine().pull(None, false).unwrap();
    let engine = f.engine();

    for err in [
        engine.confirm("SYS:HLR-0001").unwrap_err(),
        engine
            .remove_requirement("SYS:HLR-0001", false, true)
            .unwrap_err(),
    ] {
        assert!(matches!(err, Error::ReadOnly(_)), "{err:?}");
    }
    let mut foreign = Requirement::new("SYS:HLR-0005".into(), RequirementType::Hlr, "x".into());
    foreign.status = RequirementStatus::Approved;
    let file = f.local.join("import.json");
    fs::write(
        &file,
        serde_json::to_string(&vec![foreign.clone()]).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        engine.import(&file, "json", None).unwrap_err(),
        Error::ReadOnly(_)
    ));
    assert!(matches!(
        engine.write_requirement_files(&[foreign]).unwrap_err(),
        Error::ReadOnly(_)
    ));

    let before = fs::read(f.external_file("hlr/HLR-0001.md")).unwrap();
    engine.migrate(false).unwrap();
    assert_eq!(
        fs::read(f.external_file("hlr/HLR-0001.md")).unwrap(),
        before
    );
    assert!(messages(&engine).is_empty(), "{:?}", messages(&engine));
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

/// TC-0047-08 — `req pull` on the CLI and `req_pull` via MCP.
// VERIFIES: LLR-0044
#[test]
fn cli_and_mcp_pull() {
    use req_mcp::server::{PullInput, ReqServer};
    use rmcp::handler::server::wrapper::Parameters;

    let f = fixture(true);
    let (ok, out) = run(&f.local, &["pull"]);
    assert!(ok, "{out}");
    assert!(out.contains("SYS: 2 files"), "{out}");
    let (ok, out) = run(&f.local, &["pull", "NOPE"]);
    assert!(!ok, "{out}");
    let (ok, out) = run(&f.local, &["check"]);
    assert!(ok, "{out}");

    let server = ReqServer::new(ReqEngine::open(&f.local).unwrap());
    let result = server
        .req_pull(Parameters(PullInput {
            id: Some("SYS".into()),
            allow_dirty: false,
        }))
        .unwrap();
    let text = format!("{:?}", result.content);
    assert!(text.contains("SYS"), "{text}");
}

/// A Git project `ns` in `<tmp>/<dir>` pulling `up` (if any) from `../<up dir>`.
fn level(tmp: &TempDir, dir: &str, ns: &str, up: Option<(&str, &str)>) -> PathBuf {
    let path = tmp.path().join(dir);
    fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "-q"]);
    fs::write(path.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&path, Some(dir)).unwrap();
    edit_config(&path, |c| {
        c.project_id = Some(ns.into());
        if let Some((id, source)) = up {
            c.upstream = vec![UpstreamSpec {
                id: id.into(),
                source: format!("../{source}"),
            }];
        }
    });
    if up.is_some() {
        ReqEngine::open(&path).unwrap().pull(None, false).unwrap();
    }
    path
}

fn commit_all(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "step"]);
}

/// TC-0047-09 — ancestors: a pull brings the upstream's own baselines along,
/// so a requirement can be traced up to its root across repositories.
// VERIFIES: LLR-0044
#[test]
fn ancestors_are_pulled_and_traceable_to_the_root() {
    use RequirementStatus::Approved;
    let tmp = TempDir::new().unwrap();
    let top = level(&tmp, "top", "TOP", None);
    create(
        &ReqEngine::open(&top).unwrap(),
        RequirementType::Hlr,
        "Vehicle",
        None,
        Approved,
    );
    commit_all(&top);
    let sys = level(&tmp, "sys", "SYS", Some(("TOP", "top")));
    create(
        &ReqEngine::open(&sys).unwrap(),
        RequirementType::Llr,
        "System",
        Some("TOP:HLR-0001"),
        Approved,
    );
    commit_all(&sys);
    let comp = level(&tmp, "comp", "COMP", Some(("SYS", "sys")));
    let engine = ReqEngine::open(&comp).unwrap();
    create(
        &engine,
        RequirementType::Llr,
        "Component",
        Some("SYS:LLR-0001"),
        Approved,
    );

    // The lock records TOP as an ancestor pulled through SYS.
    let lock = read_lock(&comp).unwrap();
    let ids: Vec<(&str, Option<&str>)> = lock
        .upstream
        .iter()
        .map(|u| (u.id.as_str(), u.via.as_deref()))
        .collect();
    assert_eq!(ids, [("SYS", None), ("TOP", Some("SYS"))]);
    let sys_lock = read_lock(&sys).unwrap();
    assert_eq!(lock.upstream[1].content, sys_lock.upstream[0].content);
    assert!(
        comp.join("requirements/external/TOP/hlr/HLR-0001.md")
            .is_file()
    );

    // The trace reaches the root; the check is clean.
    let tree = engine.trace_tree("LLR-0001").unwrap();
    assert!(
        tree.contains("root path: TOP:HLR-0001 → SYS:LLR-0001 → LLR-0001"),
        "{tree}"
    );
    let errors: Vec<_> = messages(&engine)
        .into_iter()
        .filter(|(s, _)| *s == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    // Bundles list direct upstreams only.
    commit_all(&comp);
    let r = engine
        .publish(&req_engine::bundle::PublishOptions::default())
        .unwrap();
    assert_eq!(r.upstream, ["SYS"]);

    // An ancestor file is protected by the lock like a direct one.
    let ancestor = comp.join("requirements/external/TOP/hlr/HLR-0001.md");
    let original = fs::read(&ancestor).unwrap();
    fs::write(&ancestor, b"tampered").unwrap();
    assert!(
        messages(&engine).iter().any(|(s, m)| *s == Severity::Error
            && m.contains("external/TOP/hlr/HLR-0001.md was modified"))
    );
    fs::write(&ancestor, original).unwrap();

    // A directly configured upstream takes precedence over the ancestor.
    edit_config(&comp, |c| {
        c.upstream.push(UpstreamSpec {
            id: "TOP".into(),
            source: "../top".into(),
        })
    });
    ReqEngine::open(&comp).unwrap().pull(None, false).unwrap();
    let lock = read_lock(&comp).unwrap();
    assert!(lock.upstream.iter().all(|u| u.via.is_none()), "{lock:?}");
    assert_eq!(lock.upstream.len(), 2);

    // An upstream whose own baseline is inconsistent is refused.
    fs::write(sys.join("requirements/external/TOP/hlr/HLR-0001.md"), b"x").unwrap();
    commit_all(&sys);
    match ReqEngine::open(&comp).unwrap().pull(Some("SYS"), false) {
        Err(Error::Config(msg)) => assert!(msg.contains("inconsistent baseline"), "{msg}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
}
