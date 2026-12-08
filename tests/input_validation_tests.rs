//! Integration tests for untrusted input validation (LLR-0049): the attacks
//! of the code review of 2026-12-07 replayed against the hardened tool.
// VERIFIES: TST-0053

use req_engine::bundle::PublishOptions;
use req_engine::config::{Config, DownstreamSpec, UpstreamSpec};
use req_engine::trace::TraceGraph;
use req_engine::{Error, ReqEngine, Requirement, RequirementStatus, RequirementType, Severity};
use req_mcp::server::{AuditCoverageInput, ImportInput, PublishInput, ReqServer};
use rmcp::handler::server::wrapper::Parameters;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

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

fn commit(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "step"]);
}

fn edit_config(base: &Path, f: impl FnOnce(&mut Config)) {
    let path = Config::config_path(base);
    let mut config = Config::load(&path).unwrap();
    f(&mut config);
    config.save(&path).unwrap();
}

/// A Git project `ns` at `<tmp>/<dir>` with an approved HLR-0001 and LLR-0001.
fn project(tmp: &TempDir, dir: &str, ns: &str) -> PathBuf {
    let path = tmp.path().join(dir);
    fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "-q"]);
    fs::write(path.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&path, Some(dir)).unwrap();
    edit_config(&path, |c| c.project_id = Some(ns.into()));
    let e = engine(&path);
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
    commit(&path);
    path
}

fn engine(dir: &Path) -> ReqEngine {
    ReqEngine::open(dir).unwrap()
}

fn import_json(dir: &Path, json: &str) -> req_engine::Result<Vec<Requirement>> {
    let file = dir.join("import.json");
    fs::write(&file, json).unwrap();
    engine(dir).import(&file, "json", None)
}

/// TC-0053-01 — import IDs and parents (findings 2, 3).
// VERIFIES: LLR-0049
#[test]
fn import_ids_and_parents_are_validated() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let llr = p.join("requirements/llr/LLR-0001.md");
    let before = fs::read(&llr).unwrap();

    for id in [
        "../../../out/PWNED",
        "../llr/LLR-0001",
        "..",
        "a/b",
        "HLR 1",
    ] {
        let json =
            format!(r#"[{{"id":"{id}","type":"hlr","title":"x","status":"draft","text":""}}]"#);
        match import_json(&p, &json) {
            Err(Error::InvalidIdFormat(_)) => {}
            other => panic!("{id}: expected a refusal, got {other:?}"),
        }
    }
    assert!(
        !tmp.path().join("out").exists(),
        "wrote outside the project"
    );
    assert_eq!(fs::read(&llr).unwrap(), before, "approved LLR overwritten");

    // The same through MCP.
    let server = ReqServer::new(engine(&p));
    fs::write(
        p.join("mcp.json"),
        r#"[{"id":"../llr/LLR-0001","type":"hlr","title":"x","status":"draft","text":""}]"#,
    )
    .unwrap();
    let err = server
        .req_import(Parameters(ImportInput {
            input: "mcp.json".into(),
            format: "json".into(),
            provenance: None,
        }))
        .unwrap_err();
    assert!(
        err.message.contains("Invalid requirement ID format"),
        "{}",
        err.message
    );
    assert_eq!(fs::read(&llr).unwrap(), before);
    drop(server);

    // A parent with a line break could add frontmatter keys: refused.
    let json = r#"[{"id":"HLR-0007","type":"hlr","title":"x","status":"draft","text":"","parent":"X\nstatus: approved"}]"#;
    assert!(matches!(
        import_json(&p, json),
        Err(Error::InvalidIdFormat(_))
    ));
    assert!(!p.join("requirements/hlr/HLR-0007.md").exists());

    // Attribute keys and aliases are written quoted: the status stays draft.
    let json = r#"[{"id":"HLR-0008","type":"hlr","title":"x","status":"draft","text":"",
        "aliases":["a\nstatus: approved"],"attributes":{"k\nstatus: approved":"v"}}]"#;
    import_json(&p, json).unwrap();
    let text = fs::read_to_string(p.join("requirements/hlr/HLR-0008.md")).unwrap();
    assert_eq!(text.matches("\nstatus: ").count(), 1, "{text}");
    engine(&p).scan(None, true).unwrap();
    let back = engine(&p)
        .cache()
        .get_requirement("HLR-0008")
        .unwrap()
        .unwrap();
    assert_eq!(back.status, RequirementStatus::Draft);
    assert_eq!(back.attributes["k\nstatus: approved"], "v");
}

