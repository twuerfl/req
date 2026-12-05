//! Requirement kinds (LLR-0038, LLR-0039).
//!
//! A [`RequirementType`] is a cheap, copyable handle to a [`KindDef`]. The
//! built-in kinds HLR → LLR → TST are always available as constants. Projects
//! may define their own kinds in `.req/config.toml`; those are described by
//! [`KindSpec`]s and validated into a [`KindSet`]. All lookups by name or
//! prefix go through an explicit `KindSet` — there is no global registry.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

/// What a requirement kind is for. Trace, gap and coverage rules are
/// expressed via roles instead of concrete kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindRole {
    /// Top of the local hierarchy; expected to be refined by children (HLR).
    TopLevel,
    /// Has a parent and is expected to be refined further (e.g. a subsystem
    /// requirement between system and software level).
    Intermediate,
    /// Refines a parent and is expected to be implemented in code and
    /// verified by tests (LLR).
    Implementation,
    /// Verification artefact (TST).
    Verification,
}

/// Definition of one requirement kind.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct KindDef {
    /// Lowercase identifier used in frontmatter `type:` and directory names.
    pub slug: &'static str,
    /// Uppercase prefix used in requirement IDs (`<prefix>-NNNN`).
    pub prefix: &'static str,
    /// Human-readable name.
    pub name: &'static str,
    /// Role of the kind in trace, gap and coverage rules.
    pub role: KindRole,
    /// Additional accepted spellings for name lookups.
    pub aliases: &'static [&'static str],
    /// Prefixes of the kinds a parent of this kind may have.
    pub parents: &'static [&'static str],
    /// Prefixes of the (non-verification) kinds that refine this kind.
    pub children: &'static [&'static str],
    /// Whether `req check` reports a parent of a kind not listed in
    /// `parents`. Off for the built-in kinds to keep their behaviour.
    pub enforce_parent_kind: bool,
}

impl KindDef {
    /// A requirement of this kind must have a parent.
    pub fn requires_parent(&self) -> bool {
        matches!(self.role, KindRole::Intermediate | KindRole::Implementation)
            && !self.parents.is_empty()
    }

    /// A requirement of this kind is expected to be refined by children.
    pub fn expects_children(&self) -> bool {
        matches!(self.role, KindRole::TopLevel | KindRole::Intermediate)
    }

    /// A requirement of this kind is expected to be implemented in code.
    pub fn expects_code(&self) -> bool {
        self.role == KindRole::Implementation
    }
}

static HLR_DEF: KindDef = KindDef {
    slug: "hlr",
    prefix: "HLR",
    name: "High-Level Requirement",
    role: KindRole::TopLevel,
    aliases: &[],
    parents: &[],
    children: &["LLR"],
    enforce_parent_kind: false,
};
static LLR_DEF: KindDef = KindDef {
    slug: "llr",
    prefix: "LLR",
    name: "Low-Level Requirement",
    role: KindRole::Implementation,
    aliases: &[],
    parents: &["HLR"],
    children: &[],
    enforce_parent_kind: false,
};
static TST_DEF: KindDef = KindDef {
    slug: "tst",
    prefix: "TST",
    name: "Test Specification",
    role: KindRole::Verification,
    aliases: &["test"],
    parents: &["LLR"],
    children: &[],
    enforce_parent_kind: false,
};

/// Requirement kind — a cheap, copyable handle to a [`KindDef`].
///
/// The built-in kinds are available as `RequirementType::Hlr`, `::Llr` and
/// `::Tst`. All kind-specific knowledge (prefix, slug, role) lives in the
/// definition; callers query it instead of matching on concrete kinds.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequirementType(&'static KindDef);

#[allow(non_upper_case_globals)]
impl RequirementType {
    /// High-Level Requirement
    pub const Hlr: Self = Self(&HLR_DEF);
    /// Low-Level Requirement
    pub const Llr: Self = Self(&LLR_DEF);
    /// Test specification
    pub const Tst: Self = Self(&TST_DEF);

    const BUILTIN: [Self; 3] = [Self::Hlr, Self::Llr, Self::Tst];

