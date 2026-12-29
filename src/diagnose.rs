use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use regex::Regex;
use serde::Serialize;

use crate::defs::DefDatabase;
use crate::engine::Finding;
use crate::errors::RimpatchError;
use crate::operations::{parse_operation, Context, FailedOp, OpKind};
use crate::similarity::{get_close_matches, sequence_ratio};
use crate::xml_dom::{Document, NodeId};
use crate::xmlutil::normalise_package_id;
use crate::xpath::split_union;

pub const RENAME_MIN_SIMILARITY: f64 = 0.75;
pub const RENAME_MIN_MARGIN: f64 = 0.08;

fn predicate_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)^\s*(@?[\w:.\-]+)\s*=\s*(?:'([^']*)'|"([^"]*)")\s*$"#)
            .expect("valid predicate regex")
    })
}

fn step_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)^([\w:.\-*@]+)(?:\[(.*)\])?$").expect("valid step regex"))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SynthesizedFix {
    pub mod_id: String,
    pub rel_path: String,
    pub line: usize,
    pub def_type: String,
    pub old_def_name: String,
    pub new_def_name: String,
    pub similarity: f64,
    pub original_xpath: String,
    pub fixed_xpath: String,
    pub matched: usize,
    pub verified: bool,
    pub patch_xml: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SynthesizedFixJson {
    #[serde(rename = "mod")]
    pub mod_id: String,
    pub file: String,
    pub line: usize,
    pub def_type: String,
    pub old_def_name: String,
    pub new_def_name: String,
    pub similarity: f64,
    pub original_xpath: String,
    pub fixed_xpath: String,
    pub matched: usize,
    pub verified: bool,
    pub patch_xml: String,
}