/// TC-0053-02 — unsafe lock entries of an upstream are refused (finding 1).
// VERIFIES: LLR-0049
#[test]
fn unsafe_upstream_locks_are_refused() {
    let tmp = TempDir::new().unwrap();
    let sys = project(&tmp, "sys", "SYS");
    let comp = project(&tmp, "comp", "COMP");
    edit_config(&comp, |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }]
    });
    commit(&comp);
    let llr_dir = comp.join("requirements/llr");
    let before = fs::read(llr_dir.join("LLR-0001.md")).unwrap();

    let header = "# Generated by `req pull` — do not edit.\nversion = 1\n\n";
    for (entry, needle) in [
        (
            "[[upstream]]\nid = \"../llr\"\nsource = \"x\"\nvia = \"TOP\"\nbaseline = \"\"\n\n[upstream.files]\n",
            "invalid upstream id '../llr'",
        ),
        (
            "[[upstream]]\nid = \"TOP\"\nsource = \"x\"\nbaseline = \"\"\n\n[upstream.files]\n\"../../llr/LLR-0001.md\" = \"0\"\n",
            "unsafe file path",
        ),
    ] {
        fs::write(sys.join(".req/upstream.lock"), format!("{header}{entry}")).unwrap();
        commit(&sys);
        match engine(&comp).pull(None, false) {
            Err(Error::Config(msg)) => assert!(msg.contains(needle), "{msg}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(fs::read(llr_dir.join("LLR-0001.md")).unwrap(), before);
    }
}

/// TC-0053-03 — symbolic links in a baseline are reported and not read
/// (finding 11).
// VERIFIES: LLR-0049
#[cfg(unix)]
#[test]
fn symlinks_in_baselines_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let _sys = project(&tmp, "sys", "SYS");
    let comp = project(&tmp, "comp", "COMP");
    edit_config(&comp, |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }]
    });
    engine(&comp).pull(None, false).unwrap();
    let foreign = tmp.path().join("foreign.md");
    fs::write(
        &foreign,
        "---\nid: HLR-0099\ntype: hlr\ntitle: \"Injected\"\nstatus: approved\n---\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        &foreign,
        comp.join("requirements/external/SYS/hlr/HLR-0099.md"),
    )
    .unwrap();

    let e = engine(&comp);
    let issues = e.validate().unwrap();
    assert!(
        issues.iter().any(|i| i.severity == Severity::Error
            && i.message.contains("HLR-0099.md is a symbolic link")),
        "{issues:?}"
    );
    assert!(
        e.trace_tree("SYS:HLR-0099").is_err(),
        "symlink target was loaded"
    );
    assert!(e.trace_tree("SYS:HLR-0001").is_ok());
}

