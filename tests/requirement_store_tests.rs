//! Integration tests for where and how requirement files are written:
//! the configured `requirements_dir` and collision-free ID allocation.

use req_engine::{Error, ReqEngine, RequirementStatus, RequirementType};
use std::fs;
use tempfile::TempDir;

/// A custom `requirements_dir` is used for writing, reading and rebuilding.
// VERIFIES: LLR-0008
#[test]
fn custom_requirements_dir_is_used_for_create_and_rebuild() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    ReqEngine::init(base, Some("custom")).unwrap();
    let config_path = req_engine::config::Config::config_path(base);
    let mut config = req_engine::config::Config::load(&config_path).unwrap();
    config.requirements_dir = "reqs".to_string();
    config.save(&config_path).unwrap();

    let id = {
        let engine = ReqEngine::open(base).unwrap();
        let req = engine
            .create_requirement(RequirementType::Hlr, "H", None, RequirementStatus::Approved)
            .unwrap();
        assert!(
            base.join("reqs/hlr")
                .join(format!("{}.md", req.id))
                .exists()
        );
        assert!(
            !base
                .join("requirements/hlr")
                .join(format!("{}.md", req.id))
                .exists()
        );
        req.id
    };

    fs::remove_file(base.join(".req/cache.db")).unwrap();
    let engine = ReqEngine::open(base).unwrap();
    engine.scan(None, true).unwrap();
    assert!(engine.cache().get_requirement(&id).unwrap().is_some());
}

/// `create_requirement` in a fresh clone (files on disk, empty cache) picks a
/// new ID instead of overwriting an existing file, and the parent check sees
/// requirements that exist only on disk.
// VERIFIES: LLR-0006
#[test]
fn create_in_fresh_clone_does_not_overwrite_existing_file() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    ReqEngine::init(base, Some("fresh")).unwrap();
    let (hlr, path) = {
        let engine = ReqEngine::open(base).unwrap();
        let hlr = engine
            .create_requirement(
                RequirementType::Hlr,
                "Original",
                None,
                RequirementStatus::Approved,
            )
            .unwrap();
        let path = engine.requirement_path(&hlr);
        (hlr, path)
    };
    let original = fs::read_to_string(&path).unwrap();

    fs::remove_file(base.join(".req/cache.db")).unwrap();
    let engine = ReqEngine::open(base).unwrap();
    let second = engine
        .create_requirement(
            RequirementType::Hlr,
            "Second",
            None,
            RequirementStatus::Draft,
        )
        .unwrap();
    assert_ne!(second.id, hlr.id);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    let child = engine
        .create_requirement(
            RequirementType::Llr,
            "Child",
            Some(&hlr.id),
            RequirementStatus::Draft,
        )
        .unwrap();
    assert_eq!(child.parent.as_deref(), Some(hlr.id.as_str()));
}

/// An existing file at the target path is never overwritten.
// VERIFIES: LLR-0006
#[test]
fn create_refuses_to_overwrite_unparseable_file() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    ReqEngine::init(base, Some("clash")).unwrap();
    let engine = ReqEngine::open(base).unwrap();
    let target = base.join("requirements/hlr/HLR-0001.md");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "hand-written, no frontmatter").unwrap();

    let err = engine
        .create_requirement(RequirementType::Hlr, "New", None, RequirementStatus::Draft)
        .unwrap_err();
    assert!(matches!(err, Error::DuplicateId(_)), "{err:?}");
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "hand-written, no frontmatter"
    );
}