impl SynthesizedFix {
    pub fn to_json_value(&self) -> SynthesizedFixJson {
        SynthesizedFixJson {
            mod_id: self.mod_id.clone(),
            file: self.rel_path.clone(),
            line: self.line,
            def_type: self.def_type.clone(),
            old_def_name: self.old_def_name.clone(),
            new_def_name: self.new_def_name.clone(),
            similarity: self.similarity,
            original_xpath: self.original_xpath.clone(),
            fixed_xpath: self.fixed_xpath.clone(),
            matched: self.matched,
            verified: self.verified,
            patch_xml: self.patch_xml.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnosis {
    pub prefix: String,
    pub matched: usize,
    pub failing_step: String,
    pub explanation: String,
    pub suggestions: Vec<String>,
}

impl Diagnosis {
    pub fn line(&self) -> String {
        let node_word = if self.matched == 1 { "node" } else { "nodes" };
        let head = if self.prefix.is_empty() {
            "(document root)"
        } else {
            &self.prefix
        };
        format!(
            "deepest match: {head} ({} {node_word}) - {}",
            self.matched, self.explanation
        )
    }
}

/// Split an XPath branch into `(separator, step)` pairs where separator is `""`, `"/"`, or `"//"`.
pub fn split_steps(expression: &str) -> Vec<(String, String)> {
    let mut steps: Vec<(String, String)> = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut current = String::new();
    let mut separator = String::new();
    let chars: Vec<char> = expression.chars().collect();
    let mut index = 0usize;

    while index < chars.len() {
        let ch = chars[index];
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            current.push(ch);
            index += 1;
            continue;
        }
        if ch == '[' || ch == '(' {
            depth += 1;
        } else if ch == ']' || ch == ')' {
            depth -= 1;
        }
        if ch == '/' && depth == 0 {
            let token = current.trim().to_string();
            if !token.is_empty() || !steps.is_empty() {
                steps.push((separator, token));
            }
            if index + 1 < chars.len() && chars[index + 1] == '/' {
                separator = "//".to_string();
                index += 2;
            } else {
                separator = "/".to_string();
                index += 1;
            }
            current.clear();
            continue;
        }
        current.push(ch);
        index += 1;
    }

    let token = current.trim().to_string();
    if !token.is_empty() {
        steps.push((separator, token));
    }
    steps
        .into_iter()
        .filter(|(_, step)| !step.is_empty())
        .collect()
}

fn render_steps(steps: &[(String, String)]) -> String {
    let mut out = String::new();
    for (index, (sep, step)) in steps.iter().enumerate() {
        if index == 0 {
            if sep.is_empty() || sep == "/" {
                out.push_str(step);
            } else {
                out.push_str(sep);
                out.push_str(step);
            }
        } else {
            out.push_str(sep);
            out.push_str(step);
        }
    }
    out
}

fn parse_predicate_eq(predicate: &str) -> Option<(String, char, String)> {
    let cap = predicate_re().captures(predicate)?;
    let key = cap[1].to_string();
    if let Some(m) = cap.get(2) {
        Some((key, '\'', m.as_str().to_string()))
    } else {
        cap.get(3).map(|m| (key, '"', m.as_str().to_string()))
    }
}

fn describe_step(step: &str) -> String {
    let Some(cap) = step_re().captures(step) else {
        return format!("no node matching {step}");
    };
    let name = &cap[1];
    let predicate = cap.get(2).map(|m| m.as_str());
    if name.starts_with('@') {
        return format!("no {name} attribute");
    }
    if let Some(pred) = predicate {
        if let Some((key, quote, value)) = parse_predicate_eq(pred) {
            let subject = if name == "*" { "any element" } else { name };
            return format!("no {subject} with {key}={quote}{value}{quote}");
        }
        let subject = if name == "*" { "element" } else { name };
        return format!("no {subject} matching [{pred}]");
    }
    if name == "*" {
        return "no child element".to_string();
    }
    format!("no <{name}> child")
}

fn step_parts(step: &str) -> (String, String, String) {
    let Some(cap) = step_re().captures(step) else {
        return (String::new(), String::new(), String::new());
    };
    let name = cap[1].to_string();
    let Some(pred) = cap.get(2).map(|m| m.as_str()) else {
        return (name, String::new(), String::new());
    };
    match parse_predicate_eq(pred) {
        Some((key, _, value)) => (name, key, value),
        None => (name, String::new(), String::new()),
    }
}

pub fn diagnose(expression: &str, ctx: &mut Context, database: &DefDatabase) -> Option<Diagnosis> {
    let branches = split_union(expression);
    let branch = branches.first()?.trim();
    let steps = split_steps(branch);
    if steps.is_empty() {
        return None;
    }

    let mut best_prefix: Vec<(String, String)> = Vec::new();
    let mut best_count = 0usize;
    let mut all_matched = true;

    for index in 0..steps.len() {
        let candidate = &steps[..=index];
        let rendered = render_steps(candidate);
        match ctx.select(&rendered) {
            Ok(matched) if !matched.is_empty() => {
                best_prefix = candidate.to_vec();
                best_count = matched.len();
            }
            _ => {
                all_matched = false;
                break;
            }
        }
    }

    if all_matched {
        return None;
    }

    let failing = &steps[best_prefix.len()];
    let mut explanation = describe_step(&failing.1);
    if best_prefix.len() <= 1 {
        explanation.push_str(" among active mods");
    } else if let Some((_, last_step)) = best_prefix.last() {
        explanation.push_str(&format!(" under {last_step}"));
    }

    Some(Diagnosis {
        prefix: render_steps(&best_prefix),
        matched: best_count,
        failing_step: failing.1.clone(),
        explanation,
        suggestions: suggest(&failing.1, database),
    })
}

fn suggest(step: &str, database: &DefDatabase) -> Vec<String> {
    let (name, key, value) = step_parts(step);
    if key != "defName" || value.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<String> = if !name.is_empty() && name != "*" {
        let found = database.def_names(&name);
        if found.is_empty() {
            let known = database.all_def_types();
            let refs: Vec<&str> = known.iter().map(String::as_str).collect();
            let close = get_close_matches(&name, &refs, 3, 0.75);
            return close
                .into_iter()
                .map(|other| format!("def type {other} exists"))
                .collect();
        }
        found
    } else {
        database.all_def_names()
    };

    let refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
    get_close_matches(&value, &refs, 3, 0.7)
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn rewrite_xpath_defname(
    xpath: &str,
    def_type: &str,
    old_def_name: &str,
    new_def_name: &str,
) -> Option<String> {
    let dt = regex::escape(def_type);
    let old = regex::escape(old_def_name);
    let single_re = Regex::new(&format!(r"(\b{dt}\s*\[\s*defName\s*=\s*'){old}('\s*\])")).ok()?;
    let double_re = Regex::new(&format!(r#"(\b{dt}\s*\[\s*defName\s*=\s*"){old}("\s*\])"#)).ok()?;

    let mut updated = single_re
        .replace_all(xpath, |caps: &regex::Captures| {
            format!("{}{new_def_name}{}", &caps[1], &caps[2])
        })
        .into_owned();
    updated = double_re
        .replace_all(&updated, |caps: &regex::Captures| {
            format!("{}{new_def_name}{}", &caps[1], &caps[2])
        })
        .into_owned();

    if updated == xpath {
        None
    } else {
        Some(updated)
    }
}

fn build_sequence_document(
    failing_op: &FailedOp,
    original_xpath: &str,
    def_type: &str,
    old_def_name: &str,
    new_def_name: &str,
) -> Option<(Document, NodeId, String)> {
    let (mut doc, seq_el) = Document::new_with_root("Operation");
    doc.set_attr(
        seq_el,
        "Class".to_string(),
        "PatchOperationSequence".to_string(),
    );
    let ops_el = doc.create_element("operations", Vec::new(), 0);
    doc.append_child(seq_el, ops_el);

    let fixed_el = doc.import_subtree(&failing_op.doc, failing_op.element);
    let fixed_xpath = if failing_op.is_make_gun_ce
        && doc.find_child(fixed_el, "xpath").is_none()
        && doc.find_child(fixed_el, "defName").is_some()
    {
        let defname_el = doc.find_child(fixed_el, "defName")?;
        doc.set_element_text(defname_el, new_def_name.to_string());
        rewrite_xpath_defname(original_xpath, def_type, old_def_name, new_def_name)
            .unwrap_or_else(|| format!("Defs/{def_type}[defName=\"{new_def_name}\"]"))
    } else {
        let xpath_el = doc.find_child(fixed_el, "xpath")?;
        let fx = rewrite_xpath_defname(original_xpath, def_type, old_def_name, new_def_name)?;
        doc.set_element_text(xpath_el, fx.clone());
        fx
    };

    doc.set_tag(fixed_el, "li".to_string());
    doc.append_child(ops_el, fixed_el);
    Some((doc, seq_el, fixed_xpath))
}

fn verify_sequence_fix(
    seq_doc: &Document,
    seq_el: NodeId,
    failing_op: &FailedOp,
    ctx: &Context,
) -> Option<usize> {
    let mut sandbox_ctx = Context::new(
        ctx.doc.clone(),
        ctx.root,
        ctx.active_ids.clone(),
        ctx.active_names.clone(),
    );
    let seq_arc = Arc::new(seq_doc.clone());
    let mut seq_op = parse_operation(seq_arc, seq_el, &failing_op.path, &failing_op.rel_path, &[]);
    let seq_outcome = seq_op.apply(&mut sandbox_ctx);
    if !(seq_outcome.effective_ok && seq_outcome.worker_ok) {
        return None;
    }
    let OpKind::Sequence { children } = &seq_op.kind else {
        return None;
    };
    let child_outcome = children.first()?.last_outcome.as_ref()?;
    let matched = child_outcome.matched?;
    if !child_outcome.effective_ok || !child_outcome.worker_ok || matched == 0 {
        return None;
    }
    Some(matched)
}

type RenameItem<'a> = (usize, &'a Finding, &'a FailedOp, String, String);

pub fn synthesize_rename_fixes(
    candidates: &[(usize, &Finding, &FailedOp)],
    ctx: &Context,
    database: &DefDatabase,
    min_similarity: f64,
    min_margin: f64,
) -> Vec<(usize, SynthesizedFix)> {
    // Preserve insertion order of def_types via Vec + index map.
    let mut def_type_order: Vec<String> = Vec::new();
    let mut by_def_type: HashMap<String, Vec<RenameItem<'_>>> = HashMap::new();

    for &(finding_idx, finding, failing_op) in candidates {
        if finding.kind != "no-match"
            || finding.xpath.is_empty()
            || !finding.suppressed_by.is_empty()
        {
            continue;
        }
        let Some(ref diag) = finding.diagnosis else {
            continue;
        };
        let (def_type, key, missing_def) = step_parts(&diag.failing_step);
        if key != "defName" || missing_def.is_empty() || def_type.is_empty() || def_type == "*" {
            continue;
        }
        let existing = database.def_names(&def_type);
        if existing.is_empty() || existing.iter().any(|e| e == &missing_def) {
            continue;
        }
        let mod_key = normalise_package_id(&finding.mod_id);
        if !by_def_type.contains_key(&def_type) {
            def_type_order.push(def_type.clone());
        }
        by_def_type.entry(def_type).or_default().push((
            finding_idx,
            finding,
            failing_op,
            mod_key,
            missing_def,
        ));
    }

    let mut verified_fixes: Vec<(usize, SynthesizedFix)> = Vec::new();

    for def_type in def_type_order {
        let items = &by_def_type[&def_type];
        let existing = database.def_names(&def_type);
        let existing_set: HashSet<&str> = existing.iter().map(String::as_str).collect();

        let mut claimants: HashMap<String, HashSet<String>> = HashMap::new();
        let mut provisional: BTreeMap<(String, String), (String, f64)> = BTreeMap::new();

        let unique_keys: BTreeSet<(String, String)> = items
            .iter()
            .map(|(_, _, _, mk, md)| (mk.clone(), md.clone()))
            .collect();

        for (mod_key, missing_def) in unique_keys {
            let empty_set = HashSet::new();
            let matched_by_mod = ctx.matched_defs_by_mod.get(&mod_key).unwrap_or(&empty_set);
            let already_matched: Vec<&str> = matched_by_mod
                .iter()
                .map(String::as_str)
                .filter(|name| existing_set.contains(name))
                .collect();
            let unmatched_pool: Vec<&str> = existing
                .iter()
                .map(String::as_str)
                .filter(|name| !matched_by_mod.contains(*name))
                .collect();
            if unmatched_pool.is_empty() {
                continue;
            }

            let mut ranked: Vec<(f64, &str)> = unmatched_pool
                .iter()
                .map(|&cand| (sequence_ratio(&missing_def, cand), cand))
                .collect();
            ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));

            let (best_score, best_name) = ranked[0];
            if best_score < min_similarity {
                continue;
            }

            claimants
                .entry(best_name.to_string())
                .or_default()
                .insert(missing_def.clone());

            if ranked.len() > 1 && (best_score - ranked[1].0) < min_margin {
                continue;
            }

            if !already_matched.is_empty() {
                let best_matched_score = already_matched
                    .iter()
                    .map(|&m| sequence_ratio(&missing_def, m))
                    .fold(f64::NEG_INFINITY, f64::max);
                if best_matched_score >= best_score {
                    continue;
                }
            }

            provisional.insert((mod_key, missing_def), (best_name.to_string(), best_score));
        }

        let bijective: HashMap<(String, String), (String, f64)> = provisional
            .into_iter()
            .filter(|(_, (target, _))| {
                claimants
                    .get(target)
                    .is_some_and(|claim_set| claim_set.len() == 1)
            })
            .collect();

        for &(finding_idx, finding, failing_op, ref mod_key, ref missing_def) in items {
            let Some((target_def, similarity)) =
                bijective.get(&(mod_key.clone(), missing_def.clone()))
            else {
                continue;
            };
            let Some((seq_doc, seq_el, fixed_xpath)) = build_sequence_document(
                failing_op,
                &finding.xpath,
                &def_type,
                missing_def,
                target_def,
            ) else {
                continue;
            };
            let Some(matched) = verify_sequence_fix(&seq_doc, seq_el, failing_op, ctx) else {
                continue;
            };

            let patch_xml = seq_doc.to_pretty_xml(seq_el, false);
            let rounded_sim = (similarity * 10000.0).round() / 10000.0;
            verified_fixes.push((
                finding_idx,
                SynthesizedFix {
                    mod_id: finding.mod_id.clone(),
                    rel_path: finding.rel_path.clone(),
                    line: finding.line,
                    def_type: def_type.clone(),
                    old_def_name: missing_def.clone(),
                    new_def_name: target_def.clone(),
                    similarity: rounded_sim,
                    original_xpath: finding.xpath.clone(),
                    fixed_xpath,
                    matched,
                    verified: true,
                    patch_xml,
                },
            ));
        }
    }

    verified_fixes
}

#[derive(Serialize)]
struct FixesFileJson {
    schema_version: u32,
    fixes: Vec<SynthesizedFixJson>,
}

pub fn write_synthesized_fixes(
    path: &Path,
    fixes: &[SynthesizedFix],
) -> Result<usize, RimpatchError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                RimpatchError::new(format!(
                    "could not write synthesized fixes {}: {err}",
                    path.display()
                ))
            })?;
        }
    }

    let is_json = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    if is_json {
        let payload = FixesFileJson {
            schema_version: 1,
            fixes: fixes.iter().map(SynthesizedFix::to_json_value).collect(),
        };
        let rendered = serde_json::to_string_pretty(&payload)
            .map_err(|err| RimpatchError::new(format!("could not serialize fixes: {err}")))?;
        fs::write(path, format!("{rendered}\n")).map_err(|err| {
            RimpatchError::new(format!(
                "could not write synthesized fixes {}: {err}",
                path.display()
            ))
        })?;
    } else {
        let (mut doc, root) = Document::new_with_root("Patch");
        for fix in fixes {
            let comment = doc.create_comment(format!(
                " {} {}:{} ({}: {} -> {}) ",
                fix.mod_id,
                fix.rel_path,
                fix.line,
                fix.def_type,
                fix.old_def_name,
                fix.new_def_name
            ));
            doc.append_child(root, comment);
            if let Ok(parsed) = Document::parse_str(&fix.patch_xml) {
                if let Some(op_root) = parsed.root_element() {
                    let imported = doc.import_subtree(&parsed, op_root);
                    doc.append_child(root, imported);
                }
            }
        }
        let xml = doc.to_pretty_xml(root, true);
        fs::write(path, xml.as_bytes()).map_err(|err| {
            RimpatchError::new(format!(
                "could not write synthesized fixes {}: {err}",
                path.display()
            ))
        })?;
    }
    Ok(fixes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_split_ignores_slashes_inside_predicates() {
        let steps = split_steps(r#"/Defs/ThingDef[defName="a/b"]/statBases"#);
        let names: Vec<&str> = steps.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(
            names,
            vec!["Defs", r#"ThingDef[defName="a/b"]"#, "statBases"]
        );
    }
}
