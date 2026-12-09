//! Markdown adapter for Git-native requirement storage.
//!
//! Requirements are stored as Markdown files with YAML frontmatter:
//!
//! ```markdown
//! ---
//! id: LLR-0001
//! type: llr
//! parent: HLR-0001
//! status: approved
//! aliases:
//!   - reqif-uuid-123e4567...
//! ---
//!
//! # ADC Sampling Rate
//!
//! The ADC shall sample the motor current at 10 kHz...
//! ```

use crate::adapter::RequirementAdapter;
use crate::{Error, Result};
use req_lib::{KindSet, Requirement, RequirementStatus};
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

/// YAML frontmatter structure for parsing
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
struct Frontmatter {
    id: String,
    #[serde(rename = "type")]
    req_type: String,
    title: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    parent: Option<ParentField>,
    #[serde(default)]
    parent_hashes: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    tool_version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    attributes: HashMap<String, String>,
    /// Unknown top-level fields; kept as attributes (LLR-0016).
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, serde_yaml::Value>,
}

/// The frontmatter `parent:` field: one ID or a list of IDs (LLR-0040).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
enum ParentField {
    One(String),
    Many(Vec<String>),
}

impl ParentField {
    fn into_vec(self) -> Vec<String> {
        match self {
            ParentField::One(p) => vec![p],
            ParentField::Many(ps) => ps,
        }
    }
}

/// A frontmatter scalar: written plain when it is an ID-like token, otherwise
/// as a quoted string, so no value can add or change keys (LLR-0049). Plain
/// tokens start with a letter and are none of YAML's special words (`null`,
/// `true`, `no`, …), which a reader would not take as text (follow-up B10).
// REQ: LLR-0049
fn yaml_token(s: &str) -> String {
    const SPECIAL: [&str; 10] = [
        "null", "true", "false", "yes", "no", "on", "off", "y", "n", "~",
    ];
    let plain = s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        && !s.ends_with(':')
        && !SPECIAL.contains(&s.to_ascii_lowercase().as_str());
    if plain { s.to_string() } else { yaml_quoted(s) }
}

/// A parent hash: plain when it consists of hex digits (read back as text,
/// the field is a string), otherwise quoted like any other value.
fn yaml_hash(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit()) {
        s.to_string()
    } else {
        yaml_quoted(s)
    }
}

/// A double-quoted YAML string. JSON quoting plus escapes for the characters
/// YAML does not allow unescaped (DEL and C1 controls), which would make the
/// file unreadable (follow-up B10).
fn yaml_quoted(s: &str) -> String {
    let json = serde_json::to_string(s).expect("strings serialise");
    if !json.chars().any(|c| ('\u{7f}'..='\u{9f}').contains(&c)) {
        return json;
    }
    json.chars()
        .map(|c| match c {
            '\u{7f}'..='\u{9f}' => format!("\\u{:04X}", c as u32),
            c => c.to_string(),
        })
        .collect()
}

/// The `parent:` frontmatter line: `parent: X` for one parent (unchanged
/// format), `parent: [X, Y]` for several.
// REQ: LLR-0040
// REQ: LLR-0049
fn parent_line(req: &Requirement) -> Option<String> {
    let parents: Vec<String> = req.parents().iter().map(|p| yaml_token(p)).collect();
    match parents.as_slice() {
        [] => None,
        [one] => Some(format!("parent: {}", one)),
        many => Some(format!("parent: [{}]", many.join(", "))),
    }
}

/// The `parent_hashes:` frontmatter block (empty when there are none).
// REQ: LLR-0041
fn parent_hashes_lines(req: &Requirement) -> Vec<String> {
    if req.parent_hashes.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["parent_hashes:".to_string()];
    lines.extend(
        req.parent_hashes
            .iter()
            .map(|(parent, hash)| format!("  {}: {}", yaml_token(parent), yaml_hash(hash))),
    );
    lines
}

