//! Integration tests for human decisions (LLR-0048): the decision report of
//! `req check --diff` and the restrictions of the MCP interface.
// VERIFIES: TST-0051

use req_engine::config::{Config, DownstreamSpec, UpstreamSpec};
use req_engine::diff::{Decision, DecisionKind};
use req_engine::{ReqEngine, RequirementStatus, RequirementType};
use req_mcp::server::{CreateRequirementInput, ImportInput, RemoveInput, ReqServer};
use rmcp::handler::server::wrapper::Parameters;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

/// A Git project `ns` in `<tmp>/<name>`.
fn project(tmp: &TempDir, name: &str, ns: &str) -> PathBuf {
    let dir = tmp.path().join(name);
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    fs::write(dir.join(".gitignore"), ".req/cache.db*\n").unwrap();
    ReqEngine::init(&dir, Some(name)).unwrap();
    edit_config(&dir, |c| c.project_id = Some(ns.into()));
    dir
}

fn engine(dir: &Path) -> ReqEngine {
    ReqEngine::open(dir).unwrap()
}

fn add(dir: &Path, kind: RequirementType, title: &str, parent: Option<&str>, s: RequirementStatus) {
    engine(dir)
        .create_requirement(kind, title, parent, s)
        .unwrap();
}

fn decisions(dir: &Path) -> Vec<(DecisionKind, String)> {
    engine(dir)
        .diff_against("HEAD")
        .unwrap()
        .decisions
        .into_iter()
        .map(|Decision { kind, id, .. }| (kind, id))
        .collect()
}

fn set_text(dir: &Path, rel: &str, from: &str, to: &str) {
    let path = dir.join("requirements").join(rel);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{text}");
    fs::write(&path, text.replacen(from, to, 1)).unwrap();
}

/// TC-0051-01 — decisions among requirement changes.
// VERIFIES: LLR-0048
#[test]
fn requirement_decisions() {
    use DecisionKind::*;
    use RequirementStatus::*;
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    add(&p, RequirementType::Hlr, "Top", None, Approved); // HLR-0001
    add(&p, RequirementType::Hlr, "Other", None, Approved); // HLR-0002
    add(&p, RequirementType::Hlr, "Old draft", None, Draft); // HLR-0003
    add(&p, RequirementType::Hlr, "Retire", None, Approved); // HLR-0004
    add(
        &p,
        RequirementType::Llr,
        "Child",
        Some("HLR-0001"),
        Approved,
    ); // LLR-0001
    commit(&p);
    assert!(decisions(&p).is_empty());

    add(&p, RequirementType::Hlr, "New approved", None, Approved); // HLR-0005
    add(&p, RequirementType::Hlr, "New draft", None, Draft); // HLR-0006
    set_text(
        &p,
        "hlr/HLR-0002.md",
        "status: approved",
        "status: deprecated",
    );
    set_text(&p, "hlr/HLR-0001.md", "title: \"Top\"", "title: \"Top v2\"");
    fs::remove_file(p.join("requirements/hlr/HLR-0003.md")).unwrap();
    fs::remove_file(p.join("requirements/hlr/HLR-0004.md")).unwrap();
    // Re-confirming LLR-0001 after its parent changed.
    engine(&p).scan(None, false).unwrap();
    engine(&p).confirm("LLR-0001").unwrap();

    assert_eq!(
        decisions(&p),
        [
            (Added, "HLR-0005".to_string()),
            (Status, "HLR-0002".to_string()),
            (Changed, "HLR-0001".to_string()),
            (Confirmed, "LLR-0001".to_string()),
            (Removed, "HLR-0004".to_string()),
        ]
    );
    let all = engine(&p).diff_against("HEAD").unwrap().decisions;
    let detail = |id: &str| all.iter().find(|d| d.id == id).unwrap().detail.clone();
    assert_eq!(detail("HLR-0002"), "approved → deprecated");
    assert_eq!(detail("LLR-0001"), "link to HLR-0001 re-confirmed");
    assert_eq!(detail("HLR-0005"), "added as approved");
}

