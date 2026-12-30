use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;

use crate::defs::{load_defs, xml_files, DefDatabase};
use crate::diagnose::{
    diagnose, synthesize_rename_fixes, Diagnosis, SynthesizedFix, RENAME_MIN_MARGIN,
    RENAME_MIN_SIMILARITY,
};
use crate::discover::{LoadOrder, Mod, OFFICIAL_ORDER};
use crate::errors::RimpatchError;
use crate::operations::{parse_operation, Context, FailedOp, OpKind, Operation, Outcome, Success};
use crate::xmlutil::{
    apply_may_require, display_path, normalise_package_id, parse_failure, parse_file, ReadXmlError,
};

pub const ERROR: &str = "error";
pub const WARNING: &str = "warning";

#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: String,
    pub severity: String,
    pub rel_path: String,
    pub path: PathBuf,
    pub line: usize,
    pub mod_id: String,
    pub op_class: String,
    pub message: String,
    pub xpath: String,
    pub chain: String,
    pub diagnosis: Option<Diagnosis>,
    pub suggested_fix: Option<SynthesizedFix>,
    pub skipped: Vec<(String, usize)>,
    pub suppressed_by: String,
    pub related: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DuplicateDefEntry {
    pub def_type: String,
    pub def_name: String,
    pub owners: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub warnings: Vec<Finding>,
    pub operations_checked: usize,
    pub operations_evaluated: usize,
    pub patch_files: usize,
    pub def_files: usize,
    pub defs_loaded: usize,
    pub gated_nodes: usize,
    pub unknown_classes: BTreeMap<String, usize>,
    pub mods: Vec<String>,
    pub missing_mods: Vec<String>,
    pub starved_mods: Vec<String>,
    pub baselined: Vec<Finding>,
    pub stale_baseline: usize,
    pub vanilla_loaded: bool,
    pub elapsed: f64,
    pub game_version: String,
    pub def_owners: BTreeMap<String, Vec<String>>,
    pub def_patchers: BTreeMap<String, Vec<String>>,
    pub duplicate_defs: Vec<DuplicateDefEntry>,
    pub official_mods: HashSet<String>,
    pub synthesized_fixes: Vec<SynthesizedFix>,
}

impl Report {
    pub fn files_with_findings(&self) -> usize {
        let unique: HashSet<&str> = self.findings.iter().map(|f| f.rel_path.as_str()).collect();
        unique.len()
    }

