//! Integration tests for trace bundles (LLR-0045).
// VERIFIES: TST-0048
//!
//! Source fixtures write tags as `REQ\u{3a}` so that scanning this repository
//! does not count them as real references.

use req_engine::bundle::{PublishOptions, PublishResult, read_bundle, render};
use req_engine::config::{Config, DownstreamSpec, UpstreamSpec};
use req_engine::suspect::content_hash;
use req_engine::upstream::{file_hash, read_lock};
use req_engine::{Error, ReqEngine, RequirementStatus, RequirementType};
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

fn commit_all(dir: &Path, msg: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
}

fn edit_config(base: &Path, f: impl FnOnce(&mut Config)) {
    let path = Config::config_path(base);
    let mut config = Config::load(&path).unwrap();
    f(&mut config);
    config.save(&path).unwrap();
}

/// A project `ns` at `dir` (Git if `use_git`) with HLR-0001 (approved),
/// LLR-0001 below it, implemented in `src/a.rs` and verified in `tests/t.rs`.
fn project(dir: &Path, ns: &str, use_git: bool) {
    fs::create_dir_all(dir).unwrap();
    if use_git {
        git(dir, &["init", "-q"]);
        fs::write(dir.join(".gitignore"), ".req/cache.db*\n").unwrap();
    }
    ReqEngine::init(dir, Some(&ns.to_lowercase())).unwrap();
    edit_config(dir, |c| c.project_id = Some(ns.into()));
    let engine = ReqEngine::open(dir).unwrap();
    use RequirementStatus::Approved;
    engine
        .create_requirement(RequirementType::Hlr, "Top", None, Approved)
        .unwrap();
    engine
        .create_requirement(RequirementType::Llr, "Low", Some("HLR-0001"), Approved)
        .unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("src/a.rs"),
        "// REQ\u{3a} LLR-0001\nfn alpha() {\n    let x = 1;\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/t.rs"),
        "// VERIFIES\u{3a} LLR-0001\n#[test]\nfn t() {}\n",
    )
    .unwrap();
    if use_git {
        commit_all(dir, "init");
    }
}

fn publish(dir: &Path, opts: PublishOptions) -> req_engine::Result<PublishResult> {
    ReqEngine::open(dir).unwrap().publish(&opts)
}

fn publish_ok(dir: &Path) -> PublishResult {
    publish(dir, PublishOptions::default()).unwrap()
}

fn bundle_of(r: &PublishResult) -> req_lib::TraceBundle {
    read_bundle(&r.path).unwrap().0
}

fn config_error(result: req_engine::Result<impl std::fmt::Debug>, needle: &str) {
    match result {
        Err(Error::Config(msg)) => assert!(msg.contains(needle), "{msg}"),
        other => panic!("expected Config error containing '{needle}', got {other:?}"),
    }
}

/// TC-0048-01 — preconditions and `[[downstream]]` validation.
// VERIFIES: LLR-0045
#[test]
fn preconditions_and_configuration() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    project(&dir, "BMS", false);

    edit_config(&dir, |c| c.project_id = None);
    config_error(publish(&dir, PublishOptions::default()), "project_id");
    edit_config(&dir, |c| c.project_id = Some("BMS".into()));

    let down = |id: &str, bundle: &str| DownstreamSpec {
        id: id.into(),
        bundle: bundle.into(),
    };
    let cases: Vec<(Vec<DownstreamSpec>, &str)> = vec![
        (vec![down("bad", "x.json")], "not a valid namespace"),
        (vec![down("BMS", "x.json")], "equals the local project_id"),
        (vec![down("SYS", "x.json")], "also declared as [[upstream]]"),
        (
            vec![down("CELL", "a.json"), down("CELL", "b.json")],
            "declared twice",
        ),
        (vec![down("CELL", " ")], "empty bundle path"),
    ];
    for (specs, needle) in cases {
        edit_config(&dir, |c| {
            c.upstream = vec![UpstreamSpec {
                id: "SYS".into(),
                source: "../sys".into(),
            }];
            c.downstream = specs;
        });
        match ReqEngine::open(&dir) {
            Err(Error::Config(msg)) => assert!(msg.contains(needle), "{msg}"),
            Err(e) => panic!("unexpected error {e}"),
            Ok(_) => panic!("expected '{needle}' to be rejected"),
        }
    }
}