/// TC-0053-04 — bundle requirements stay in their namespace (finding 6).
// VERIFIES: LLR-0049
#[test]
fn bundle_namespaces_are_enforced() {
    let tmp = TempDir::new().unwrap();
    let sys = project(&tmp, "sys", "SYS");
    let comp = project(&tmp, "comp", "COMP");
    edit_config(&comp, |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }]
    });
    engine(&comp).pull(None, false).unwrap();
    commit(&comp);
    engine(&comp).publish(&PublishOptions::default()).unwrap();
    edit_config(&sys, |c| {
        c.downstream = vec![DownstreamSpec {
            id: "COMP".into(),
            bundle: "../comp/.req/bundle/COMP.json".into(),
        }]
    });
    let bundle = comp.join(".req/bundle/COMP.json");
    let original: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&bundle).unwrap()).unwrap();
    let write = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut v = original.clone();
        f(&mut v);
        fs::write(&bundle, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
    };

    write(&|v| v["requirements"][0]["id"] = "HLR-0001".into());
    match engine(&sys).collect(None) {
        Err(Error::Config(msg)) => assert!(msg.contains("not in the bundle's namespace"), "{msg}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    write(&|v| {
        let first = v["requirements"][0].clone();
        v["requirements"].as_array_mut().unwrap().push(first);
    });
    match engine(&sys).collect(None) {
        Err(Error::Config(msg)) => assert!(msg.contains("appears twice"), "{msg}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(!sys.join(".req/downstream.lock").exists());

    // The graph never lets an external requirement replace a local one.
    let local = Requirement::new("HLR-0001".into(), RequirementType::Hlr, "Local".into());
    let mut hijack = local.clone();
    hijack.title = "HIJACKED".into();
    let cache = engine(&sys);
    cache.scan(None, true).unwrap();
    let graph = TraceGraph::from_cache(cache.cache())
        .unwrap()
        .with_external(vec![hijack], Default::default());
    assert_eq!(graph.get_requirement("HLR-0001").unwrap().title, "Top");
}

/// TC-0053-05 — publish targets and MCP paths (findings 7, 22).
// VERIFIES: LLR-0049
#[test]
fn output_and_mcp_paths_are_restricted() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let hlr = p.join("requirements/hlr/HLR-0001.md");
    let before = fs::read(&hlr).unwrap();
    for target in [
        hlr.clone(),
        p.join(".req/config.toml"),
        p.join(".req/x/../cache.db"),
    ] {
        let r = engine(&p).publish(&PublishOptions {
            output: Some(target.clone()),
            allow_dirty: true,
            ..Default::default()
        });
        match r {
            Err(Error::Config(msg)) => assert!(msg.contains("refused"), "{msg}"),
            other => panic!("{}: expected a refusal, got {other:?}", target.display()),
        }
    }
    assert_eq!(fs::read(&hlr).unwrap(), before);
    engine(&p)
        .publish(&PublishOptions {
            output: Some(p.join(".req/bundle/custom.json")),
            allow_dirty: true,
            ..Default::default()
        })
        .unwrap();

    let server = ReqServer::new(engine(&p));
    // Via MCP only a bundle file name in .req/bundle/ is accepted (follow-up
    // review: `.git/config` was writable).
    let git_config = p.join(".git/config");
    let before_git = fs::read(&git_config).unwrap();
    for output in [
        "../outside.json",
        ".git/config",
        "requirements/hlr/HLR-0001.md",
        "a/b",
    ] {
        let err = server
            .req_publish(Parameters(PublishInput {
                output: Some(output.into()),
                evidence: Vec::new(),
                allow_dirty: true,
            }))
            .unwrap_err();
        assert!(
            err.message.contains("not a bundle file name"),
            "{output}: {}",
            err.message
        );
    }
    assert!(!tmp.path().join("outside.json").exists());
    assert_eq!(fs::read(&git_config).unwrap(), before_git);
    let outside = tmp.path().join("report.json");
    fs::write(&outside, "{}").unwrap();
    let err = server
        .req_audit_coverage(Parameters(AuditCoverageInput {
            report: outside.to_string_lossy().into_owned(),
        }))
        .unwrap_err();
    assert!(
        err.message.contains("outside the project"),
        "{}",
        err.message
    );
}

/// TC-0053-06 — shortening multi-byte commit strings does not panic
/// (finding 10).
// VERIFIES: LLR-0049
#[test]
fn non_ascii_commit_strings_do_not_panic() {
    use req_engine::approvals::short;
    assert_eq!(short("aaaaaaaaaaaébbbb"), "aaaaaaaaaaaé");
    assert_eq!(short("äöü"), "äöü");
    assert_eq!(short("0123456789abcdef"), "0123456789ab");
}

/// TC-0053-07 — IDs differing only in letter case and Windows device names.
// VERIFIES: LLR-0049
#[test]
fn letter_case_and_device_names_are_refused() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let before = fs::read(p.join("requirements/llr/LLR-0001.md")).unwrap();
    let json = r#"[{"id":"llr-0001","type":"llr","title":"x","status":"draft","text":"","parent":"HLR-0001"}]"#;
    match import_json(&p, json) {
        Err(Error::DuplicateId(msg)) => assert!(msg.contains("letter case"), "{msg}"),
        other => panic!("expected a case collision, got {other:?}"),
    }
    fs::write(p.join("mcp.json"), json).unwrap();
    let server = ReqServer::new(engine(&p));
    let err = server
        .req_import(Parameters(ImportInput {
            input: "mcp.json".into(),
            format: "json".into(),
            provenance: None,
        }))
        .unwrap_err();
    assert!(err.message.contains("letter case"), "{}", err.message);
    drop(server);
    // Compare the names on disk: on Windows/macOS `exists()` would find
    // LLR-0001.md under the other spelling.
    let names: Vec<String> = fs::read_dir(p.join("requirements/llr"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n == "llr-0001.md"), "{names:?}");
    assert_eq!(
        fs::read(p.join("requirements/llr/LLR-0001.md")).unwrap(),
        before
    );

    // Two files whose IDs differ only in case are a duplicate for check.
    if !p.join("requirements/llr/lLR-0001.md").exists() {
        // case-sensitive file system: both files can coexist
        let text = String::from_utf8(before.clone())
            .unwrap()
            .replace("id: LLR-0001", "id: llr-0001");
        fs::write(p.join("requirements/llr/llr-0001.md"), text).unwrap();
        let issues = engine(&p).validate().unwrap();
        assert!(
            issues.iter().any(|i| i
                .message
                .contains("'LLR-0001' / 'llr-0001' is defined in more than one file")),
            "{issues:?}"
        );
        fs::remove_file(p.join("requirements/llr/llr-0001.md")).unwrap();
    }

    use req_engine::namespace::{is_safe_id, is_windows_device_name};
    for name in ["CON", "nul", "Com1", "LPT9", "aux.md", "PRN.txt"] {
        assert!(is_windows_device_name(name), "{name}");
        assert!(!is_safe_id(name), "{name}");
    }
    for name in ["COM0", "COM10", "CONSOLE", "HLR-0001", "NULL-1"] {
        assert!(!is_windows_device_name(name), "{name}");
    }
    assert!(!req_engine::upstream::is_safe_relative_path("hlr/NUL.md"));
    assert!(req_engine::upstream::is_safe_relative_path(
        "hlr/HLR-0001.md"
    ));
}

