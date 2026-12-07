// REQ: LLR-0028
//! Line coverage adapter — parses `cargo llvm-cov --json` output.
//!
//! `req` never invokes `cargo llvm-cov` itself; the user runs it separately
//! and passes the JSON report file to `req audit coverage --report PATH`.

use crate::{Error, Result};
use req_lib::{CodeRef, LineCoverageScore};
use std::collections::HashMap;
use std::path::Path;

/// Parse a `cargo llvm-cov --json` report and compute per-LLR line hit scores.
pub fn parse_llvm_cov_report(
    json_path: &Path,
    code_refs: &HashMap<String, Vec<CodeRef>>,
) -> Result<Vec<LineCoverageScore>> {
    let content = std::fs::read_to_string(json_path).map_err(Error::Io)?;
    let root: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| Error::Parse(format!("cargo llvm-cov JSON parse error: {e}")))?;

    let data = root
        .pointer("/data/0")
        .ok_or_else(|| Error::Parse("llvm-cov JSON: missing data[0]".to_string()))?;

    let files = data
        .get("files")
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);

    // Always collect the functions array — used both in the region fallback
    // branch and in the per-CodeRef symbol fallback (Track B).
    let functions: Vec<&serde_json::Value> = data
        .get("functions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default();

    // Two coverage stores — whichever is populated wins.
    //
    // Segment store (from data[0].files[*].segments):
    //   Cursor semantics — each entry sets exec_count for all following lines
    //   until the next entry. Lookup: last entry with line ≤ query_line.
    //
    // Region store (from data[0].functions[*].regions, fallback when files=[]):
    //   Explicit-range semantics — each CodeRegion covers [start_line, end_line].
    //   Stored as line -> max_exec_count for direct lookup.
    let mut segment_coverage: HashMap<String, Vec<(usize, u64)>> = HashMap::new();
    let mut region_coverage: HashMap<String, HashMap<usize, u64>> = HashMap::new();

    // Primary path: file-level segment data (cursor semantics).
    for file_entry in files {
        let filename = file_entry
            .get("filename")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let norm = normalise_path(filename);

        let segments = file_entry
            .get("segments")
            .and_then(|v| v.as_array())
            .map(|a| a.as_slice())
            .unwrap_or(&[]);

        // Each segment: [line, col, exec_count, has_count, is_region_entry, ...]
        // Skip segments where has_count == false — those are region delimiters with
        // no meaningful exec_count and would shadow real coverage entries.
        let mut coverage_points: Vec<(usize, u64)> = segments
            .iter()
            .filter_map(|seg| {
                let arr = seg.as_array()?;
                let line = arr.first()?.as_u64()? as usize;
                let has_count = arr.get(3).and_then(|v| v.as_bool()).unwrap_or(false);
                if !has_count {
                    return None;
                }
                let exec_count = arr.get(2)?.as_u64().unwrap_or(0);
                Some((line, exec_count))
            })
            .collect();
        coverage_points.sort_by_key(|(l, _)| *l);

        segment_coverage
            .entry(norm)
            .or_default()
            .extend(coverage_points);
    }

    // Secondary path: function-level region data (explicit-range semantics).
    // Always collected from functions[] so that files not present in the
    // files[] segment section (e.g. library crates when only the binary has
    // segment data) still get line-level coverage information.
    //
    // Region format: [start_line, start_col, end_line, end_col, exec_count,
    //                 file_id, expanded_file_id, kind]
    // kind 0 = CodeRegion (has a meaningful exec_count).
    for func in &functions {
        let filenames = func
            .get("filenames")
            .and_then(|v| v.as_array())
            .map(|a| a.as_slice())
            .unwrap_or(&[]);

        let regions = func
            .get("regions")
            .and_then(|v| v.as_array())
            .map(|a| a.as_slice())
            .unwrap_or(&[]);

        for region in regions {
            let arr = match region.as_array() {
                Some(a) => a,
                None => continue,
            };
            let kind = arr.get(7).and_then(|v| v.as_u64()).unwrap_or(1);
            if kind != 0 {
                continue; // only CodeRegion
            }
            let start_line = match arr.first().and_then(|v| v.as_u64()) {
                Some(l) => l as usize,
                None => continue,
            };
            let end_line = match arr.get(2).and_then(|v| v.as_u64()) {
                Some(l) => l as usize,
                None => continue,
            };
            // A region from the report is untrusted input: an inverted or
            // absurdly long range is skipped (follow-up review B9).
            if end_line < start_line || end_line - start_line > MAX_REGION_LINES {
                continue;
            }
            let exec_count = arr.get(4).and_then(|v| v.as_u64()).unwrap_or(0);
            let file_id = arr.get(5).and_then(|v| v.as_u64()).unwrap_or(0) as usize;

            let filename = match filenames.get(file_id).and_then(|v| v.as_str()) {
                Some(f) => f,
                None => continue,
            };
            let norm = normalise_path(filename);
            // Only populate region_coverage for files not already covered by
            // segment data — the segment cursor is more precise for those files.
            if segment_coverage.contains_key(&norm) {
                continue;
            }
            let line_map = region_coverage.entry(norm).or_default();

            for line in start_line..=end_line {
                let entry = line_map.entry(line).or_insert(0);
                *entry = (*entry).max(exec_count);
            }
        }
    }

    let mut scores: Vec<LineCoverageScore> = Vec::new();

    for (req_id, refs) in code_refs {
        for cr in refs {
            let norm_file = normalise_path(&cr.file.to_string_lossy());
            let start = cr.line;
            let end = cr.line_end.unwrap_or(start + 1);

            let mut lines_total = 0usize;
            let mut lines_hit = 0usize;

            let has_line_data = if let Some(coverage) = segment_coverage.get(&norm_file) {
                for line_num in start..end {
                    // Cursor: last segment with line ≤ line_num sets exec_count.
                    let exec_count = coverage
                        .iter()
                        .rfind(|(l, _)| *l <= line_num)
                        .map(|(_, c)| *c)
                        .unwrap_or(0);
                    lines_total += 1;
                    if exec_count > 0 {
                        lines_hit += 1;
                    }
                }
                true
            } else if let Some(line_map) = region_coverage.get(&norm_file) {
                for line_num in start..end {
                    lines_total += 1;
                    if line_map.get(&line_num).copied().unwrap_or(0) > 0 {
                        lines_hit += 1;
                    }
                }
                true
            } else {
                false
            };

            // Symbol fallback (Track B): only when there is no line data for
            // the file; line data, where present, is authoritative (follow-up
            // review B2).
            if !has_line_data
                && let Some(sym) = &cr.symbol
                && sym.len() >= 4
                && let Some(covered) = symbol_covered_by_functions(sym, &norm_file, &functions)
                && covered
            {
                lines_hit = lines_total.max(1);
                lines_total = lines_total.max(1);
            }

            // Skip entries where we have neither line data nor a symbol match.
            if !has_line_data && lines_hit == 0 {
                continue;
            }

            if lines_total > 0 {
                let hit_percent = Some(lines_hit as f64 / lines_total as f64 * 100.0);
                scores.push(LineCoverageScore {
                    req_id: req_id.clone(),
                    file: cr.file.clone(),
                    lines_total,
                    lines_hit,
                    hit_percent,
                });
            }
        }
    }

    // `code_refs` is a HashMap: sort for deterministic output (LLR-0034).
    // The sort is stable, so refs of one requirement in one file keep their
    // (deterministic) order from the cache.
    scores.sort_by(|a, b| a.req_id.cmp(&b.req_id).then_with(|| a.file.cmp(&b.file)));
    Ok(scores)
}

