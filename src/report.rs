use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::env;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::baseline;
use crate::diagnose::SynthesizedFixJson;
use crate::engine::{Finding, Report};
use crate::xmlutil::display_path;

pub const FORMATS: &[&str] = &["text", "json", "github", "sarif"];
pub const SKIPPED_SHOWN: usize = 5;
const SARIF_SCHEMA: &str = "https://json.schemastore.org/sarif-2.1.0.json";
const INFORMATION_URI: &str = "https://github.com/Booyaka101/rimpatch";

const SARIF_ERROR_RULES: &[(&str, &str, &str)] = &[
    (
        "no-match",
        "NoMatch",
        "PatchOperation XPath matched zero nodes.",
    ),
    (
        "bad-xpath",
        "BadXpath",
        "PatchOperation XPath failed to parse.",
    ),
    (
        "bad-operation",
        "BadOperation",
        "PatchOperation is missing required fields or attributes.",
    ),
    (
        "unknown-operation",
        "UnknownOperation",
        "Unrecognized built-in PatchOperation class name.",
    ),
    (
        "parse-error",
        "ParseError",
        "XML file could not be read or parsed.",
    ),
];

const SARIF_WARNING_RULES: &[(&str, &str, &str)] = &[
    (
        "duplicate-defname",
        "DuplicateDefName",
        "Multiple active mods define the same defName.",
    ),
    (
        "patch-root",
        "PatchRoot",
        "Patch XML root element is not <Patch>.",
    ),
    (
        "dead-operation",
        "DeadOperation",
        "PatchOperation has no effect (for example an empty sequence).",
    ),
    (
        "mod-metadata",
        "ModMetadata",
        "Mod About.xml or LoadFolders.xml metadata could not be read cleanly.",
    ),
    (
        "missing-dependency",
        "MissingDependency",
        "Mod has unresolved patches while a declared modDependency is not loaded.",
    ),
];

pub fn render(
    report: &Report,
    fmt: &str,
    show_warnings: bool,
    color: bool,
    show_hint: bool,
) -> String {
    match fmt {
        "json" => render_json(report, show_warnings),
        "github" => render_github(report, show_warnings, show_hint),
        "sarif" => render_sarif(report, show_warnings),
        _ => render_text(report, show_warnings, color, show_hint),
    }
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("{count} {word}")
    } else {
        format!("{count} {word}s")
    }
}

fn skipped_line(skipped: &[(String, usize)]) -> String {
    let mut shown = skipped
        .iter()
        .take(SKIPPED_SHOWN)
        .map(|(name, line)| format!("{name} (line {line})"))
        .collect::<Vec<_>>()
        .join(", ");
    if skipped.len() > SKIPPED_SHOWN {
        shown.push_str(&format!(", and {} more", skipped.len() - SKIPPED_SHOWN));
    }
    format!("skipped as a result: {shown}")
}

fn render_text(report: &Report, show_warnings: bool, color: bool, show_hint: bool) -> String {
    let bold = if color { "\x1b[1m" } else { "" };
    let red = if color { "\x1b[31m" } else { "" };
    let yellow = if color { "\x1b[33m" } else { "" };
    let dim = if color { "\x1b[2m" } else { "" };
    let off = if color { "\x1b[0m" } else { "" };

    let mut lines: Vec<String> = Vec::new();
    for finding in &report.findings {
        lines.push(format!(
            "{bold}{}:{}{off}  {red}{}{off}  {}",
            finding.rel_path, finding.line, finding.op_class, finding.message
        ));
        if !finding.xpath.is_empty() {
            lines.push(format!("  xpath: {}", finding.xpath));
        }
        if let Some(ref diag) = finding.diagnosis {
            lines.push(format!("  {}", diag.line()));
            if !diag.suggestions.is_empty() {
                lines.push(format!("  did you mean: {}", diag.suggestions.join(", ")));
            }
        }
        if !finding.chain.is_empty() {
            lines.push(format!("  in: {}", finding.chain));
        }
        if !finding.skipped.is_empty() {
            lines.push(format!("  {}", skipped_line(&finding.skipped)));
        }
        if !finding.suppressed_by.is_empty() {
            lines.push(format!(
                "  {dim}suppressed by {}, shown by --strict{off}",
                finding.suppressed_by
            ));
        }
        lines.push(format!("  mod: {}", finding.mod_id));
        lines.push(String::new());
    }

    if show_warnings && !report.warnings.is_empty() {
        for warning in &report.warnings {
            lines.push(format!(
                "{yellow}warning{off} {}:{}  {}",
                warning.rel_path, warning.line, warning.message
            ));
            for related in &warning.related {
                if !related.is_empty() {
                    lines.push(format!("  also: {related}"));
                }
            }
            lines.push(format!("  mod: {}", warning.mod_id));
            lines.push(String::new());
        }
    }

    lines.push(summary(report, show_warnings, show_hint));
    lines.join("\n")
}

