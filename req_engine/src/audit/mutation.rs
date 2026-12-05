// REQ: LLR-0027
//! Mutation testing adapter — parses `cargo mutants --json` output.
//!
//! `req` never invokes `cargo mutants` itself; the user runs it separately
//! and passes the JSON report file to `req audit mutation --report PATH`.

use crate::{Error, Result};
use req_lib::{CodeRef, MutationReport, MutationScore};
use std::collections::HashMap;
use std::path::Path;

/// Parse a `cargo mutants --json` report and correlate scores to LLR tags.
///
/// Returns a `MutationReport` containing per-LLR scores and the count of
/// mutants that did not overlap any tagged `CodeRef` range.
pub fn parse_mutants_report(
    json_path: &Path,
    code_refs: &HashMap<String, Vec<CodeRef>>,
) -> Result<MutationReport> {
    let content = std::fs::read_to_string(json_path).map_err(Error::Io)?;
    let records: Vec<serde_json::Value> = serde_json::from_str(&content)
        .map_err(|e| Error::Parse(format!("cargo mutants JSON parse error: {e}")))?;

    // Accumulate per-req_id counters
    // (total, caught, missed); BTreeMap keeps scores sorted by ID (LLR-0034)
    let mut totals: std::collections::BTreeMap<String, (usize, usize, usize)> =
        std::collections::BTreeMap::new();
    let mut untagged: usize = 0;

    for record in &records {
        let file_raw = record
            .get("file")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let line = record.get("line").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let outcome = record
            .get("outcome")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown");

        let norm_file = normalise_path(file_raw);

        let mut matched = false;
        for (req_id, refs) in code_refs {
            for cr in refs {
                let cr_file = normalise_path(&cr.file.to_string_lossy());
                let end = cr.line_end.unwrap_or(cr.line + 1);
                if cr_file == norm_file && line >= cr.line && line < end {
                    let entry = totals.entry(req_id.clone()).or_default();
                    entry.0 += 1; // total
                    match outcome {
                        "Caught" => entry.1 += 1,
                        "Missed" => entry.2 += 1,
                        _ => {} // Unviable / Timeout — counted in total only
                    }
                    matched = true;
                }
            }
        }
        if !matched {
            untagged += 1;
        }
    }

    let scores = totals
        .into_iter()
        .map(|(req_id, (total, caught, missed))| {
            let score_percent = if caught + missed > 0 {
                Some(caught as f64 / (caught + missed) as f64 * 100.0)
            } else {
                None
            };
            MutationScore {
                req_id,
                mutants_total: total,
                caught,
                missed,
                score_percent,
            }
        })
        .collect();

    Ok(MutationReport {
        scores,
        untagged_mutants: untagged,
    })
}

fn normalise_path(raw: &str) -> String {
    raw.replace('\\', "/")
}
