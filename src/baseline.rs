use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use serde::Serialize;

use crate::engine::Finding;
use crate::errors::RimpatchError;

pub const FORMAT: u32 = 1;

pub fn fingerprint(finding: &Finding) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        finding.kind, finding.mod_id, finding.rel_path, finding.op_class, finding.xpath
    )
}

#[derive(Serialize)]
struct BaselineEntry {
    kind: String,
    #[serde(rename = "mod")]
    mod_id: String,
    file: String,
    #[serde(rename = "class")]
    op_class: String,
    xpath: String,
    message: String,
    fingerprint: String,
}

#[derive(Serialize)]
struct BaselineFile {
    format: u32,
    note: String,
    findings: Vec<BaselineEntry>,
}

pub fn write(path: &Path, findings: &[Finding]) -> Result<usize, RimpatchError> {
    let mut by_fp: BTreeMap<String, BaselineEntry> = BTreeMap::new();
    for finding in findings {
        let fp = fingerprint(finding);
        by_fp.insert(
            fp.clone(),
            BaselineEntry {
                kind: finding.kind.clone(),
                mod_id: finding.mod_id.clone(),
                file: finding.rel_path.clone(),
                op_class: finding.op_class.clone(),
                xpath: finding.xpath.clone(),
                message: finding.message.clone(),
                fingerprint: fp,
            },
        );
    }
    let entries: Vec<BaselineEntry> = by_fp.into_values().collect();
    let count = entries.len();
    let payload = BaselineFile {
        format: FORMAT,
        note: "Findings accepted by rimpatch. Delete a line once you have fixed it, or regenerate with --write-baseline."
            .to_string(),
        findings: entries,
    };

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                RimpatchError::new(format!(
                    "could not write baseline {}: {err}",
                    path.display()
                ))
            })?;
        }
    }
    let rendered = serde_json::to_string_pretty(&payload)
        .map_err(|err| RimpatchError::new(format!("could not serialize baseline: {err}")))?;
    fs::write(path, format!("{rendered}\n")).map_err(|err| {
        RimpatchError::new(format!(
            "could not write baseline {}: {err}",
            path.display()
        ))
    })?;
    Ok(count)
}

pub fn load(path: &Path) -> Result<HashSet<String>, RimpatchError> {
    if !path.exists() {
        return Err(RimpatchError::new(format!(
            "baseline not found: {}. Create it with --write-baseline {}",
            path.display(),
            path.display()
        )));
    }
    let raw = fs::read_to_string(path).map_err(|err| {
        RimpatchError::new(format!("could not read baseline {}: {err}", path.display()))
    })?;
    let payload: serde_json::Value = serde_json::from_str(&raw).map_err(|err| {
        RimpatchError::new(format!("could not read baseline {}: {err}", path.display()))
    })?;

    let Some(entries) = payload
        .as_object()
        .and_then(|o| o.get("findings"))
        .and_then(|v| v.as_array())
    else {
        return Err(RimpatchError::new(format!(
            "{} is not a rimpatch baseline. Regenerate it with --write-baseline.",
            path.display()
        )));
    };

    let mut known = HashSet::new();
    for entry in entries {
        if let Some(fp) = entry
            .as_object()
            .and_then(|o| o.get("fingerprint"))
            .and_then(|v| match v {
                serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
                _ => None,
            })
        {
            known.insert(fp);
        }
    }
    Ok(known)
}

pub fn apply(
    findings: Vec<Finding>,
    known: &HashSet<String>,
) -> (Vec<Finding>, Vec<Finding>, usize) {
    let mut reported = Vec::new();
    let mut accepted = Vec::new();
    let mut matched = HashSet::new();

    for finding in findings {
        let mark = fingerprint(&finding);
        if known.contains(&mark) {
            matched.insert(mark);
            accepted.push(finding);
        } else {
            reported.push(finding);
        }
    }

    let stale = known.difference(&matched).count();
    (reported, accepted, stale)
}