fn summary(report: &Report, show_warnings: bool, show_hint: bool) -> String {
    let checked = plural(report.operations_checked, "operation");
    let mut out = if report.findings.is_empty() {
        format!("0 findings ({checked} checked)")
    } else {
        format!(
            "{} in {} ({checked} checked, {:.1}s)",
            plural(report.findings.len(), "finding"),
            plural(report.files_with_findings(), "file"),
            report.elapsed
        )
    };

    let mut extras = Vec::new();
    if show_warnings && !report.warnings.is_empty() {
        extras.push(plural(report.warnings.len(), "warning"));
    }
    if !report.unknown_classes.is_empty() {
        let total: usize = report.unknown_classes.values().sum();
        extras.push(format!(
            "{} from mod assemblies not evaluated",
            plural(total, "operation")
        ));
    }
    if !report.baselined.is_empty() {
        extras.push(format!(
            "{} accepted by the baseline",
            report.baselined.len()
        ));
    }
    if report.stale_baseline > 0 {
        let noun = if report.stale_baseline == 1 {
            "baseline entry"
        } else {
            "baseline entries"
        };
        extras.push(format!("{} {noun} no longer needed", report.stale_baseline));
    }
    if !report.missing_mods.is_empty() {
        extras.push(format!(
            "{} not found on disk",
            plural(report.missing_mods.len(), "active mod")
        ));
    }
    if !extras.is_empty() {
        out.push_str(", ");
        out.push_str(&extras.join(", "));
    }
    if show_hint {
        out.push_str(&hint(report));
    }
    out
}

fn hint(report: &Report) -> String {
    let unresolved: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|f| f.kind == "no-match")
        .collect();
    if unresolved.is_empty() {
        return String::new();
    }
    if !report.vanilla_loaded {
        return "\n\nNo vanilla defs were loaded, so every patch targeting Core reports as unresolved.\nPass --game <RimWorld install>, or --no-game to silence this.".to_string();
    }
    let starved_set: HashSet<&str> = report.starved_mods.iter().map(String::as_str).collect();
    let starved: Vec<&str> = unresolved
        .iter()
        .map(|f| f.mod_id.as_str())
        .filter(|m| starved_set.contains(m))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if starved.is_empty() {
        return String::new();
    }
    let starved_active: HashSet<&str> = starved.iter().copied().collect();
    let affected = unresolved
        .iter()
        .filter(|f| starved_active.contains(f.mod_id.as_str()))
        .count();
    let head = starved
        .iter()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    let ellipsis = if starved.len() > 3 { "..." } else { "" };
    format!(
        "\n\n{} come from {head}{ellipsis}, which declare a dependency that is not loaded.\nAdd the dependency, or exclude the mod, before treating those as real.",
        plural(affected, "finding")
    )
}