/// TC-0051-02 — pulled baselines, collected bundles and configuration.
// VERIFIES: LLR-0048
#[test]
fn baseline_and_configuration_decisions() {
    use DecisionKind::*;
    let tmp = TempDir::new().unwrap();
    let sys = project(&tmp, "sys", "SYS");
    add(
        &sys,
        RequirementType::Hlr,
        "System",
        None,
        RequirementStatus::Approved,
    );
    commit(&sys);
    let comp = project(&tmp, "comp", "COMP");
    commit(&comp);

    edit_config(&comp, |c| {
        c.upstream = vec![UpstreamSpec {
            id: "SYS".into(),
            source: "../sys".into(),
        }];
    });
    engine(&comp).pull(None, false).unwrap();
    assert_eq!(
        decisions(&comp),
        [
            (Upstream, "SYS".to_string()),
            (Config, ".req/config.toml".to_string())
        ]
    );
    engine(&comp)
        .create_requirement(
            RequirementType::Llr,
            "Refines",
            Some("SYS:HLR-0001"),
            RequirementStatus::Draft,
        )
        .unwrap();
    commit(&comp);
    assert!(decisions(&comp).is_empty());

    // An updated upstream baseline.
    set_text(
        &sys,
        "hlr/HLR-0001.md",
        "title: \"System\"",
        "title: \"System v2\"",
    );
    commit(&sys);
    engine(&comp).pull(None, false).unwrap();
    let d = engine(&comp).diff_against("HEAD").unwrap().decisions;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!((d[0].kind, d[0].id.as_str()), (Upstream, "SYS"));
    assert!(d[0].detail.starts_with("updated"), "{}", d[0].detail);
    commit(&comp);

    // A collected downstream bundle.
    engine(&comp)
        .publish(&req_engine::bundle::PublishOptions::default())
        .unwrap();
    commit(&comp);
    edit_config(&sys, |c| {
        c.downstream = vec![DownstreamSpec {
            id: "COMP".into(),
            bundle: "../comp/.req/bundle/COMP.json".into(),
        }];
    });
    commit(&sys);
    engine(&sys).collect(None).unwrap();
    assert_eq!(decisions(&sys), [(Downstream, "COMP".to_string())]);
}

fn req_bin(name: &str) -> PathBuf {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("debug")
        .join(exe)
}