/// TC-0048-02 — content of the bundle.
// VERIFIES: LLR-0045
#[test]
fn bundle_content() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    project(&dir, "BMS", true);
    let head = git(&dir, &["rev-parse", "HEAD"]);

    let r = publish_ok(&dir);
    assert_eq!(r.path, dir.join(".req/bundle/BMS.json"));
    assert_eq!(r.hash, file_hash(&fs::read(&r.path).unwrap()));
    assert_eq!(r.requirements, 2);
    let b = bundle_of(&r);
    assert_eq!(b.bundle_version, req_lib::BUNDLE_VERSION);
    assert_eq!(b.project_id, "BMS");
    assert_eq!(b.tool_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(b.commit.as_deref(), Some(head.as_str()));
    assert!(!b.dirty);
    let ids: Vec<&str> = b.requirements.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["BMS:HLR-0001", "BMS:LLR-0001"]);

    let engine = ReqEngine::open(&dir).unwrap();
    let hlr = engine.cache().get_requirement("HLR-0001").unwrap().unwrap();
    let llr = engine.cache().get_requirement("LLR-0001").unwrap().unwrap();
    let entry = &b.requirements[1];
    assert_eq!(entry.kind, "LLR");
    assert_eq!(entry.status, "approved");
    assert_eq!(entry.title, "Low");
    assert_eq!(entry.hash, content_hash(&llr));
    assert_eq!(
        entry.parents.get("BMS:HLR-0001"),
        Some(&Some(content_hash(&hlr)))
    );
    assert_eq!(entry.code_refs.len(), 1);
    assert_eq!(entry.code_refs[0].file, "src/a.rs");
    assert_eq!(entry.code_refs[0].symbol.as_deref(), Some("alpha"));
    assert_eq!(entry.verified_in, ["tests/t.rs"]);
    assert!(b.requirements[0].parents.is_empty());
    // Coverage across levels (LLR-0046): implemented and verified.
    assert!(
        entry
            .deep
            .as_ref()
            .is_some_and(|d| d.covered && d.missing.is_empty())
    );
    assert!(b.requirements[0].deep.as_ref().is_some_and(|d| d.covered));

    let coverage = engine.coverage().unwrap();
    assert_eq!(b.coverage, coverage);
    assert_eq!(b.coverage.llr_tested, 1);
}

/// TC-0048-03 — equal state gives equal bytes; committing the bundle keeps it
/// current; line endings do not matter.
// VERIFIES: LLR-0045
#[test]
fn bundle_is_deterministic() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    project(&dir, "BMS", true);
    let head = git(&dir, &["rev-parse", "HEAD"]);

    let first = publish_ok(&dir);
    let bytes = fs::read(&first.path).unwrap();
    assert!(!first.unchanged);
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
    assert_eq!(render(&bundle_of(&first)).unwrap(), text);

    let second = publish_ok(&dir);
    assert!(second.unchanged);
    assert_eq!(fs::read(&second.path).unwrap(), bytes);

    // Committing the bundle neither changes it nor makes the tree dirty.
    commit_all(&dir, "bundle");
    let third = publish_ok(&dir);
    assert!(third.unchanged, "{third:?}");
    assert_eq!(third.commit.as_deref(), Some(head.as_str()));

    // CRLF in a requirement file does not change the bundle (non-Git copy).
    let plain = tmp.path().join("plain");
    project(&plain, "BMS", false);
    let file = plain.join("requirements/llr/LLR-0001.md");
    let mut md = fs::read_to_string(&file).unwrap();
    md.push_str("\n## Description\n\nThe ADC shall sample.\nTwice.\n");
    fs::write(&file, md).unwrap();
    let lf = fs::read(publish_ok(&plain).path).unwrap();
    let crlf = fs::read_to_string(&file).unwrap().replace('\n', "\r\n");
    fs::write(&file, crlf).unwrap();
    let r = publish_ok(&plain);
    assert!(r.unchanged, "CRLF changed the bundle");
    assert_eq!(fs::read(&r.path).unwrap(), lf);
    assert_eq!(
        bundle_of(&r).requirements[1].text,
        "## Description\n\nThe ADC shall sample.\nTwice."
    );
}