    /// All built-in kinds, in hierarchy order (HLR, LLR, TST).
    // REQ: LLR-0038
    pub fn builtin() -> &'static [Self] {
        &Self::BUILTIN
    }

    /// The kind's definition.
    pub fn def(&self) -> &'static KindDef {
        self.0
    }

    /// Returns the lowercase string representation (e.g., `"hlr"`)
    pub fn as_str(&self) -> &'static str {
        self.0.slug
    }

    /// Parses a built-in kind name; returns `None` for unknown values.
    /// Project-defined kinds are resolved with [`KindSet::parse`].
    // Intentionally not `std::str::FromStr`: returns `Option` and is part of the
    // qualified public API; changing the signature requires its own LLR.
    #[allow(clippy::should_implement_trait)]
    // REQ: LLR-0038
    pub fn from_str(s: &str) -> Option<Self> {
        KindSet::builtin().parse(s)
    }

    /// Looks up a built-in kind by its exact ID prefix (e.g. `"LLR"`).
    /// Project-defined kinds are resolved with [`KindSet::from_prefix`].
    // REQ: LLR-0038
    pub fn from_prefix(prefix: &str) -> Option<Self> {
        KindSet::builtin().from_prefix(prefix)
    }

    /// Get the ID prefix for this requirement type
    pub fn id_prefix(&self) -> &'static str {
        self.0.prefix
    }

    /// Human-readable name of the kind.
    pub fn name(&self) -> &'static str {
        self.0.name
    }

    /// Role of the kind in trace, gap and coverage rules.
    pub fn role(&self) -> KindRole {
        self.0.role
    }

    /// Whether this is one of the built-in kinds.
    pub fn is_builtin(&self) -> bool {
        Self::BUILTIN.contains(self)
    }
}

impl std::fmt::Debug for RequirementType {
    /// Prints like the former enum variants (`Hlr`, `Llr`, `Tst`).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut chars = self.0.slug.chars();
        if let Some(first) = chars.next() {
            write!(f, "{}{}", first.to_ascii_uppercase(), chars.as_str())?;
        }
        Ok(())
    }
}

impl std::fmt::Display for RequirementType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl Serialize for RequirementType {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RequirementType {
    /// Accepts exactly a built-in slug (`"hlr"`, `"llr"`, `"tst"`), as before.
    /// Adapters that support project-defined kinds map the type themselves.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::builtin()
            .iter()
            .copied()
            .find(|t| t.0.slug == s)
            .ok_or_else(|| {
                let expected: Vec<String> = Self::builtin()
                    .iter()
                    .map(|t| format!("`{}`", t.as_str()))
                    .collect();
                serde::de::Error::custom(format!(
                    "unknown variant `{s}`, expected one of {}",
                    expected.join(", ")
                ))
            })
    }
}

// ── Project-defined kinds ────────────────────────────────────────────────────

/// Role of a configured kind as written in `.req/config.toml`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KindSpecRole {
    /// A requirement level (its structural role follows from `parents`).
    #[default]
    Requirement,
    /// A verification artefact (like TST).
    Verification,
}

/// One `[[kinds]]` entry of `.req/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindSpec {
    /// ID prefix, uppercase ASCII letters only (e.g. `"SYS"`).
    pub prefix: String,
    /// Human-readable name; defaults to the prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `requirement` (default) or `verification`.
    #[serde(default)]
    pub role: KindSpecRole,
    /// Prefixes of the kinds a parent may have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
}

/// The set of requirement kinds active in a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindSet {
    kinds: Vec<RequirementType>,
}

impl KindSet {
    /// The built-in HLR → LLR → TST kinds.
    pub fn builtin() -> Self {
        Self {
            kinds: RequirementType::builtin().to_vec(),
        }
    }

    /// Build a kind set from configuration. An empty list yields the
    /// built-in kinds. Returns an actionable message for invalid input.
    // REQ: LLR-0039
    pub fn from_specs(specs: &[KindSpec]) -> Result<Self, String> {
        if specs.is_empty() {
            return Ok(Self::builtin());
        }

        let mut by_prefix: HashMap<&str, &KindSpec> = HashMap::new();
        for spec in specs {
            if spec.prefix.is_empty() || !spec.prefix.chars().all(|c| c.is_ascii_uppercase()) {
                return Err(format!(
                    "kind prefix `{}` is invalid: use uppercase ASCII letters only (e.g. `SYS`)",
                    spec.prefix
                ));
            }
            if by_prefix.insert(&spec.prefix, spec).is_some() {
                return Err(format!("kind prefix `{}` is defined twice", spec.prefix));
            }
        }
        for spec in specs {
            for parent in &spec.parents {
                let Some(parent_spec) = by_prefix.get(parent.as_str()) else {
                    return Err(format!(
                        "kind `{}` lists unknown parent kind `{parent}`",
                        spec.prefix
                    ));
                };
                if parent_spec.role == KindSpecRole::Verification {
                    return Err(format!(
                        "kind `{}` lists verification kind `{parent}` as parent",
                        spec.prefix
                    ));
                }
            }
        }
        if let Some(cycle) = find_cycle(specs, &by_prefix) {
            return Err(format!("kind parents form a cycle: {}", cycle.join(" → ")));
        }

        let kinds = specs
            .iter()
            .map(|spec| {
                let children: Vec<String> = specs
                    .iter()
                    .filter(|c| c.role == KindSpecRole::Requirement)
                    .filter(|c| c.parents.contains(&spec.prefix))
                    .map(|c| c.prefix.clone())
                    .collect();
                let role = match spec.role {
                    KindSpecRole::Verification => KindRole::Verification,
                    KindSpecRole::Requirement => {
                        match (spec.parents.is_empty(), children.is_empty()) {
                            (true, false) => KindRole::TopLevel,
                            (false, false) => KindRole::Intermediate,
                            (_, true) => KindRole::Implementation,
                        }
                    }
                };
                RequirementType(intern(OwnedKindDef {
                    slug: spec.prefix.to_lowercase(),
                    prefix: spec.prefix.clone(),
                    name: spec.name.clone().unwrap_or_else(|| spec.prefix.clone()),
                    role,
                    parents: spec.parents.clone(),
                    children,
                }))
            })
            .collect();
        Ok(Self { kinds })
    }