/// Replace (or insert) the `parent_hashes:` block in the frontmatter of
/// `content`, leaving every other line untouched. The block goes right after
/// the `parent:` field. Line endings of the file are preserved.
// REQ: LLR-0041
pub fn set_parent_hashes_in_content(content: &str, req: &Requirement) -> Result<String> {
    let nl = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let lines: Vec<&str> = content.split(nl).collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return Err(Error::Parse("No YAML frontmatter found".to_string()));
    }
    let end = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == "---")
        .map(|i| i + 1)
        .ok_or_else(|| Error::Parse("Unclosed YAML frontmatter".to_string()))?;

    // A top-level key plus its indented continuation lines.
    let field_range = |key: &str| -> Option<(usize, usize)> {
        let start = (1..end).find(|&i| lines[i].starts_with(&format!("{key}:")))?;
        let mut stop = start + 1;
        while stop < end && (lines[stop].starts_with(' ') || lines[stop].starts_with('\t')) {
            stop += 1;
        }
        Some((start, stop))
    };

    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    if let Some((start, stop)) = field_range("parent_hashes") {
        out.drain(start..stop);
    }
    let new_block = parent_hashes_lines(req);
    if !new_block.is_empty() {
        // Recompute positions on the (possibly shortened) frontmatter.
        let current: Vec<&str> = out.iter().map(String::as_str).collect();
        let end = current
            .iter()
            .skip(1)
            .position(|l| l.trim_end() == "---")
            .map(|i| i + 1)
            .unwrap_or(1);
        let insert_at = (1..end)
            .find(|&i| current[i].starts_with("parent:"))
            .map(|start| {
                let mut stop = start + 1;
                while stop < end
                    && (current[stop].starts_with(' ') || current[stop].starts_with('\t'))
                {
                    stop += 1;
                }
                stop
            })
            .unwrap_or(end);
        for (offset, line) in new_block.into_iter().enumerate() {
            out.insert(insert_at + offset, line);
        }
    }
    Ok(out.join(nl))
}

/// Which fields of a requirement [`update_fields_in_content`] rewrites.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChangedFields {
    pub title: bool,
    pub text: bool,
    pub status: bool,
    pub parents: bool,
}

/// Rewrite only the changed fields of a requirement file (LLR-0052): the
/// `title:`, `status:` and `parent:` lines of the frontmatter and the text
/// after it. Every other line, unknown fields included, and the line
/// endings stay as they are. Parent hashes are set separately with
/// [`set_parent_hashes_in_content`].
// REQ: LLR-0052
pub fn update_fields_in_content(
    content: &str,
    req: &Requirement,
    changed: ChangedFields,
) -> Result<String> {
    let nl = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = content.split(nl).map(str::to_string).collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return Err(Error::Parse("No YAML frontmatter found".to_string()));
    }
    let frontmatter_end = |lines: &[String]| {
        lines
            .iter()
            .skip(1)
            .position(|l| l.trim_end() == "---")
            .map(|i| i + 1)
            .ok_or_else(|| Error::Parse("Unclosed YAML frontmatter".to_string()))
    };
    // Replace a top-level field (with its indented continuation lines) by
    // `new`, or insert `new` after the first of `after` that exists.
    let set_field = |lines: &mut Vec<String>, key: &str, new: Option<String>, after: &[&str]| {
        let end = frontmatter_end(lines)?;
        let start = (1..end).find(|&i| lines[i].starts_with(&format!("{key}:")));
        match start {
            Some(start) => {
                let mut stop = start + 1;
                while stop < end && (lines[stop].starts_with(' ') || lines[stop].starts_with('\t'))
                {
                    stop += 1;
                }
                lines.drain(start..stop);
                if let Some(line) = new {
                    lines.insert(start, line);
                }
            }
            None => {
                if let Some(line) = new {
                    let at = after
                        .iter()
                        .find_map(|k| (1..end).find(|&i| lines[i].starts_with(&format!("{k}:"))))
                        .map_or(end, |i| i + 1);
                    lines.insert(at, line);
                }
            }
        }
        Ok::<(), Error>(())
    };
    if changed.title {
        set_field(
            &mut lines,
            "title",
            Some(format!("title: {}", yaml_quoted(&req.title))),
            &["type", "id"],
        )?;
    }
    if changed.status {
        set_field(
            &mut lines,
            "status",
            Some(format!("status: {}", req.status.as_str())),
            &["title", "type"],
        )?;
    }
    if changed.parents {
        set_field(
            &mut lines,
            "parent",
            parent_line(req),
            &["tool_version", "status"],
        )?;
    }
    if changed.text {
        let end = frontmatter_end(&lines)?;
        lines.truncate(end + 1);
        lines.push(String::new());
        let text = req.text.trim();
        if !text.is_empty() {
            lines.extend(text.lines().map(str::to_string));
            lines.push(String::new());
        }
    }
    Ok(lines.join(nl))
}