/// TC-0053-08 — paths through symbolic links and `.git` (Unix).
// VERIFIES: LLR-0049
#[cfg(unix)]
#[test]
fn symlinked_and_git_paths_are_refused() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let hlr = p.join("requirements/hlr/HLR-0001.md");
    let before = fs::read(&hlr).unwrap();
    let git_config = p.join(".git/config");
    let git_before = fs::read(&git_config).unwrap();

    symlink(p.join("requirements"), p.join("rq")).unwrap();
    for target in [p.join(".git/config"), p.join("rq/hlr/HLR-0001.md")] {
        let r = engine(&p).publish(&PublishOptions {
            output: Some(target.clone()),
            allow_dirty: true,
            ..Default::default()
        });
        assert!(
            matches!(r, Err(Error::Config(_))),
            "{}: {r:?}",
            target.display()
        );
    }
    assert_eq!(fs::read(&hlr).unwrap(), before);
    assert_eq!(fs::read(&git_config).unwrap(), git_before);

    // An MCP path through a link that leaves the project is refused.
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(
        outside.join("secret.md"),
        "---\nid: HLR-0099\ntype: hlr\ntitle: \"Secret\"\nstatus: draft\n---\n",
    )
    .unwrap();
    symlink(&outside, p.join("lnk")).unwrap();
    let server = ReqServer::new(engine(&p));
    let err = server
        .req_import(Parameters(ImportInput {
            input: "lnk/secret.md".into(),
            format: "markdown".into(),
            provenance: None,
        }))
        .unwrap_err();
    assert!(
        err.message.contains("outside the project"),
        "{}",
        err.message
    );
    assert!(!p.join("requirements/hlr/HLR-0099.md").exists());
}

/// TC-0053-09 — YAML special words and DEL survive a write: `null` stays a
/// parent, a title with DEL stays readable (follow-up review B10).
// VERIFIES: LLR-0049
#[test]
fn yaml_special_values_are_quoted() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let json = r#"[{"id":"LLR-0007","type":"llr","title":"a\u007fb\u0085c","status":"draft","text":"","parent":"null"},
                   {"id":"LLR-0008","type":"llr","title":"t","status":"draft","text":"","parent":"true"}]"#;
    import_json(&p, json).unwrap();
    // Read back from the files: a scan parses them again.
    let e = engine(&p);
    e.scan(None, false).unwrap();
    let get = |id: &str| {
        e.cache()
            .get_requirement(id)
            .unwrap()
            .unwrap_or_else(|| panic!("{id} unreadable"))
    };
    assert_eq!(get("LLR-0007").parents(), ["null"]);
    assert_eq!(get("LLR-0007").title, "a\u{7f}b\u{85}c");
    assert_eq!(get("LLR-0008").parents(), ["true"]);
}

/// TC-0053-10 — MCP `req_publish` refuses a `.req/bundle` that is a symbolic
/// link out of the project (follow-up review 2, R2; Unix).
// VERIFIES: LLR-0049
#[cfg(unix)]
#[test]
fn mcp_publish_refuses_a_linked_bundle_directory() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let _ = fs::remove_dir_all(p.join(".req/bundle"));
    std::os::unix::fs::symlink(&outside, p.join(".req/bundle")).unwrap();
    let server = ReqServer::new(engine(&p));
    for output in [Some("pwn".to_string()), None] {
        let err = server
            .req_publish(Parameters(PublishInput {
                output,
                evidence: Vec::new(),
                allow_dirty: true,
            }))
            .unwrap_err();
        assert!(
            err.message.contains("outside the project"),
            "{}",
            err.message
        );
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}