    pub fn ok(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn to_priors(&self) -> PriorsPayload {
        build_priors(self)
    }
}

pub fn check(order: &LoadOrder, version: &str, strict: bool, warnings: bool) -> Report {
    let started = Instant::now();
    let active = order.active_ids();
    let mut database = load_defs(&order.mods, &active, version);

    let mut def_owners_sets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for source in database.sources.values() {
        if !source.def_name.is_empty() {
            def_owners_sets
                .entry(source.def_name.clone())
                .or_default()
                .insert(source.mod_info.key());
        }
    }

    let mut official_ids: HashSet<String> = order
        .mods
        .iter()
        .filter(|m| m.official)
        .map(Mod::key)
        .collect();
    for &off in OFFICIAL_ORDER {
        official_ids.insert(off.to_string());
    }

    let duplicate_defs: Vec<DuplicateDefEntry> = database
        .duplicates()
        .into_iter()
        .filter(|dup| {
            !dup.sources
                .iter()
                .all(|s| s.mod_info.official || OFFICIAL_ORDER.contains(&s.mod_info.key().as_str()))
        })
        .map(|dup| {
            let owners: BTreeSet<String> = dup.sources.iter().map(|s| s.mod_info.key()).collect();
            DuplicateDefEntry {
                def_type: dup.def_type,
                def_name: dup.def_name,
                owners: owners.into_iter().collect(),
            }
        })
        .collect();

    let starved_mods: BTreeSet<String> = order
        .unsatisfied
        .iter()
        .map(|(pid, _)| pid.clone())
        .collect();

    let mut report = Report {
        def_files: database.files_read,
        defs_loaded: database.def_count(),
        gated_nodes: database.gated_nodes,
        mods: order.mods.iter().map(|m| m.package_id.clone()).collect(),
        missing_mods: order.missing.clone(),
        vanilla_loaded: order.mods.iter().any(|m| m.official),
        starved_mods: starved_mods.into_iter().collect(),
        game_version: version.to_string(),
        def_owners: def_owners_sets
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect(),
        duplicate_defs,
        official_mods: official_ids,
        ..Report::default()
    };

    for (m, failure) in &database.parse_errors {
        report.findings.push(Finding {
            kind: "parse-error".to_string(),
            severity: ERROR.to_string(),
            rel_path: display_path(&failure.path, &m.path),
            path: failure.path.clone(),
            line: failure.line,
            mod_id: m.package_id.clone(),
            op_class: "XML".to_string(),
            message: format!("could not parse def file: {}", failure.message),
            xpath: String::new(),
            chain: String::new(),
            diagnosis: None,
            suggested_fix: None,
            skipped: Vec::new(),
            suppressed_by: String::new(),
            related: Vec::new(),
        });
    }

    let active_names: HashSet<String> = order
        .mods
        .iter()
        .map(|m| m.name.trim().to_ascii_lowercase())
        .collect();
    let doc = std::mem::replace(&mut database.doc, crate::xml_dom::Document::new_empty());
    let mut ctx = Context::new(doc, database.root, active.clone(), active_names);

    let mut failed_ops: Vec<(usize, FailedOp)> = Vec::new();
    for m in &order.mods {
        ctx.current_mod = m.key();
        let folders = m.content_folders(&active, version);
        for (_, path) in xml_files(&folders, "Patches") {
            report.patch_files += 1;
            check_patch_file(
                &path,
                m,
                &mut ctx,
                &database,
                &mut report,
                &mut failed_ops,
                strict,
            );
        }
    }
    ctx.current_mod.clear();

    report.def_patchers = ctx
        .def_patchers
        .iter()
        .map(|(name, patchers)| {
            let sorted: BTreeSet<String> = patchers.iter().cloned().collect();
            (name.clone(), sorted.into_iter().collect())
        })
        .collect();
    report.operations_evaluated = ctx.evaluated;

    if !failed_ops.is_empty() {
        let candidates: Vec<(usize, &Finding, &FailedOp)> = failed_ops
            .iter()
            .map(|(idx, fop)| (*idx, &report.findings[*idx], fop))
            .collect();
        let fixes = synthesize_rename_fixes(
            &candidates,
            &ctx,
            &database,
            RENAME_MIN_SIMILARITY,
            RENAME_MIN_MARGIN,
        );
        for (finding_idx, fix) in fixes {
            report.findings[finding_idx].suggested_fix = Some(fix.clone());
            report.synthesized_fixes.push(fix);
        }
    }

    if warnings {
        add_warnings(order, &database, &mut report);
    }
    report.elapsed = started.elapsed().as_secs_f64();
    report
}

fn check_patch_file(
    path: &Path,
    m: &Mod,
    ctx: &mut Context,
    database: &DefDatabase,
    report: &mut Report,
    failed_ops: &mut Vec<(usize, FailedOp)>,
    strict: bool,
) {
    let rel_path = display_path(path, &m.path);
    let mut patch_doc = match parse_file(path) {
        Ok(d) => d,
        Err(ReadXmlError::Syntax(err)) => {
            let failure = parse_failure(path, &err);
            report.findings.push(Finding {
                kind: "parse-error".to_string(),
                severity: ERROR.to_string(),
                rel_path,
                path: path.to_path_buf(),
                line: failure.line,
                mod_id: m.package_id.clone(),
                op_class: "XML".to_string(),
                message: format!("could not parse patch file: {}", failure.message),
                xpath: String::new(),
                chain: String::new(),
                diagnosis: None,
                suggested_fix: None,
                skipped: Vec::new(),
                suppressed_by: String::new(),
                related: Vec::new(),
            });
            return;
        }
        Err(ReadXmlError::Io(err)) => {
            report.findings.push(Finding {
                kind: "parse-error".to_string(),
                severity: ERROR.to_string(),
                rel_path,
                path: path.to_path_buf(),
                line: 0,
                mod_id: m.package_id.clone(),
                op_class: "XML".to_string(),
                message: format!("could not read patch file: {err}"),
                xpath: String::new(),
                chain: String::new(),
                diagnosis: None,
                suggested_fix: None,
                skipped: Vec::new(),
                suppressed_by: String::new(),
                related: Vec::new(),
            });
            return;
        }
    };

    let Some(root) = patch_doc.root_element() else {
        return;
    };
    let gated = apply_may_require(&mut patch_doc, root, &ctx.active_ids);
    if gated < 0 {
        return;
    }
    report.gated_nodes += gated as usize;

    let root_tag = patch_doc.tag(root).unwrap_or_default().to_string();
    if root_tag != "Patch" {
        let line = patch_doc.line(root).max(1);
        report.warnings.push(Finding {
            kind: "patch-root".to_string(),
            severity: WARNING.to_string(),
            rel_path: rel_path.clone(),
            path: path.to_path_buf(),
            line,
            mod_id: m.package_id.clone(),
            op_class: root_tag.clone(),
            message: format!("patch file root is <{root_tag}>, the game expects <Patch>"),
            xpath: String::new(),
            chain: String::new(),
            diagnosis: None,
            suggested_fix: None,
            skipped: Vec::new(),
            suppressed_by: String::new(),
            related: Vec::new(),
        });
    }

    let children = patch_doc.child_elements(root);
    let doc_arc = Arc::new(patch_doc);
    for node in children {
        let mut operation = parse_operation(Arc::clone(&doc_arc), node, path, &rel_path, &[]);
        report.operations_checked += 1;
        let outcome = operation.apply(ctx);
        record(
            &operation, &outcome, m, ctx, database, report, failed_ops, strict,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn record(
    operation: &Operation,
    outcome: &Outcome,
    m: &Mod,
    ctx: &mut Context,
    database: &DefDatabase,
    report: &mut Report,
    failed_ops: &mut Vec<(usize, FailedOp)>,
    strict: bool,
) {
    scan_tree(operation, m, report);

    let failing_owned: FailedOp;
    let failing: &FailedOp = match outcome.failing.as_deref() {
        Some(f) => f,
        None => {
            failing_owned = FailedOp::from_op(
                operation,
                outcome.reason.clone(),
                outcome.error_kind.clone(),
            );
            &failing_owned
        }
    };

    if outcome.effective_ok {
        if strict && !outcome.worker_ok {
            let finding = build_finding(
                failing,
                outcome,
                m,
                ctx,
                database,
                format!("success={}", operation.success.as_str()),
            );
            report.findings.push(finding);
        }
        return;
    }

    if operation.success == Success::Never && !strict {
        return;
    }

    let finding = build_finding(failing, outcome, m, ctx, database, String::new());
    let is_no_match = finding.kind == "no-match";
    let idx = report.findings.len();
    report.findings.push(finding);
    if is_no_match {
        failed_ops.push((idx, failing.clone()));
    }
}

fn scan_tree(operation: &Operation, m: &Mod, report: &mut Report) {
    let mut stack: Vec<&Operation> = vec![operation];
    while let Some(current) = stack.pop() {
        if let OpKind::Unknown {
            from_assembly: true,
        } = current.kind
        {
            *report
                .unknown_classes
                .entry(current.class_name.clone())
                .or_insert(0) += 1;
        }
        if !current.advisory.is_empty() {
            report.warnings.push(Finding {
                kind: "dead-operation".to_string(),
                severity: WARNING.to_string(),
                rel_path: current.rel_path.clone(),
                path: current.path.clone(),
                line: current.line,
                mod_id: m.package_id.clone(),
                op_class: current.class_name.clone(),
                message: current.advisory.clone(),
                xpath: String::new(),
                chain: String::new(),
                diagnosis: None,
                suggested_fix: None,
                skipped: Vec::new(),
                suppressed_by: String::new(),
                related: Vec::new(),
            });
        }
        match &current.kind {
            OpKind::Sequence { children } => {
                for child in children {
                    stack.push(child);
                }
            }
            OpKind::Conditional {
                match_op,
                nomatch_op,
            }
            | OpKind::FindMod {
                match_op,
                nomatch_op,
                ..
            } => {
                if let Some(b) = match_op.as_deref() {
                    stack.push(b);
                }
                if let Some(b) = nomatch_op.as_deref() {
                    stack.push(b);
                }
            }
            _ => {}
        }
    }
}

fn build_finding(
    failing: &FailedOp,
    outcome: &Outcome,
    m: &Mod,
    ctx: &mut Context,
    database: &DefDatabase,
    suppressed_by: String,
) -> Finding {
    let kind = failing
        .error_kind
        .as_deref()
        .or(outcome.error_kind.as_deref())
        .unwrap_or("no-match")
        .to_string();
    let message = if !failing.reason.is_empty() {
        failing.reason.clone()
    } else if !outcome.reason.is_empty() {
        outcome.reason.clone()
    } else {
        "failed".to_string()
    };

    let hint = if kind == "no-match" && !failing.xpath.is_empty() {
        diagnose(&failing.xpath, ctx, database)
    } else {
        None
    };

    Finding {
        kind,
        severity: ERROR.to_string(),
        rel_path: failing.rel_path.clone(),
        path: failing.path.clone(),
        line: failing.line,
        mod_id: m.package_id.clone(),
        op_class: failing.class_name.clone(),
        message,
        xpath: failing.xpath.clone(),
        chain: failing.chain_display(),
        diagnosis: hint,
        suggested_fix: None,
        skipped: outcome.skipped.clone(),
        suppressed_by,
        related: Vec::new(),
    }
}

fn add_warnings(order: &LoadOrder, database: &DefDatabase, report: &mut Report) {
    for duplicate in database.duplicates() {
        if duplicate.sources.iter().all(|s| s.mod_info.official) {
            continue;
        }
        let first = &duplicate.sources[0];
        let others = duplicate.sources[1..]
            .iter()
            .map(|src| format!("{}:{}:{}", src.mod_info.package_id, src.rel_path, src.line))
            .collect::<Vec<_>>()
            .join(", ");
        report.warnings.push(Finding {
            kind: "duplicate-defname".to_string(),
            severity: WARNING.to_string(),
            rel_path: first.rel_path.clone(),
            path: first.path.clone(),
            line: first.line,
            mod_id: first.mod_info.package_id.clone(),
            op_class: duplicate.def_type.clone(),
            message: format!(
                "{} \"{}\" is defined {} times; the last one wins",
                duplicate.def_type,
                duplicate.def_name,
                duplicate.sources.len()
            ),
            xpath: String::new(),
            chain: String::new(),
            diagnosis: None,
            suggested_fix: None,
            skipped: Vec::new(),
            suppressed_by: String::new(),
            related: vec![others],
        });
    }

    for m in &order.mods {
        if let Some(ref problem) = m.about_problem {
            report.warnings.push(Finding {
                kind: "mod-metadata".to_string(),
                severity: WARNING.to_string(),
                rel_path: "About/About.xml".to_string(),
                path: m.path.join("About").join("About.xml"),
                line: 1,
                mod_id: m.package_id.clone(),
                op_class: "About".to_string(),
                message: problem.clone(),
                xpath: String::new(),
                chain: String::new(),
                diagnosis: None,
                suggested_fix: None,
                skipped: Vec::new(),
                suppressed_by: String::new(),
                related: Vec::new(),
            });
        }
    }

    if !report.vanilla_loaded {
        return;
    }

    let by_id: HashMap<&str, &Mod> = order
        .mods
        .iter()
        .map(|m| (m.package_id.as_str(), m))
        .collect();
    let unresolved_in: HashSet<&str> = report
        .findings
        .iter()
        .filter(|f| f.kind == "no-match")
        .map(|f| f.mod_id.as_str())
        .collect();

    for (package_id, dependency) in &order.unsatisfied {
        let Some(&m) = by_id.get(package_id.as_str()) else {
            continue;
        };
        if !unresolved_in.contains(package_id.as_str()) {
            continue;
        }
        report.warnings.push(Finding {
            kind: "missing-dependency".to_string(),
            severity: WARNING.to_string(),
            rel_path: "About/About.xml".to_string(),
            path: m.path.join("About").join("About.xml"),
            line: 1,
            mod_id: package_id.clone(),
            op_class: "About".to_string(),
            message: format!(
                "declares a dependency on \"{dependency}\", which is not in the load order; patches in this mod can report as unresolved for that reason alone"
            ),
            xpath: String::new(),
            chain: String::new(),
            diagnosis: None,
            suggested_fix: None,
            skipped: Vec::new(),
            suppressed_by: String::new(),
            related: Vec::new(),
        });
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PriorsPayload {
    pub schema_version: u32,
    pub producer: String,
    pub game_version: String,
    pub mods: Vec<String>,
    pub def_owners: BTreeMap<String, Vec<String>>,
    pub def_patchers: BTreeMap<String, Vec<String>>,
    pub finding_counts: BTreeMap<String, usize>,
    pub duplicate_defs: Vec<DuplicateDefEntry>,
    pub suspect_package_ids: Vec<String>,
}

pub fn build_priors(report: &Report) -> PriorsPayload {
    let mut finding_counts: BTreeMap<String, usize> = BTreeMap::new();
    for finding in &report.findings {
        if finding.severity != ERROR {
            continue;
        }
        let pid = normalise_package_id(&finding.mod_id);
        if !pid.is_empty() {
            *finding_counts.entry(pid).or_insert(0) += 1;
        }
    }

    let mut duplicate_involvement: HashMap<String, usize> = HashMap::new();
    for entry in &report.duplicate_defs {
        for owner in &entry.owners {
            let pid = normalise_package_id(owner);
            if !pid.is_empty() {
                *duplicate_involvement.entry(pid).or_insert(0) += 1;
            }
        }
    }

    let mut patched_def_counts: HashMap<String, usize> = HashMap::new();
    for patchers in report.def_patchers.values() {
        for pid in patchers {
            let key = normalise_package_id(pid);
            if !key.is_empty() {
                *patched_def_counts.entry(key).or_insert(0) += 1;
            }
        }
    }

    let mut official_ids = report.official_mods.clone();
    for &off in OFFICIAL_ORDER {
        official_ids.insert(off.to_string());
    }

    let mut candidates: HashSet<String> = HashSet::new();
    candidates.extend(finding_counts.keys().cloned());
    candidates.extend(duplicate_involvement.keys().cloned());
    candidates.extend(patched_def_counts.keys().cloned());

    let mut suspect_package_ids: Vec<String> = candidates
        .into_iter()
        .filter(|pid| !official_ids.contains(pid))
        .collect();
    suspect_package_ids.sort_by(|a, b| {
        let fa = finding_counts.get(a).copied().unwrap_or(0);
        let fb = finding_counts.get(b).copied().unwrap_or(0);
        let da = duplicate_involvement.get(a).copied().unwrap_or(0);
        let db = duplicate_involvement.get(b).copied().unwrap_or(0);
        let pa = patched_def_counts.get(a).copied().unwrap_or(0);
        let pb = patched_def_counts.get(b).copied().unwrap_or(0);
        fb.cmp(&fa)
            .then_with(|| db.cmp(&da))
            .then_with(|| pb.cmp(&pa))
            .then_with(|| a.cmp(b))
    });

    let def_owners = report
        .def_owners
        .iter()
        .map(|(def_name, owners)| {
            let set: BTreeSet<String> = owners.iter().map(|p| normalise_package_id(p)).collect();
            (def_name.clone(), set.into_iter().collect())
        })
        .collect();

    let def_patchers = report
        .def_patchers
        .iter()
        .map(|(def_name, patchers)| {
            let set: BTreeSet<String> = patchers.iter().map(|p| normalise_package_id(p)).collect();
            (def_name.clone(), set.into_iter().collect())
        })
        .collect();

    PriorsPayload {
        schema_version: 1,
        producer: "rimpatch".to_string(),
        game_version: report.game_version.clone(),
        mods: report
            .mods
            .iter()
            .map(|p| normalise_package_id(p))
            .collect(),
        def_owners,
        def_patchers,
        finding_counts,
        duplicate_defs: report.duplicate_defs.clone(),
        suspect_package_ids,
    }
}

pub fn write_priors(path: &Path, report: &Report) -> Result<PriorsPayload, RimpatchError> {
    let payload = build_priors(report);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                RimpatchError::new(format!("could not write priors {}: {err}", path.display()))
            })?;
        }
    }
    let rendered = serde_json::to_string_pretty(&payload)
        .map_err(|err| RimpatchError::new(format!("could not serialize priors: {err}")))?;
    fs::write(path, format!("{rendered}\n")).map_err(|err| {
        RimpatchError::new(format!("could not write priors {}: {err}", path.display()))
    })?;
    Ok(payload)
}