/// Set `tool_version` in the frontmatter of a requirement file to the
/// running tool's version (LLR-0013): replaces an existing line, otherwise
/// inserts one after `status:` (or before the closing `---`). Line endings
/// are kept.
// REQ: LLR-0013
pub fn set_tool_version_in_content(content: &str) -> Result<String> {
    let nl = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = content.split(nl).map(str::to_string).collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return Err(Error::Parse("No YAML frontmatter found".to_string()));
    }
    let end = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == "---")
        .map(|i| i + 1)
        .ok_or_else(|| Error::Parse("Unclosed YAML frontmatter".to_string()))?;
    let line = format!("tool_version: {}", env!("CARGO_PKG_VERSION"));
    match (1..end).find(|&i| lines[i].starts_with("tool_version:")) {
        Some(i) => lines[i] = line,
        None => {
            let at = (1..end)
                .find(|&i| lines[i].starts_with("status:"))
                .map_or(end, |i| i + 1);
            lines.insert(at, line);
        }
    }
    Ok(lines.join(nl))
}

/// Markdown adapter for reading/writing requirements
pub struct MarkdownAdapter {
    /// Kinds accepted in the frontmatter `type:` field.
    kinds: KindSet,
}

impl MarkdownAdapter {
    /// Create a new MarkdownAdapter for the built-in kinds
    pub fn new() -> Self {
        Self::with_kinds(KindSet::builtin())
    }

    /// Create a MarkdownAdapter that accepts the given project kinds
    pub fn with_kinds(kinds: KindSet) -> Self {
        Self { kinds }
    }

    /// Parse a single markdown file into a requirement
    ///
    /// `created`/`modified` come from the file's modification time, so repeated
    /// scans of an unchanged file yield identical timestamps.
    // REQ: LLR-0003
    fn parse_file(&self, path: &Path) -> Result<Requirement> {
        let content = fs::read_to_string(path)?;
        let mut req = self.parse_content(&content, Some(path.to_path_buf()))?;
        if let Ok(mtime) = fs::metadata(path).and_then(|m| m.modified()) {
            let ts: chrono::DateTime<chrono::Utc> = mtime.into();
            req.created = ts;
            req.modified = ts;
        }
        Ok(req)
    }

    /// Parse markdown content into a requirement
    // REQ: LLR-0003
    // REQ: LLR-0040
    // REQ: LLR-0016
    // REQ: LLR-0051
    pub fn parse_content(
        &self,
        content: &str,
        source_file: Option<std::path::PathBuf>,
    ) -> Result<Requirement> {
        let (frontmatter, body) = self.extract_frontmatter(content)?;

        let req_type = self
            .kinds
            .parse(&frontmatter.req_type)
            .ok_or_else(|| Error::InvalidRequirementType(frontmatter.req_type.clone()))?;

        // A missing status defaults to draft; an invalid one is an error, not a
        // silent draft (LLR-0016).
        let status = match frontmatter.status.trim() {
            "" => RequirementStatus::Draft,
            s => RequirementStatus::from_str(s)
                .ok_or_else(|| Error::Parse(format!("invalid status '{s}'")))?,
        };

        let title = frontmatter.title.clone().unwrap_or_else(|| {
            self.extract_title(body)
                .unwrap_or_else(|| "Untitled".to_string())
        });

        let text = self.clean_body(body);

        let mut req = Requirement {
            id: frontmatter.id,
            req_type,
            title,
            text,
            status,
            parent: None,
            additional_parents: Vec::new(),
            parent_hashes: frontmatter.parent_hashes,
            aliases: frontmatter.aliases,
            attributes: frontmatter.attributes,
            source_file,
            created: chrono::Utc::now(),
            modified: chrono::Utc::now(),
        };
        req.set_parents(
            frontmatter
                .parent
                .map(ParentField::into_vec)
                .unwrap_or_default(),
        );
        // Unknown top-level fields are preserved as attributes (LLR-0016).
        for (key, value) in frontmatter.extra {
            let text = match value {
                serde_yaml::Value::String(s) => s,
                other => serde_yaml::to_string(&other)
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            };
            req.attributes.entry(key).or_insert(text);
        }
        Ok(req)
    }