/// TC-0048-04 — dirty and non-Git projects.
// VERIFIES: LLR-0045
#[test]
fn dirty_and_non_git_projects() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    project(&dir, "BMS", true);
    fs::write(dir.join("src/b.rs"), "fn beta() {}\n").unwrap();
    match publish(&dir, PublishOptions::default()) {
        Err(Error::Git(msg)) => assert!(msg.contains("uncommitted"), "{msg}"),
        other => panic!("expected a dirty refusal, got {other:?}"),
    }
    assert!(!dir.join(".req/bundle/BMS.json").exists());
    let r = publish(
        &dir,
        PublishOptions {
            allow_dirty: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(r.dirty && bundle_of(&r).dirty);

    let plain = tmp.path().join("plain");
    project(&plain, "BMS", false);
    let r = publish_ok(&plain);
    assert_eq!(r.commit, None);
    assert!(!r.dirty);
    assert!(
        fs::read_to_string(&r.path)
            .unwrap()
            .contains("\"commit\": null")
    );
}

/// Upstream `SYS` (Git) with an approved HLR-0001, pulled by `dir` (`COMP`),
/// whose LLR-0002 traces to `SYS:HLR-0001`.
fn with_upstream(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let sys = tmp.path().join("sys");
    project(&sys, "SYS", true);
    let comp = tmp.path().join("comp");
    project(&comp, "COMP", true);
    edit_config(&comp, |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }];
    });
    let engine = ReqEngine::open(&comp).unwrap();
    engine.pull(None, false).unwrap();
    engine
        .create_requirement(
            RequirementType::Llr,
            "Refined",
            Some("SYS:HLR-0001"),
            RequirementStatus::Approved,
        )
        .unwrap();
    commit_all(&comp, "pull");
    (sys, comp)
}