/// Check if a function named `symbol` in file `norm_file` was called according
/// to the functions array from the llvm-cov JSON.
///
/// LLVM Itanium mangling embeds source identifiers verbatim (e.g. `scan_file`
/// appears as `9scan_file` in the mangled name), so a substring check is
/// sufficient and does not require a demangler.
///
/// Returns `Some(true)` when a matching function was called, `Some(false)` when
/// matched but not called, and `None` when no match was found.
fn symbol_covered_by_functions(
    symbol: &str,
    norm_file: &str,
    functions: &[&serde_json::Value],
) -> Option<bool> {
    for func in functions {
        // Check that this function lives in the target file.
        let in_file = func
            .get("filenames")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .any(|f| f.as_str().map(normalise_path).as_deref() == Some(norm_file))
            })
            .unwrap_or(false);
        if !in_file {
            continue;
        }

        let mangled = func.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !names_symbol(mangled, symbol) {
            continue;
        }

        let count = func.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
        return Some(count > 0);
    }
    None
}

/// Longest region taken from a coverage report, in lines.
const MAX_REGION_LINES: usize = 100_000;

/// `true` if the (possibly mangled) function name `name` names exactly
/// `symbol`: equal to it, or containing it as one length-prefixed identifier
/// (`4load`, not the start of `8load_all` and not the tail of `14load…`), as
/// in Itanium and v0 mangling (follow-up review B2).
fn names_symbol(name: &str, symbol: &str) -> bool {
    let symbol = symbol.rsplit("::").next().unwrap_or(symbol);
    if name == symbol || name.rsplit("::").next() == Some(symbol) {
        return true;
    }
    let needle = format!("{}{symbol}", symbol.len());
    name.match_indices(&needle)
        .any(|(at, _)| !name[..at].ends_with(|c: char| c.is_ascii_digit()))
}

fn normalise_path(raw: &str) -> String {
    raw.replace('\\', "/")
}