    /// Unknown frontmatter fields whose value is a list or a mapping: they
    /// are kept as text attributes, so rewriting the file would change their
    /// type (follow-up review, finding 8).
    pub fn nested_unknown_fields(&self, content: &str) -> Result<Vec<String>> {
        let (frontmatter, _) = self.extract_frontmatter(content)?;
        Ok(frontmatter
            .extra
            .into_iter()
            .filter(|(_, v)| {
                matches!(
                    v,
                    serde_yaml::Value::Sequence(_)
                        | serde_yaml::Value::Mapping(_)
                        | serde_yaml::Value::Tagged(_)
                )
            })
            .map(|(k, _)| k)
            .collect())
    }

    fn extract_frontmatter<'a>(&self, content: &'a str) -> Result<(Frontmatter, &'a str)> {
        if !content.starts_with("---\n") && !content.starts_with("---\r\n") {
            return Err(Error::Parse("No YAML frontmatter found".to_string()));
        }

        let start = if content.starts_with("---\r\n") { 5 } else { 4 };
        let rest = &content[start..];

        let end_pos = rest
            .find("\n---\n")
            .or_else(|| rest.find("\n---\r\n"))
            .or_else(|| rest.find("\r\n---\r\n"))
            .ok_or_else(|| Error::Parse("Unclosed YAML frontmatter".to_string()))?;

        let yaml_content = &rest[..end_pos];
        let body_start = if rest[end_pos..].starts_with("\n---\r\n") {
            end_pos + 6
        } else if rest[end_pos..].starts_with("\r\n---\r\n") {
            end_pos + 8
        } else {
            end_pos + 5
        };

        let body = &rest[body_start..];

        let frontmatter: Frontmatter = serde_yaml::from_str(yaml_content)
            .map_err(|e| Error::Parse(format!("YAML parsing error: {}", e)))?;

        Ok((frontmatter, body))
    }

    fn extract_title(&self, body: &str) -> Option<String> {
        for line in body.lines() {
            let line = line.trim();
            if let Some(title) = line.strip_prefix("# ") {
                return Some(title.trim().to_string());
            }
        }
        None
    }

    fn clean_body(&self, body: &str) -> String {
        let mut lines: Vec<&str> = body.lines().collect();

        if lines
            .first()
            .is_some_and(|first| first.trim().starts_with("# "))
        {
            lines.remove(0);
        }

        while lines.first().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.remove(0);
        }
        while lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.pop();
        }

        lines.join("\n")
    }

    fn write_file(&self, req: &Requirement, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, self.format_to_string(req)?)?;
        Ok(())
    }

    /// Serialise a requirement to a Markdown string (same format as write_file).
    pub fn format_to_string(&self, req: &Requirement) -> Result<String> {
        let mut buf: Vec<u8> = Vec::new();
        let mut w = BufWriter::new(&mut buf);

        writeln!(w, "---")?;
        writeln!(w, "id: {}", yaml_token(&req.id))?;
        writeln!(w, "type: {}", req.req_type.as_str())?;
        writeln!(w, "title: {}", yaml_quoted(&req.title))?;
        writeln!(w, "status: {}", req.status.as_str())?;
        writeln!(w, "tool_version: {}", env!("CARGO_PKG_VERSION"))?;
        if let Some(line) = parent_line(req) {
            writeln!(w, "{}", line)?;
        }
        for line in parent_hashes_lines(req) {
            writeln!(w, "{}", line)?;
        }
        if !req.aliases.is_empty() {
            writeln!(w, "aliases:")?;
            for alias in &req.aliases {
                writeln!(w, "  - {}", yaml_token(alias))?;
            }
        }
        if !req.attributes.is_empty() {
            writeln!(w, "attributes:")?;
            let mut attrs: Vec<_> = req.attributes.iter().collect();
            attrs.sort_by_key(|(k, _)| k.as_str());
            for (key, value) in attrs {
                writeln!(w, "  {}: {}", yaml_token(key), yaml_quoted(value))?;
            }
        }
        writeln!(w, "---")?;
        writeln!(w)?;
        let text = req.text.trim();
        if !text.is_empty() {
            writeln!(w, "{}", text)?;
        }
        w.flush()?;
        drop(w);
        String::from_utf8(buf).map_err(|e| Error::Parse(e.to_string()))
    }

    /// Get the file path for a requirement in the default `requirements/` layout
    /// below the project root `base`.
    pub fn get_requirement_path(base: &Path, req: &Requirement) -> std::path::PathBuf {
        Self::path_in_requirements_dir(&base.join("requirements"), req)
    }

    /// Get the file path for a requirement below an explicit requirements
    /// directory (`<req_dir>/<type>/<ID>.md`).
    pub fn path_in_requirements_dir(req_dir: &Path, req: &Requirement) -> std::path::PathBuf {
        req_dir
            .join(req.req_type.as_str())
            .join(format!("{}.md", req.id))
    }

    /// Write requirements below an explicit requirements directory, e.g. the
    /// configured `requirements_dir`.
    // REQ: LLR-0003
    pub fn write_to_requirements_dir(
        &self,
        requirements: &[Requirement],
        req_dir: &Path,
    ) -> Result<()> {
        // Never build a path from an unsafe ID (LLR-0049).
        if let Some(bad) = requirements
            .iter()
            .find(|r| !req_lib::namespace::is_safe_id(&r.id))
        {
            return Err(Error::InvalidIdFormat(bad.id.clone()));
        }
        for req in requirements {
            self.write_file(req, &Self::path_in_requirements_dir(req_dir, req))?;
        }
        Ok(())
    }
}