/// TC-0048-05 — the bundle carries the upstream hash chain.
// VERIFIES: LLR-0045
#[test]
fn upstream_hash_chain() {
    let tmp = TempDir::new().unwrap();
    let (sys, comp) = with_upstream(&tmp);

    let r = publish_ok(&comp);
    assert_eq!(r.upstream, ["SYS"]);
    let b = bundle_of(&r);
    let lock = read_lock(&comp).unwrap();
    assert_eq!(b.upstream.len(), 1);
    assert_eq!(b.upstream[0].id, "SYS");
    assert_eq!(b.upstream[0].baseline, lock.upstream[0].baseline);
    assert_eq!(b.upstream[0].content, lock.upstream[0].content);
    assert_eq!(
        b.upstream[0].content,
        req_engine::upstream::current_baseline(
            &sys,
            &Config::load(&Config::config_path(&sys)).unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        b.upstream[0].commit.as_deref(),
        Some(git(&sys, &["rev-parse", "HEAD"]).as_str())
    );
    assert!(b.requirements.iter().all(|r| r.id.starts_with("COMP:")));
    let refined = b
        .requirements
        .iter()
        .find(|r| r.id == "COMP:LLR-0002")
        .unwrap();
    let upstream_hlr = ReqEngine::open(&comp)
        .unwrap()
        .external_requirements()
        .unwrap()
        .into_iter()
        .find(|r| r.id == "SYS:HLR-0001")
        .unwrap();
    assert_eq!(
        refined.parents.get("SYS:HLR-0001"),
        Some(&Some(content_hash(&upstream_hlr)))
    );

    // A lock written before content hashes existed must be pulled again.
    let lock_file = comp.join(".req/upstream.lock");
    let current = fs::read_to_string(&lock_file).unwrap();
    let content_line = current
        .lines()
        .find(|l| l.starts_with("content = "))
        .unwrap()
        .to_string();
    fs::write(
        &lock_file,
        current.replace(&format!("{content_line}\n"), ""),
    )
    .unwrap();
    config_error(
        publish(
            &comp,
            PublishOptions {
                allow_dirty: true,
                ..Default::default()
            },
        ),
        "run `req pull` again",
    );
    fs::write(&lock_file, current).unwrap();

    // A modified external file breaks the chain.
    let ext = comp.join("requirements/external/SYS/hlr/HLR-0001.md");
    let original = fs::read(&ext).unwrap();
    fs::write(&ext, b"tampered").unwrap();
    let opts = PublishOptions {
        allow_dirty: true,
        ..Default::default()
    };
    config_error(publish(&comp, opts.clone()), "was modified");
    fs::write(&ext, original).unwrap();

    // A configured upstream that was never pulled breaks it too.
    edit_config(&comp, |c| {
        c.upstream.push(UpstreamSpec {
            id: "TOP".into(),
            source: "../top".into(),
        })
    });
    config_error(publish(&comp, opts), "not pulled");
}

/// TC-0048-06 — collected downstream bundles are referenced by hash, not
/// copied; an uncollected downstream refuses the publish.
// VERIFIES: LLR-0045
#[test]
fn downstream_references() {
    let tmp = TempDir::new().unwrap();
    let (sys, comp) = with_upstream(&tmp);
    let comp_bundle = publish_ok(&comp);
    let comp_bytes = fs::read(&comp_bundle.path).unwrap();

    edit_config(&sys, |c| {
        c.downstream = vec![DownstreamSpec {
            id: "COMP".into(),
            bundle: "../comp/.req/bundle/COMP.json".into(),
        }];
    });
    let opts = PublishOptions {
        allow_dirty: true,
        ..Default::default()
    };
    config_error(publish(&sys, opts), "not collected");

    ReqEngine::open(&sys).unwrap().collect(None).unwrap();
    commit_all(&sys, "collect");
    let r = publish_ok(&sys);
    assert_eq!(r.downstream, ["COMP"]);
    let b = bundle_of(&r);
    assert_eq!(b.downstream[0].bundle, file_hash(&comp_bytes));
    assert_eq!(b.downstream[0].commit, comp_bundle.commit);
    assert!(b.requirements.iter().all(|r| r.id.starts_with("SYS:")));
    // Not copied: COMP appears only in the coverage path, never as an entry.
    let text = fs::read_to_string(&r.path).unwrap();
    assert!(!text.contains("\"id\": \"COMP:"), "{text}");
    let hlr = &b.requirements[0];
    let deep = hlr.deep.as_ref().unwrap();
    assert!(!deep.covered);
    assert_eq!(deep.missing[0].path, ["SYS:HLR-0001", "COMP:LLR-0002"]);
}

/// TC-0048-07 — evidence files are referenced by path and hash.
// VERIFIES: LLR-0045
#[test]
fn evidence_files() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    project(&dir, "BMS", false);
    fs::create_dir_all(dir.join("reports")).unwrap();
    let inside = dir.join("reports/junit.xml");
    fs::write(&inside, "<testsuite/>").unwrap();
    let outside = tmp.path().join("cov.json");
    fs::write(&outside, "{}").unwrap();

    let r = publish(
        &dir,
        PublishOptions {
            evidence: vec![outside.clone(), inside.clone()],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(r.evidence, 2);
    let b = bundle_of(&r);
    let paths: Vec<&str> = b.evidence.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["cov.json", "reports/junit.xml"]);
    assert_eq!(b.evidence[1].hash, file_hash(b"<testsuite/>"));

    config_error(
        publish(
            &dir,
            PublishOptions {
                evidence: vec![dir.join("missing.xml")],
                ..Default::default()
            },
        ),
        "cannot read evidence",
    );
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

/// TC-0048-08 — `req publish` on the CLI and `req_publish` via MCP.
// VERIFIES: LLR-0045
#[test]
fn cli_and_mcp_publish() {
    use req_mcp::server::{PublishInput, ReqServer};
    use rmcp::handler::server::wrapper::Parameters;

    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("p");
    project(&dir, "BMS", false);

    let (ok, out) = run(&dir, &["publish"]);
    assert!(ok, "{out}");
    assert!(out.contains("BMS: 2 requirements"), "{out}");
    let (ok, out) = run(&dir, &["--format", "json", "publish"]);
    assert!(ok, "{out}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["unchanged"], true);
    assert_eq!(json["project_id"], "BMS");

    let server = ReqServer::new(ReqEngine::open(&dir).unwrap());
    let result = server
        .req_publish(Parameters(PublishInput {
            output: Some("b.json".into()),
            evidence: Vec::new(),
            allow_dirty: false,
        }))
        .unwrap();
    let text = format!("{:?}", result.content);
    assert!(text.contains("BMS"), "{text}");
    assert!(dir.join(".req/bundle/b.json").is_file());
}

/// TC-0048-02 — `docs/multi-repo.md` documents the bundle format of this version: the
/// version number and every field, including those of upstream entries and
/// requirements.
// VERIFIES: LLR-0045
#[test]
fn bundle_format_is_documented() {
    let tmp = TempDir::new().unwrap();
    let (_sys, comp) = with_upstream(&tmp);
    let r = publish_ok(&comp);
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&r.path).unwrap()).unwrap();
    let readme = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("multi-repo.md"),
    )
    .unwrap();
    assert!(
        readme.contains(&format!(
            "### Bundle format (`bundle_version` {})",
            req_lib::BUNDLE_VERSION
        )),
        "docs/multi-repo.md documents another bundle_version"
    );
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.extend(value["upstream"][0].as_object().unwrap().keys().cloned());
    for req in value["requirements"].as_array().unwrap() {
        keys.extend(req.as_object().unwrap().keys().cloned());
    }
    keys.push("approvals".into()); // optional, absent here
    for key in keys {
        let documented =
            readme.contains(&format!("`{key}`")) || readme.contains(&format!("`{key}[]`"));
        assert!(
            documented,
            "docs/multi-repo.md does not document bundle field `{key}`"
        );
    }
}