fn escape_github(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn finding_detail_parts(finding: &Finding) -> Vec<String> {
    let mut parts = vec![finding.message.clone()];
    if !finding.xpath.is_empty() {
        parts.push(format!("xpath: {}", finding.xpath));
    }
    if let Some(ref diag) = finding.diagnosis {
        parts.push(diag.line());
        if !diag.suggestions.is_empty() {
            parts.push(format!("did you mean: {}", diag.suggestions.join(", ")));
        }
    }
    if !finding.skipped.is_empty() {
        parts.push(skipped_line(&finding.skipped));
    }
    parts.push(format!("mod: {}", finding.mod_id));
    parts
}

fn annotation(finding: &Finding, level: &str, cwd: &Path) -> String {
    let body = escape_github(&finding_detail_parts(finding).join("\n"));
    let line = finding.line.max(1);
    format!(
        "::{level} file={},line={line},title={}::{body}",
        display_path(&finding.path, cwd),
        finding.op_class
    )
}

fn render_github(report: &Report, show_warnings: bool, show_hint: bool) -> String {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut lines: Vec<String> = report
        .findings
        .iter()
        .map(|f| annotation(f, "error", &cwd))
        .collect();
    if show_warnings {
        lines.extend(
            report
                .warnings
                .iter()
                .map(|w| annotation(w, "warning", &cwd)),
        );
    }
    lines.push(summary(report, show_warnings, show_hint));
    lines.join("\n")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosisJson {
    deepest_match: String,
    matched: usize,
    failing_step: String,
    explanation: String,
    suggestions: Vec<String>,
}

#[derive(Serialize)]
struct SkippedJson {
    #[serde(rename = "class")]
    op_class: String,
    line: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FindingJson {
    kind: String,
    severity: String,
    file: String,
    absolute_path: String,
    line: usize,
    #[serde(rename = "mod")]
    mod_id: String,
    #[serde(rename = "class")]
    op_class: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    xpath: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnosis: Option<DiagnosisJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    synthesized_fix: Option<SynthesizedFixJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<Vec<SkippedJson>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suppressed_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    related: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryJson {
    findings: usize,
    files_with_findings: usize,
    operations_checked: usize,
    operations_evaluated: usize,
    patch_files: usize,
    def_files: usize,
    defs_loaded: usize,
    nodes_gated_by_may_require: usize,
    elapsed_seconds: f64,
    mods: Vec<String>,
    baselined: usize,
    stale_baseline_entries: usize,
    missing_mods: Vec<String>,
    starved_mods: Vec<String>,
    vanilla_loaded: bool,
    unevaluated_classes: BTreeMap<String, usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportJson {
    findings: Vec<FindingJson>,
    warnings: Vec<FindingJson>,
    synthesized_fixes: Vec<SynthesizedFixJson>,
    summary: SummaryJson,
}

fn finding_to_json(finding: &Finding) -> FindingJson {
    let related: Vec<String> = finding
        .related
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    FindingJson {
        kind: finding.kind.clone(),
        severity: finding.severity.clone(),
        file: finding.rel_path.clone(),
        absolute_path: finding.path.to_string_lossy().to_string(),
        line: finding.line,
        mod_id: finding.mod_id.clone(),
        op_class: finding.op_class.clone(),
        message: finding.message.clone(),
        xpath: (!finding.xpath.is_empty()).then(|| finding.xpath.clone()),
        chain: (!finding.chain.is_empty()).then(|| finding.chain.clone()),
        diagnosis: finding.diagnosis.as_ref().map(|d| DiagnosisJson {
            deepest_match: d.prefix.clone(),
            matched: d.matched,
            failing_step: d.failing_step.clone(),
            explanation: d.explanation.clone(),
            suggestions: d.suggestions.clone(),
        }),
        synthesized_fix: finding.suggested_fix.as_ref().map(|f| f.to_json_value()),
        skipped: (!finding.skipped.is_empty()).then(|| {
            finding
                .skipped
                .iter()
                .map(|(name, line)| SkippedJson {
                    op_class: name.clone(),
                    line: *line,
                })
                .collect()
        }),
        suppressed_by: (!finding.suppressed_by.is_empty()).then(|| finding.suppressed_by.clone()),
        related: (!related.is_empty()).then_some(related),
    }
}

fn render_json(report: &Report, show_warnings: bool) -> String {
    let payload = ReportJson {
        findings: report.findings.iter().map(finding_to_json).collect(),
        warnings: if show_warnings {
            report.warnings.iter().map(finding_to_json).collect()
        } else {
            Vec::new()
        },
        synthesized_fixes: report
            .synthesized_fixes
            .iter()
            .map(|f| f.to_json_value())
            .collect(),
        summary: SummaryJson {
            findings: report.findings.len(),
            files_with_findings: report.files_with_findings(),
            operations_checked: report.operations_checked,
            operations_evaluated: report.operations_evaluated,
            patch_files: report.patch_files,
            def_files: report.def_files,
            defs_loaded: report.defs_loaded,
            nodes_gated_by_may_require: report.gated_nodes,
            elapsed_seconds: (report.elapsed * 1000.0).round() / 1000.0,
            mods: report.mods.clone(),
            baselined: report.baselined.len(),
            stale_baseline_entries: report.stale_baseline,
            missing_mods: report.missing_mods.clone(),
            starved_mods: report.starved_mods.clone(),
            vanilla_loaded: report.vanilla_loaded,
            unevaluated_classes: report.unknown_classes.clone(),
        },
    };
    serde_json::to_string_pretty(&payload).expect("valid JSON report")
}

#[derive(Serialize)]
struct SarifText {
    text: String,
}

#[derive(Serialize)]
struct SarifDefaultConfig {
    level: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRule {
    id: String,
    name: String,
    short_description: SarifText,
    default_configuration: SarifDefaultConfig,
}

#[derive(Serialize)]
struct SarifArtifactLocation {
    uri: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRegion {
    start_line: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPhysicalLocation {
    artifact_location: SarifArtifactLocation,
    region: SarifRegion,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLocation {
    physical_location: SarifPhysicalLocation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPartialFingerprints {
    primary_location_line_hash: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResultProperties {
    #[serde(rename = "mod")]
    mod_id: String,
    op_class: String,
    xpath: String,
    chain: String,
    skipped_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResult {
    rule_id: String,
    level: &'static str,
    message: SarifText,
    locations: Vec<SarifLocation>,
    partial_fingerprints: SarifPartialFingerprints,
    properties: SarifResultProperties,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifDriver {
    name: &'static str,
    version: &'static str,
    information_uri: &'static str,
    rules: Vec<SarifRule>,
}

#[derive(Serialize)]
struct SarifTool {
    driver: SarifDriver,
}

#[derive(Serialize)]
struct SarifRun {
    tool: SarifTool,
    results: Vec<SarifResult>,
}

#[derive(Serialize)]
struct SarifReport {
    #[serde(rename = "$schema")]
    schema: &'static str,
    version: &'static str,
    runs: Vec<SarifRun>,
}

fn fnv1a_64_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn sarif_artifact_uri(finding: &Finding, cwd: &Path) -> String {
    let raw = if finding.path.strip_prefix(cwd).is_ok() {
        display_path(&finding.path, cwd)
    } else if !finding.rel_path.is_empty() {
        finding.rel_path.replace('\\', "/")
    } else {
        display_path(&finding.path, cwd)
    };
    let mut uri = raw.as_str();
    while let Some(stripped) = uri.strip_prefix("./") {
        uri = stripped;
    }
    uri.to_string()
}

fn sarif_message(finding: &Finding) -> String {
    let details = finding_detail_parts(finding).join("\n");
    if finding.op_class.is_empty() {
        details
    } else {
        format!("{}: {details}", finding.op_class)
    }
}

fn push_sarif_rule(
    rules: &mut Vec<SarifRule>,
    seen: &mut HashSet<String>,
    id: &str,
    name: &str,
    description: &str,
    level: &'static str,
) {
    if seen.insert(id.to_string()) {
        rules.push(SarifRule {
            id: id.to_string(),
            name: name.to_string(),
            short_description: SarifText {
                text: description.to_string(),
            },
            default_configuration: SarifDefaultConfig { level },
        });
    }
}

fn finding_to_sarif(finding: &Finding, level: &'static str, cwd: &Path) -> SarifResult {
    SarifResult {
        rule_id: finding.kind.clone(),
        level,
        message: SarifText {
            text: sarif_message(finding),
        },
        locations: vec![SarifLocation {
            physical_location: SarifPhysicalLocation {
                artifact_location: SarifArtifactLocation {
                    uri: sarif_artifact_uri(finding, cwd),
                },
                region: SarifRegion {
                    start_line: finding.line.max(1),
                },
            },
        }],
        partial_fingerprints: SarifPartialFingerprints {
            primary_location_line_hash: fnv1a_64_hex(&baseline::fingerprint(finding)),
        },
        properties: SarifResultProperties {
            mod_id: finding.mod_id.clone(),
            op_class: finding.op_class.clone(),
            xpath: finding.xpath.clone(),
            chain: finding.chain.clone(),
            skipped_count: finding.skipped.len(),
        },
    }
}

pub fn render_sarif(report: &Report, show_warnings: bool) -> String {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut rules = Vec::new();
    let mut seen_rules = HashSet::new();
    for &(id, name, desc) in SARIF_ERROR_RULES {
        push_sarif_rule(&mut rules, &mut seen_rules, id, name, desc, "error");
    }
    if show_warnings {
        for &(id, name, desc) in SARIF_WARNING_RULES {
            push_sarif_rule(&mut rules, &mut seen_rules, id, name, desc, "warning");
        }
    }

    let mut results = Vec::new();
    let mut append = |items: &[Finding], level: &'static str| {
        for finding in items {
            if !seen_rules.contains(&finding.kind) {
                let desc = format!("rimpatch {} finding.", finding.kind);
                push_sarif_rule(
                    &mut rules,
                    &mut seen_rules,
                    &finding.kind,
                    &finding.kind,
                    &desc,
                    level,
                );
            }
            results.push(finding_to_sarif(finding, level, &cwd));
        }
    };
    append(&report.findings, "error");
    if show_warnings {
        append(&report.warnings, "warning");
    }

    let payload = SarifReport {
        schema: SARIF_SCHEMA,
        version: "2.1.0",
        runs: vec![SarifRun {
            tool: SarifTool {
                driver: SarifDriver {
                    name: "rimpatch",
                    version: env!("CARGO_PKG_VERSION"),
                    information_uri: INFORMATION_URI,
                    rules,
                },
            },
            results,
        }],
    };
    serde_json::to_string_pretty(&payload).expect("valid SARIF report")
}

pub fn wants_color(fmt: &str, stream_isatty: bool) -> bool {
    if fmt != "text" || !stream_isatty {
        return false;
    }
    if env::var("NO_COLOR").is_ok_and(|v| !v.is_empty()) {
        return false;
    }
    true
}