fn run(base: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(req_bin("req"))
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

/// TC-0051-03 — the report appears only with decisions.
// VERIFIES: LLR-0048
#[test]
fn report_output() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    add(
        &p,
        RequirementType::Hlr,
        "Draft",
        None,
        RequirementStatus::Draft,
    );
    commit(&p);
    add(
        &p,
        RequirementType::Hlr,
        "Another draft",
        None,
        RequirementStatus::Draft,
    );

    let (_, text) = run(&p, &["check", "--diff", "HEAD"]);
    assert!(!text.contains("Decisions"), "{text}");
    let (_, json) = run(&p, &["--format", "json", "check", "--diff", "HEAD"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(v["diff"].get("decisions").is_none(), "{json}");

    set_text(&p, "hlr/HLR-0001.md", "status: draft", "status: approved");
    let (_, text) = run(&p, &["check", "--diff", "HEAD"]);
    assert!(
        text.contains("Decisions (1) — to be reviewed by a person:"),
        "{text}"
    );
    assert!(text.contains("status"), "{text}");
    assert!(text.contains("HLR-0001"), "{text}");
    let (_, json) = run(&p, &["--format", "json", "check", "--diff", "HEAD"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let d = &v["diff"]["decisions"][0];
    assert_eq!(d["kind"], "status");
    assert_eq!(d["id"], "HLR-0001");
    assert_eq!(d["detail"], "draft → approved");
}

fn create(server: &ReqServer, status: &str) -> Result<String, String> {
    server
        .req_create_requirement(Parameters(CreateRequirementInput {
            r#type: "hlr".into(),
            title: "Proposal".into(),
            parent: None,
            status: status.into(),
        }))
        .map(|r| format!("{:?}", r.content))
        .map_err(|e| e.message.to_string())
}

/// TC-0051-04 — MCP creates and removes drafts only.
// VERIFIES: LLR-0048
#[test]
fn mcp_create_and_remove() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    add(
        &p,
        RequirementType::Hlr,
        "Approved",
        None,
        RequirementStatus::Approved,
    );
    let server = ReqServer::new(engine(&p));

    let err = create(&server, "approved").unwrap_err();
    assert!(err.contains("refused"), "{err}");
    assert!(create(&server, "draft").unwrap().contains("HLR-0002"));

    let remove = |id: &str, force: bool| {
        server.req_remove(Parameters(RemoveInput {
            id: id.into(),
            cache_only: false,
            force,
        }))
    };
    let err = remove("HLR-0001", true).unwrap_err();
    assert!(err.message.contains("refused"), "{}", err.message);
    assert!(p.join("requirements/hlr/HLR-0001.md").exists());
    remove("HLR-0002", false).unwrap();
    assert!(!p.join("requirements/hlr/HLR-0002.md").exists());
}

/// TC-0051-05 — MCP imports as drafts and never touches decided requirements.
// VERIFIES: LLR-0048
#[test]
fn mcp_import_drafts_only() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    add(
        &p,
        RequirementType::Hlr,
        "Approved",
        None,
        RequirementStatus::Approved,
    ); // HLR-0001
    add(
        &p,
        RequirementType::Hlr,
        "Draft",
        None,
        RequirementStatus::Draft,
    ); // HLR-0002
    let server = ReqServer::new(engine(&p));
    let import = |json: &str| {
        let path = p.join("import.json"); // MCP paths must lie inside the project
        fs::write(&path, json).unwrap();
        server.req_import(Parameters(ImportInput {
            input: path.to_string_lossy().into_owned(),
            format: "json".into(),
            provenance: None,
        }))
    };
    let entry = |id: &str, title: &str| {
        format!(r#"{{"id":"{id}","type":"hlr","title":"{title}","status":"approved","text":""}}"#)
    };

    import(&format!(
        "[{},{}]",
        entry("HLR-0002", "Draft v2"),
        entry("HLR-0009", "New")
    ))
    .unwrap();
    let get = |id: &str| engine(&p).cache().get_requirement(id).unwrap().unwrap();
    assert_eq!(get("HLR-0002").title, "Draft v2");
    assert_eq!(get("HLR-0002").status, RequirementStatus::Draft);
    assert_eq!(get("HLR-0009").status, RequirementStatus::Draft);

    let before = fs::read(p.join("requirements/hlr/HLR-0001.md")).unwrap();
    let err = import(&format!(
        "[{},{}]",
        entry("HLR-0010", "Would be new"),
        entry("HLR-0001", "Hijacked")
    ))
    .unwrap_err();
    assert!(err.message.contains("HLR-0001"), "{}", err.message);
    assert_eq!(
        fs::read(p.join("requirements/hlr/HLR-0001.md")).unwrap(),
        before
    );
    assert!(!p.join("requirements/hlr/HLR-0010.md").exists());
}

/// TC-0051-06 — the MCP server does not offer `req_confirm` (nor an edit
/// tool, TC-0056-06).
// VERIFIES: LLR-0048
// VERIFIES: LLR-0052
// VERIFIES: LLR-0061
#[test]
fn mcp_offers_no_confirm() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    let mut child = Command::new(req_bin("req-mcp-server"))
        .env("REQ_BASE", &p)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start req-mcp-server");
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    ];
    {
        let stdin = child.stdin.as_mut().unwrap();
        for r in requests {
            writeln!(stdin, "{r}").unwrap();
        }
    }
    use std::io::BufRead;
    let reader = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut tools = Vec::new();
    for line in reader.lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["id"] == 2 {
            tools = v["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect();
            break;
        }
    }
    child.kill().ok();
    child.wait().ok();
    assert!(
        tools.contains(&"req_create_requirement".to_string()),
        "{tools:?}"
    );
    assert!(!tools.iter().any(|t| t == "req_confirm"), "{tools:?}");
    // Accepting or rejecting a proposal is a person's decision
    // (LLR-0061, TC-0065-02); proposing is offered.
    assert!(
        tools.contains(&"req_propose_change".to_string()),
        "{tools:?}"
    );
    assert!(
        !tools
            .iter()
            .any(|t| t.contains("accept") || t.contains("reject")),
        "{tools:?}"
    );
    // Editing a requirement is a person's tool (LLR-0052, TC-0056-06).
    assert!(
        !tools
            .iter()
            .any(|t| t.contains("update") || t.contains("edit")),
        "{tools:?}"
    );
}

/// TC-0051-07 — generated CI configurations report decisions.
// VERIFIES: LLR-0048
#[test]
fn generated_ci_reports_decisions() {
    let tmp = TempDir::new().unwrap();
    let (ok, out) = run(
        tmp.path(),
        &["ci", "github", "--output", &tmp.path().to_string_lossy()],
    );
    assert!(ok, "{out}");
    let gh = fs::read_to_string(tmp.path().join(".github/workflows/traceability.yml")).unwrap();
    assert!(gh.contains("fetch-depth: 0"), "{gh}");
    assert!(gh.contains("req check --diff \"origin/$BASE_REF\""), "{gh}");
    assert!(gh.contains("$GITHUB_STEP_SUMMARY"), "{gh}");
    let (ok, out) = run(
        tmp.path(),
        &["ci", "gitlab", "--output", &tmp.path().to_string_lossy()],
    );
    assert!(ok, "{out}");
    let gl = fs::read_to_string(tmp.path().join("traceability.gitlab-ci.yml")).unwrap();
    assert!(gl.contains("merge_request_event"), "{gl}");
    assert!(
        gl.contains("check --diff \"origin/$CI_MERGE_REQUEST_TARGET_BRANCH_NAME\""),
        "{gl}"
    );
}

/// TC-0051-08 — neither an MCP re-import nor MCP migrate makes a decision.
// VERIFIES: LLR-0048
#[test]
fn mcp_reimport_and_migrate_make_no_decision() {
    use req_mcp::server::MigrateInput;
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    add(
        &p,
        RequirementType::Hlr,
        "Top",
        None,
        RequirementStatus::Approved,
    );
    add(
        &p,
        RequirementType::Llr,
        "Draft child",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    );
    set_text(&p, "hlr/HLR-0001.md", "title: \"Top\"", "title: \"Top v2\"");
    engine(&p).scan(None, false).unwrap();
    assert_eq!(engine(&p).gaps().unwrap().suspect, ["LLR-0001"]);

    let server = ReqServer::new(engine(&p));
    fs::write(
        p.join("again.json"),
        r#"[{"id":"LLR-0001","type":"llr","title":"Draft child","status":"draft","text":"","parent":"HLR-0001"}]"#,
    )
    .unwrap();
    server
        .req_import(Parameters(ImportInput {
            input: "again.json".into(),
            format: "json".into(),
            provenance: None,
        }))
        .unwrap();
    drop(server);
    assert_eq!(
        engine(&p).gaps().unwrap().suspect,
        ["LLR-0001"],
        "re-import confirmed the link"
    );

    let legacy = p.join("requirements/hlr/HLR-0009.md");
    let text = "---\nid: HLR-0009\ntype: hlr\ntitle: Legacy\nstatus: approved\n---\n";
    fs::write(&legacy, text).unwrap();
    let server = ReqServer::new(engine(&p));
    let result = server
        .req_migrate(Parameters(MigrateInput { dry_run: false }))
        .unwrap();
    assert!(format!("{:?}", result.content).contains("HLR-0009"));
    assert_eq!(
        fs::read_to_string(&legacy).unwrap(),
        text,
        "MCP migrate rewrote a file"
    );
}

/// TC-0051-09 — removing and re-importing a suspect draft through MCP is
/// not a hidden confirmation: the decision report lists it as `confirmed`.
// VERIFIES: LLR-0048
#[test]
fn mcp_remove_and_reimport_is_reported() {
    let tmp = TempDir::new().unwrap();
    let p = project(&tmp, "p", "P");
    add(
        &p,
        RequirementType::Hlr,
        "Top",
        None,
        RequirementStatus::Approved,
    );
    add(
        &p,
        RequirementType::Llr,
        "Draft child",
        Some("HLR-0001"),
        RequirementStatus::Draft,
    );
    commit(&p);
    set_text(&p, "hlr/HLR-0001.md", "title: \"Top\"", "title: \"Top v2\"");
    commit(&p);
    engine(&p).scan(None, false).unwrap();
    assert_eq!(engine(&p).gaps().unwrap().suspect, ["LLR-0001"]);

    let server = ReqServer::new(engine(&p));
    server
        .req_remove(Parameters(RemoveInput {
            id: "LLR-0001".into(),
            cache_only: false,
            force: false,
        }))
        .unwrap();
    fs::write(
        p.join("again.json"),
        r#"[{"id":"LLR-0001","type":"llr","title":"Draft child","status":"draft","text":"","parent":"HLR-0001"}]"#,
    )
    .unwrap();
    server
        .req_import(Parameters(ImportInput {
            input: "again.json".into(),
            format: "json".into(),
            provenance: None,
        }))
        .unwrap();
    drop(server);
    fs::remove_file(p.join("again.json")).unwrap();

    // The link is no longer suspect ...
    assert!(engine(&p).gaps().unwrap().suspect.is_empty());
    // ... but the reviewer sees it as a decision.
    assert!(
        decisions(&p).contains(&(DecisionKind::Confirmed, "LLR-0001".to_string())),
        "{:?}",
        decisions(&p)
    );
}