    /// The kinds in configuration order.
    pub fn kinds(&self) -> &[RequirementType] {
        &self.kinds
    }

    /// Whether `kind` belongs to this set.
    pub fn contains(&self, kind: RequirementType) -> bool {
        self.kinds.contains(&kind)
    }

    /// Whether this is exactly the built-in kind set.
    pub fn is_builtin(&self) -> bool {
        self.kinds == RequirementType::builtin()
    }

    /// Look up a kind by slug, prefix or alias, ignoring ASCII case.
    // REQ: LLR-0039
    pub fn parse(&self, s: &str) -> Option<RequirementType> {
        let lower = s.to_lowercase();
        self.kinds
            .iter()
            .copied()
            .find(|t| t.0.slug == lower || t.0.aliases.contains(&lower.as_str()))
    }

    /// Look up a kind by its exact ID prefix (e.g. `"LLR"`).
    // REQ: LLR-0039
    pub fn from_prefix(&self, prefix: &str) -> Option<RequirementType> {
        self.kinds.iter().copied().find(|t| t.0.prefix == prefix)
    }

    /// Split an ID like `SYS-0012` into its kind and number.
    // REQ: LLR-0039
    pub fn parse_id(&self, id: &str) -> Option<(RequirementType, u32)> {
        let (prefix, number) = id.split_once('-')?;
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        Some((self.from_prefix(prefix)?, number.parse().ok()?))
    }
}

impl Default for KindSet {
    fn default() -> Self {
        Self::builtin()
    }
}

/// Returns one cycle in the parent graph of `specs`, if any.
fn find_cycle(specs: &[KindSpec], by_prefix: &HashMap<&str, &KindSpec>) -> Option<Vec<String>> {
    fn visit<'a>(
        prefix: &'a str,
        by_prefix: &HashMap<&str, &'a KindSpec>,
        path: &mut Vec<&'a str>,
        done: &mut BTreeSet<&'a str>,
    ) -> Option<Vec<String>> {
        if let Some(pos) = path.iter().position(|p| *p == prefix) {
            let mut cycle: Vec<String> = path[pos..].iter().map(|p| p.to_string()).collect();
            cycle.push(prefix.to_string());
            return Some(cycle);
        }
        if done.contains(prefix) {
            return None;
        }
        path.push(prefix);
        for parent in &by_prefix[prefix].parents {
            if let Some(c) = visit(parent, by_prefix, path, done) {
                return Some(c);
            }
        }
        path.pop();
        done.insert(prefix);
        None
    }
    let mut done = BTreeSet::new();
    specs
        .iter()
        .find_map(|s| visit(&s.prefix, by_prefix, &mut Vec::new(), &mut done))
}

/// Owned form of a [`KindDef`], used as interning key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OwnedKindDef {
    slug: String,
    prefix: String,
    name: String,
    role: KindRole,
    parents: Vec<String>,
    children: Vec<String>,
}

/// Return the `'static` definition for `def`, allocating it at most once per
/// distinct content. This is a pure memo: the result depends only on `def`.
fn intern(def: OwnedKindDef) -> &'static KindDef {
    static INTERNED: OnceLock<Mutex<HashMap<OwnedKindDef, &'static KindDef>>> = OnceLock::new();
    let mut map = INTERNED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = map.get(&def) {
        return existing;
    }
    let leak_str = |s: &str| -> &'static str { Box::leak(s.to_owned().into_boxed_str()) };
    let leak_list = |v: &[String]| -> &'static [&'static str] {
        Box::leak(
            v.iter()
                .map(|s| leak_str(s))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        )
    };
    let leaked: &'static KindDef = Box::leak(Box::new(KindDef {
        slug: leak_str(&def.slug),
        prefix: leak_str(&def.prefix),
        name: leak_str(&def.name),
        role: def.role,
        aliases: &[],
        parents: leak_list(&def.parents),
        children: leak_list(&def.children),
        enforce_parent_kind: true,
    }));
    map.insert(def, leaked);
    leaked
}