impl MarkdownAdapter {
    /// Parse every requirement file below `dir`, skipping hidden files and the
    /// subtree `exclude` (e.g. `requirements/external`, LLR-0044). Files that
    /// fail to parse are reported on stderr and skipped.
    // REQ: LLR-0044
    pub fn read_tree(&self, dir: &Path, exclude: Option<&Path>) -> Vec<Requirement> {
        let (requirements, errors) = self.read_tree_checked(dir, exclude);
        for (path, e) in errors {
            eprintln!("Warning: Failed to parse {}: {}", path.display(), e);
        }
        requirements
    }

    /// Like [`MarkdownAdapter::read_tree`], but returns the files that could
    /// not be parsed instead of printing them (LLR-0016).
    // REQ: LLR-0016
    // REQ: LLR-0051
    pub fn read_tree_checked(
        &self,
        dir: &Path,
        exclude: Option<&Path>,
    ) -> (Vec<Requirement>, Vec<(std::path::PathBuf, String)>) {
        let mut requirements = Vec::new();
        let mut errors = Vec::new();
        for entry in walkdir::WalkDir::new(dir)
            .follow_links(true)
            .into_iter()
            .filter_entry(|e| exclude.is_none_or(|x| e.path() != x))
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if path.extension().map(|e| e == "md").unwrap_or(false) {
                if path
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(true)
                {
                    continue;
                }

                match self.parse_file(path) {
                    Ok(req) => requirements.push(req),
                    Err(e) => errors.push((path.to_path_buf(), e.to_string())),
                }
            }
        }
        (requirements, errors)
    }
}

impl Default for MarkdownAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl RequirementAdapter for MarkdownAdapter {
    fn name(&self) -> &'static str {
        "markdown"
    }

    fn read(&self, source: &Path) -> Result<Vec<Requirement>> {
        let mut requirements = Vec::new();

        if source.is_file() {
            let req = self.parse_file(source)?;
            requirements.push(req);
        } else if source.is_dir() {
            requirements = self.read_tree(source, None);
        }

        Ok(requirements)
    }

    fn write(&self, requirements: &[Requirement], target: &Path) -> Result<()> {
        for req in requirements {
            let path = Self::get_requirement_path(target, req);
            self.write_file(req, &path)?;
        }
        Ok(())
    }

    fn can_handle(&self, source: &Path) -> bool {
        if source.is_file() {
            source.extension().map(|e| e == "md").unwrap_or(false)
        } else if source.is_dir() {
            source.join("requirements").exists()
                || walkdir::WalkDir::new(source)
                    .min_depth(1)
                    .max_depth(2)
                    .into_iter()
                    .filter_map(|e| e.ok())
                    .any(|e| e.path().extension().map(|e| e == "md").unwrap_or(false))
        } else {
            false
        }
    }
}
