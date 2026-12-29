use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use regex::Regex;

use crate::xml_dom::{Document, NodeId};
use crate::xpath::{self, BadXPath, CompiledXPath, XPathItem};

fn xpath_defname_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"\bdefName\s*=\s*(?:'([^']+)'|"([^"]+)")"#).expect("valid defName regex")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Success {
    Normal,
    Always,
    Invert,
    Never,
}

impl Success {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "always" => Self::Always,
            "invert" => Self::Invert,
            "never" => Self::Never,
            _ => Self::Normal,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Always => "Always",
            Self::Invert => "Invert",
            Self::Never => "Never",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FailedOp {
    pub class_name: String,
    pub path: PathBuf,
    pub rel_path: String,
    pub line: usize,
    pub xpath: String,
    pub chain: Vec<String>,
    pub doc: Arc<Document>,
    pub element: NodeId,
    pub is_make_gun_ce: bool,
    pub reason: String,
    pub error_kind: Option<String>,
}

impl FailedOp {
    pub fn from_op(op: &Operation, reason: String, error_kind: Option<String>) -> Self {
        Self {
            class_name: op.class_name.clone(),
            path: op.path.clone(),
            rel_path: op.rel_path.clone(),
            line: op.line,
            xpath: op.xpath.clone(),
            chain: op.chain.clone(),
            doc: Arc::clone(&op.doc),
            element: op.element,
            is_make_gun_ce: matches!(op.kind, OpKind::MakeGunCECompatible { .. }),
            reason,
            error_kind,
        }
    }

    pub fn chain_display(&self) -> String {
        if self.chain.len() > 1 {
            self.chain.join(" > ")
        } else {
            String::new()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub worker_ok: bool,
    pub effective_ok: bool,
    pub matched: Option<usize>,
    pub reason: String,
    pub error_kind: Option<String>,
    pub failing: Option<Box<FailedOp>>,
    pub skipped: Vec<(String, usize)>,
    pub evaluated: usize,
}

impl Outcome {
    pub fn ok(matched: Option<usize>) -> Self {
        Self {
            worker_ok: true,
            effective_ok: true,
            matched,
            reason: String::new(),
            error_kind: None,
            failing: None,
            skipped: Vec::new(),
            evaluated: 1,
        }
    }

    pub fn no_match() -> Self {
        Self {
            worker_ok: false,
            effective_ok: false,
            matched: Some(0),
            reason: "matched 0 nodes".to_string(),
            error_kind: None,
            failing: None,
            skipped: Vec::new(),
            evaluated: 1,
        }
    }
}

pub struct Context {
    pub doc: Document,
    pub root: NodeId,
    pub active_ids: HashSet<String>,
    pub active_names: HashSet<String>,
    cache: HashMap<String, CompiledXPath>,
    pub evaluated: usize,
    pub current_mod: String,
    pub def_patchers: HashMap<String, HashSet<String>>,
    pub matched_defs_by_mod: HashMap<String, HashSet<String>>,
}

impl Context {
    pub fn new(
        doc: Document,
        root: NodeId,
        active_ids: HashSet<String>,
        active_names: HashSet<String>,
    ) -> Self {
        Self {
            doc,
            root,
            active_ids,
            active_names,
            cache: HashMap::new(),
            evaluated: 0,
            current_mod: String::new(),
            def_patchers: HashMap::new(),
            matched_defs_by_mod: HashMap::new(),
        }
    }

    pub fn select(&mut self, expression: &str) -> Result<Vec<XPathItem>, BadXPath> {
        if !self.cache.contains_key(expression) {
            let compiled = xpath::compile(expression)?;
            self.cache.insert(expression.to_string(), compiled);
        }
        let expr = &self.cache[expression];
        xpath::evaluate(&self.doc, expr, expression)
    }

    pub fn record_def_name(&mut self, def_name: &str, matched: bool) {
        if self.current_mod.is_empty() || def_name.is_empty() {
            return;
        }
        self.def_patchers
            .entry(def_name.to_string())
            .or_default()
            .insert(self.current_mod.clone());
        if matched {
            self.matched_defs_by_mod
                .entry(self.current_mod.clone())
                .or_default()
                .insert(def_name.to_string());
        }
    }

    pub fn record_matched_nodes(&mut self, nodes: &[XPathItem]) {
        if self.current_mod.is_empty() || nodes.is_empty() {
            return;
        }
        let mut matched_names = Vec::new();
        for item in nodes {
            let Some(mut current) = item.as_element(&self.doc) else {
                continue;
            };
            while let Some(parent) = self.doc.parent(current) {
                if parent == self.root {
                    let def_name = self.doc.text_of(self.doc.find_child(current, "defName"));
                    if !def_name.is_empty() {
                        matched_names.push(def_name);
                    }
                    break;
                }
                current = parent;
            }
        }
        for name in matched_names {
            self.record_def_name(&name, true);
        }
    }

    pub fn record_xpath_def_names(&mut self, expression: &str) {
        if self.current_mod.is_empty() || expression.is_empty() {
            return;
        }
        let re = xpath_defname_re();
        let names: Vec<String> = re
            .captures_iter(expression)
            .filter_map(|cap| {
                let raw = cap.get(1).or_else(|| cap.get(2))?.as_str().trim();
                (!raw.is_empty()).then(|| raw.to_string())
            })
            .collect();
        for name in names {
            self.record_def_name(&name, false);
        }
    }

    pub fn record_patch_target(&mut self, expression: &str, nodes: &[XPathItem]) {
        self.record_xpath_def_names(expression);
        self.record_matched_nodes(nodes);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpFactory {
    Add,
    Insert,
    Remove,
    Replace,
    AddOrReplace,
    AttributeAdd,
    AttributeSet,
    AttributeRemove,
    AddModExtension,
    SetName,
    MakeGunCECompatible,
    Test,
    Sequence,
    Conditional,
    FindMod,
    FindModAll,
    PatchedBy,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameworkOperationSpec {
    pub class_name: &'static str,
    pub framework: &'static str,
    pub summary: &'static str,
    pub factory: OpFactory,
}

pub const BUILTIN_NAMES: &[(&str, OpFactory)] = &[
    ("PatchOperationAdd", OpFactory::Add),
    ("PatchOperationInsert", OpFactory::Insert),
    ("PatchOperationRemove", OpFactory::Remove),
    ("PatchOperationReplace", OpFactory::Replace),
    ("PatchOperationAttributeAdd", OpFactory::AttributeAdd),
    ("PatchOperationAttributeSet", OpFactory::AttributeSet),
    ("PatchOperationAttributeRemove", OpFactory::AttributeRemove),
    ("PatchOperationAddModExtension", OpFactory::AddModExtension),
    ("PatchOperationSetName", OpFactory::SetName),
    ("PatchOperationSequence", OpFactory::Sequence),
    ("PatchOperationTest", OpFactory::Test),
    ("PatchOperationConditional", OpFactory::Conditional),
    ("PatchOperationFindMod", OpFactory::FindMod),
];

pub const FRAMEWORK_SPECS: &[FrameworkOperationSpec] = &[
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationMakeGunCECompatible",
        framework: "Combat Extended",
        summary: "Validates target ThingDef (<defName> or <xpath>) and upserts CE weapon stats/verbs/comps",
        factory: OpFactory::MakeGunCECompatible,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationAddModExtension",
        framework: "Combat Extended",
        summary: "Appends modExtensions children at xpath, creating <modExtensions> when absent",
        factory: OpFactory::AddModExtension,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationFindMod",
        framework: "Combat Extended",
        summary: "Branches to <match> when any listed mod is active, else <nomatch>",
        factory: OpFactory::FindMod,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationPatchedBy",
        framework: "Combat Extended",
        summary: "Records mod compatibility marker or branches on <modName>/<mods> presence",
        factory: OpFactory::PatchedBy,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationAddOrReplace",
        framework: "Combat Extended",
        summary: "Upserts child elements at xpath by replacing matching tags or appending",
        factory: OpFactory::AddOrReplace,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationAdd",
        framework: "Combat Extended",
        summary: "Adds child elements at xpath",
        factory: OpFactory::Add,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationReplace",
        framework: "Combat Extended",
        summary: "Replaces matched nodes at xpath",
        factory: OpFactory::Replace,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationRemove",
        framework: "Combat Extended",
        summary: "Removes matched nodes at xpath",
        factory: OpFactory::Remove,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationConditional",
        framework: "Combat Extended",
        summary: "Branches to <match> when xpath selects nodes, else <nomatch>",
        factory: OpFactory::Conditional,
    },
    FrameworkOperationSpec {
        class_name: "CombatExtended.PatchOperationSequence",
        framework: "Combat Extended",
        summary: "Runs child operations in order and aborts on first failure",
        factory: OpFactory::Sequence,
    },
    FrameworkOperationSpec {
        class_name: "PatchOperationAddOrReplace",
        framework: "Community",
        summary: "Upserts child elements at xpath by replacing matching tags or appending",
        factory: OpFactory::AddOrReplace,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationAddOrReplace",
        framework: "Vanilla Expanded Framework",
        summary: "Upserts child elements at xpath by replacing matching tags or appending",
        factory: OpFactory::AddOrReplace,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationAddOrReplace",
        framework: "Vanilla Expanded Framework",
        summary: "Upserts child elements at xpath by replacing matching tags or appending",
        factory: OpFactory::AddOrReplace,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationFindMod",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when any listed mod is active, else <nomatch>",
        factory: OpFactory::FindMod,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationFindMod",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when any listed mod is active, else <nomatch>",
        factory: OpFactory::FindMod,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationFindModByID",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when any listed packageId is active, else <nomatch>",
        factory: OpFactory::FindMod,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationFindModByID",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when any listed packageId is active, else <nomatch>",
        factory: OpFactory::FindMod,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationFindModAll",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when all listed mods are active, else <nomatch>",
        factory: OpFactory::FindModAll,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationFindModAll",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when all listed mods are active, else <nomatch>",
        factory: OpFactory::FindModAll,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationAddModExtension",
        framework: "Vanilla Expanded Framework",
        summary: "Appends modExtensions children at xpath, creating <modExtensions> when absent",
        factory: OpFactory::AddModExtension,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationAddModExtension",
        framework: "Vanilla Expanded Framework",
        summary: "Appends modExtensions children at xpath, creating <modExtensions> when absent",
        factory: OpFactory::AddModExtension,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationAdd",
        framework: "Vanilla Expanded Framework",
        summary: "Adds child elements at xpath",
        factory: OpFactory::Add,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationAdd",
        framework: "Vanilla Expanded Framework",
        summary: "Adds child elements at xpath",
        factory: OpFactory::Add,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationReplace",
        framework: "Vanilla Expanded Framework",
        summary: "Replaces matched nodes at xpath",
        factory: OpFactory::Replace,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationReplace",
        framework: "Vanilla Expanded Framework",
        summary: "Replaces matched nodes at xpath",
        factory: OpFactory::Replace,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationRemove",
        framework: "Vanilla Expanded Framework",
        summary: "Removes matched nodes at xpath",
        factory: OpFactory::Remove,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationRemove",
        framework: "Vanilla Expanded Framework",
        summary: "Removes matched nodes at xpath",
        factory: OpFactory::Remove,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationConditional",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when xpath selects nodes, else <nomatch>",
        factory: OpFactory::Conditional,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationConditional",
        framework: "Vanilla Expanded Framework",
        summary: "Branches to <match> when xpath selects nodes, else <nomatch>",
        factory: OpFactory::Conditional,
    },
    FrameworkOperationSpec {
        class_name: "VFECore.PatchOperationSequence",
        framework: "Vanilla Expanded Framework",
        summary: "Runs child operations in order and aborts on first failure",
        factory: OpFactory::Sequence,
    },
    FrameworkOperationSpec {
        class_name: "VEF.PatchOperationSequence",
        framework: "Vanilla Expanded Framework",
        summary: "Runs child operations in order and aborts on first failure",
        factory: OpFactory::Sequence,
    },
];

pub fn lookup_framework_spec(class_name: &str) -> Option<&'static FrameworkOperationSpec> {
    FRAMEWORK_SPECS
        .iter()
        .find(|spec| spec.class_name == class_name)
}

#[derive(Debug, Clone)]
pub enum OpKind {
    Add,
    Insert,
    Remove,
    Replace,
    AddOrReplace,
    AttributeAdd,
    AttributeSet,
    AttributeRemove,
    AddModExtension,
    SetName,
    MakeGunCECompatible {
        target_def_name: String,
    },
    Test,
    Sequence {
        children: Vec<Operation>,
    },
    Conditional {
        match_op: Option<Box<Operation>>,
        nomatch_op: Option<Box<Operation>>,
    },
    FindMod {
        mods: Vec<String>,
        require_all: bool,
        match_op: Option<Box<Operation>>,
        nomatch_op: Option<Box<Operation>>,
    },
    Unknown {
        from_assembly: bool,
    },
    Broken {
        problem: String,
    },
}

#[derive(Debug, Clone)]
pub struct Operation {
    pub class_name: String,
    pub doc: Arc<Document>,
    pub element: NodeId,
    pub path: PathBuf,
    pub rel_path: String,
    pub line: usize,
    pub success: Success,
    pub chain: Vec<String>,
    pub xpath: String,
    pub advisory: String,
    pub kind: OpKind,
    pub last_outcome: Option<Outcome>,
}

impl Operation {
    pub fn apply(&mut self, ctx: &mut Context) -> Outcome {
        ctx.evaluated += 1;
        let mut outcome = match self.worker(ctx) {
            Ok(out) => out,
            Err(exc) => {
                let reason = format!("invalid xpath: {}", exc.message);
                let error_kind = Some("bad-xpath".to_string());
                let failing = FailedOp::from_op(self, reason.clone(), error_kind.clone());
                let out = Outcome {
                    worker_ok: false,
                    effective_ok: false,
                    matched: None,
                    reason,
                    error_kind,
                    failing: Some(Box::new(failing)),
                    skipped: Vec::new(),
                    evaluated: 1,
                };
                self.last_outcome = Some(out.clone());
                return out;
            }
        };

        if outcome.failing.is_none() && !outcome.worker_ok {
            outcome.failing = Some(Box::new(FailedOp::from_op(
                self,
                outcome.reason.clone(),
                outcome.error_kind.clone(),
            )));
        }

        outcome.effective_ok = match self.success {
            Success::Always => true,
            Success::Never => false,
            Success::Invert => !outcome.worker_ok,
            Success::Normal => outcome.worker_ok,
        };
        self.last_outcome = Some(outcome.clone());
        outcome
    }

    fn select(&self, ctx: &mut Context) -> Result<Vec<XPathItem>, BadXPath> {
        if self.xpath.is_empty() {
            return Err(BadXPath::new("", "operation has no <xpath>"));
        }
        ctx.select(&self.xpath)
    }

    fn select_and_track(&self, ctx: &mut Context) -> Result<Vec<XPathItem>, BadXPath> {
        let nodes = self.select(ctx)?;
        ctx.record_patch_target(&self.xpath, &nodes);
        Ok(nodes)
    }

    fn value_children(&self) -> Vec<NodeId> {
        match self.doc.find_child(self.element, "value") {
            Some(val) => self.doc.child_elements(val),
            None => Vec::new(),
        }
    }

    fn attribute_name(&self) -> String {
        self.doc
            .text_of(self.doc.find_child(self.element, "attribute"))
    }

    fn attribute_value(&self) -> String {
        match self.doc.find_child(self.element, "value") {
            Some(val) => self.doc.direct_text(val),
            None => String::new(),
        }
    }

    fn worker(&mut self, ctx: &mut Context) -> Result<Outcome, BadXPath> {
        match self.kind {
            OpKind::Add => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let payload = self.value_children();
                let append = !self
                    .doc
                    .text_of(self.doc.find_child(self.element, "order"))
                    .eq_ignore_ascii_case("prepend");
                for item in &nodes {
                    let Some(target) = item.as_element(&ctx.doc) else {
                        continue;
                    };
                    for (index, &child) in payload.iter().enumerate() {
                        let clone = ctx.doc.import_subtree(&self.doc, child);
                        if append {
                            ctx.doc.append_child(target, clone);
                        } else {
                            ctx.doc.insert_element_at(target, index, clone);
                        }
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::Insert => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let payload = self.value_children();
                let after = self
                    .doc
                    .text_of(self.doc.find_child(self.element, "order"))
                    .eq_ignore_ascii_case("append");
                for item in &nodes {
                    let Some(node) = item.as_element(&ctx.doc) else {
                        continue;
                    };
                    let Some(parent) = ctx.doc.parent(node) else {
                        continue;
                    };
                    let Some(pos) = ctx.doc.child_raw_index(parent, node) else {
                        continue;
                    };
                    let base = pos + usize::from(after);
                    for (offset, &child) in payload.iter().enumerate() {
                        let clone = ctx.doc.import_subtree(&self.doc, child);
                        ctx.doc.insert_child(parent, base + offset, clone);
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::Remove => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                for item in &nodes {
                    if let Some(node) = item.as_element(&ctx.doc) {
                        ctx.doc.remove_node(node);
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::Replace => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let payload = self.value_children();
                for item in &nodes {
                    let Some(node) = item.as_element(&ctx.doc) else {
                        continue;
                    };
                    let Some(parent) = ctx.doc.parent(node) else {
                        continue;
                    };
                    let Some(pos) = ctx.doc.child_raw_index(parent, node) else {
                        continue;
                    };
                    for (offset, &child) in payload.iter().enumerate() {
                        let clone = ctx.doc.import_subtree(&self.doc, child);
                        ctx.doc.insert_child(parent, pos + offset, clone);
                    }
                    ctx.doc.remove_node(node);
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::AddOrReplace => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let payload = self.value_children();
                for item in &nodes {
                    if let Some(target) = item.as_element(&ctx.doc) {
                        upsert_children(&mut ctx.doc, target, &self.doc, &payload);
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::AttributeAdd => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let name = self.attribute_name();
                let value = self.attribute_value();
                let mut touched = 0usize;
                for item in &nodes {
                    if let Some(target) = item.as_element(&ctx.doc) {
                        if ctx.doc.attr(target, &name).is_none() {
                            ctx.doc.set_attr(target, name.clone(), value.clone());
                            touched += 1;
                        }
                    }
                }
                if touched == 0 {
                    return Ok(Outcome {
                        worker_ok: false,
                        effective_ok: false,
                        matched: Some(nodes.len()),
                        reason: format!(
                            "all {} matched node(s) already have the \"{name}\" attribute",
                            nodes.len()
                        ),
                        error_kind: None,
                        failing: None,
                        skipped: Vec::new(),
                        evaluated: 1,
                    });
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::AttributeSet => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let name = self.attribute_name();
                let value = self.attribute_value();
                for item in &nodes {
                    if let Some(target) = item.as_element(&ctx.doc) {
                        ctx.doc.set_attr(target, name.clone(), value.clone());
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::AttributeRemove => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let name = self.attribute_name();
                let mut touched = 0usize;
                for item in &nodes {
                    if let Some(target) = item.as_element(&ctx.doc) {
                        if ctx.doc.remove_attr(target, &name) {
                            touched += 1;
                        }
                    }
                }
                if touched == 0 {
                    return Ok(Outcome {
                        worker_ok: false,
                        effective_ok: false,
                        matched: Some(nodes.len()),
                        reason: format!("no matched node has the \"{name}\" attribute"),
                        error_kind: None,
                        failing: None,
                        skipped: Vec::new(),
                        evaluated: 1,
                    });
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::AddModExtension => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let payload = self.value_children();
                for item in &nodes {
                    let Some(target) = item.as_element(&ctx.doc) else {
                        continue;
                    };
                    let holder = match ctx.doc.find_child(target, "modExtensions") {
                        Some(h) => h,
                        None => {
                            let h = ctx.doc.create_element("modExtensions", Vec::new(), 0);
                            ctx.doc.append_child(target, h);
                            h
                        }
                    };
                    for &child in &payload {
                        let clone = ctx.doc.import_subtree(&self.doc, child);
                        ctx.doc.append_child(holder, clone);
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::SetName => {
                let nodes = self.select_and_track(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                let new_name = self.doc.text_of(self.doc.find_child(self.element, "name"));
                if new_name.is_empty() {
                    return Ok(Outcome {
                        worker_ok: false,
                        effective_ok: false,
                        matched: Some(nodes.len()),
                        reason: "operation has no <name>".to_string(),
                        error_kind: Some("bad-operation".to_string()),
                        failing: None,
                        skipped: Vec::new(),
                        evaluated: 1,
                    });
                }
                for item in &nodes {
                    if let Some(target) = item.as_element(&ctx.doc) {
                        ctx.doc.set_tag(target, new_name.clone());
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::MakeGunCECompatible {
                ref target_def_name,
            } => {
                let target_def = target_def_name.clone();
                let nodes = self.select_and_track(ctx)?;
                if !target_def.is_empty() {
                    ctx.record_def_name(&target_def, !nodes.is_empty());
                }
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }

                let stat_bases = self.doc.find_child(self.element, "statBases");
                let cost_list = self.doc.find_child(self.element, "costList");
                let properties = self.doc.find_child(self.element, "Properties");
                let ammo_user = self.doc.find_child(self.element, "AmmoUser");
                let fire_modes = self.doc.find_child(self.element, "FireModes");
                let weapon_tags = self.doc.find_child(self.element, "weaponTags");

                for item in &nodes {
                    let Some(target) = item.as_element(&ctx.doc) else {
                        continue;
                    };
                    if let Some(sb) = stat_bases {
                        let holder = ensure_child(&mut ctx.doc, target, "statBases");
                        let children = self.doc.child_elements(sb);
                        upsert_children(&mut ctx.doc, holder, &self.doc, &children);
                    }
                    if let Some(cl) = cost_list {
                        let holder = ensure_child(&mut ctx.doc, target, "costList");
                        let children = self.doc.child_elements(cl);
                        upsert_children(&mut ctx.doc, holder, &self.doc, &children);
                    }
                    if let Some(props) = properties {
                        let verbs = ensure_child(&mut ctx.doc, target, "verbs");
                        ctx.doc.clear_children(verbs);
                        append_ce_li(
                            &mut ctx.doc,
                            verbs,
                            "CombatExtended.VerbPropertiesCE",
                            &self.doc,
                            props,
                        );
                    }
                    if let Some(au) = ammo_user {
                        let comps = ensure_child(&mut ctx.doc, target, "comps");
                        append_ce_li(
                            &mut ctx.doc,
                            comps,
                            "CombatExtended.CompProperties_AmmoUser",
                            &self.doc,
                            au,
                        );
                    }
                    if let Some(fm) = fire_modes {
                        let comps = ensure_child(&mut ctx.doc, target, "comps");
                        append_ce_li(
                            &mut ctx.doc,
                            comps,
                            "CombatExtended.CompProperties_FireModes",
                            &self.doc,
                            fm,
                        );
                    }
                    if let Some(wt) = weapon_tags {
                        let tags = ensure_child(&mut ctx.doc, target, "weaponTags");
                        for child in self.doc.child_elements(wt) {
                            let clone = ctx.doc.import_subtree(&self.doc, child);
                            ctx.doc.append_child(tags, clone);
                        }
                    }
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::Test => {
                let nodes = self.select(ctx)?;
                if nodes.is_empty() {
                    return Ok(Outcome::no_match());
                }
                Ok(Outcome::ok(Some(nodes.len())))
            }
            OpKind::Sequence { ref mut children } => {
                let mut evaluated = 1usize;
                let total = children.len();
                for index in 0..total {
                    let result = children[index].apply(ctx);
                    evaluated += result.evaluated;
                    if !result.effective_ok {
                        let own_skipped: Vec<(String, usize)> = children[index + 1..]
                            .iter()
                            .map(|op| (op.class_name.clone(), op.line))
                            .collect();
                        let skipped = if !own_skipped.is_empty() {
                            own_skipped
                        } else {
                            result.skipped
                        };
                        let failing = result.failing.or_else(|| {
                            Some(Box::new(FailedOp::from_op(
                                &children[index],
                                result.reason.clone(),
                                result.error_kind.clone(),
                            )))
                        });
                        return Ok(Outcome {
                            worker_ok: false,
                            effective_ok: false,
                            matched: None,
                            reason: format!("aborted at operation {} of {total}", index + 1),
                            error_kind: result.error_kind,
                            failing,
                            skipped,
                            evaluated,
                        });
                    }
                }
                Ok(Outcome {
                    worker_ok: true,
                    effective_ok: true,
                    matched: None,
                    reason: String::new(),
                    error_kind: None,
                    failing: None,
                    skipped: Vec::new(),
                    evaluated,
                })
            }
            OpKind::Conditional {
                ref mut match_op,
                ref mut nomatch_op,
            } => {
                let nodes = if self.xpath.is_empty() {
                    return Err(BadXPath::new("", "operation has no <xpath>"));
                } else {
                    ctx.select(&self.xpath)?
                };
                if !nodes.is_empty() {
                    Ok(run_branch(
                        ctx,
                        match_op.as_deref_mut(),
                        "xpath matched, ran <match>",
                    ))
                } else {
                    Ok(run_branch(
                        ctx,
                        nomatch_op.as_deref_mut(),
                        "xpath did not match, ran <nomatch>",
                    ))
                }
            }
            OpKind::FindMod {
                ref mods,
                require_all,
                ref mut match_op,
                ref mut nomatch_op,
            } => {
                if require_all {
                    let all_active = !mods.is_empty() && mods.iter().all(|m| is_mod_active(ctx, m));
                    if all_active {
                        Ok(run_branch(
                            ctx,
                            match_op.as_deref_mut(),
                            "all named mods are active, ran <match>",
                        ))
                    } else {
                        Ok(run_branch(
                            ctx,
                            nomatch_op.as_deref_mut(),
                            "not all named mods are active",
                        ))
                    }
                } else if let Some(first) = mods.iter().find(|m| is_mod_active(ctx, m)) {
                    let reason = format!("{first} is active, ran <match>");
                    Ok(run_branch(ctx, match_op.as_deref_mut(), &reason))
                } else {
                    Ok(run_branch(
                        ctx,
                        nomatch_op.as_deref_mut(),
                        "none of the named mods are active",
                    ))
                }
            }
            OpKind::Unknown { from_assembly } => {
                if from_assembly {
                    Ok(Outcome {
                        worker_ok: true,
                        effective_ok: true,
                        matched: None,
                        reason: "provided by a mod assembly, not evaluated".to_string(),
                        error_kind: None,
                        failing: None,
                        skipped: Vec::new(),
                        evaluated: 1,
                    })
                } else {
                    Ok(Outcome {
                        worker_ok: false,
                        effective_ok: false,
                        matched: None,
                        reason: format!("no PatchOperation class named \"{}\"", self.class_name),
                        error_kind: Some("unknown-operation".to_string()),
                        failing: None,
                        skipped: Vec::new(),
                        evaluated: 1,
                    })
                }
            }
            OpKind::Broken { ref problem } => Ok(Outcome {
                worker_ok: false,
                effective_ok: false,
                matched: None,
                reason: problem.clone(),
                error_kind: Some("bad-operation".to_string()),
                failing: None,
                skipped: Vec::new(),
                evaluated: 1,
            }),
        }
    }
}

fn ensure_child(doc: &mut Document, parent: NodeId, tag: &str) -> NodeId {
    if let Some(existing) = doc.find_child(parent, tag) {
        existing
    } else {
        let child = doc.create_element(tag, Vec::new(), 0);
        doc.append_child(parent, child);
        child
    }
}

fn append_ce_li(
    target_doc: &mut Document,
    holder: NodeId,
    class_attr: &str,
    src_doc: &Document,
    src_container: NodeId,
) {
    let li =
        target_doc.create_element("li", vec![("Class".to_string(), class_attr.to_string())], 0);
    target_doc.append_child(holder, li);
    for child in src_doc.child_elements(src_container) {
        let clone = target_doc.import_subtree(src_doc, child);
        target_doc.append_child(li, clone);
    }
}

fn upsert_children(
    target_doc: &mut Document,
    target: NodeId,
    src_doc: &Document,
    src_children: &[NodeId],
) {
    for &child in src_children {
        let Some(tag) = src_doc.tag(child) else {
            continue;
        };
        let existing = target_doc.find_child(target, tag);
        let clone = target_doc.import_subtree(src_doc, child);
        if let Some(old) = existing {
            if let Some(pos) = target_doc.child_raw_index(target, old) {
                target_doc.insert_child(target, pos, clone);
                target_doc.remove_node(old);
            } else {
                target_doc.append_child(target, clone);
            }
        } else {
            target_doc.append_child(target, clone);
        }
    }
}

fn run_branch(ctx: &mut Context, branch: Option<&mut Operation>, reason: &str) -> Outcome {
    let Some(op) = branch else {
        return Outcome {
            worker_ok: true,
            effective_ok: true,
            matched: None,
            reason: reason.to_string(),
            error_kind: None,
            failing: None,
            skipped: Vec::new(),
            evaluated: 1,
        };
    };
    let result = op.apply(ctx);
    Outcome {
        worker_ok: result.effective_ok,
        effective_ok: result.effective_ok,
        matched: result.matched,
        reason: if result.effective_ok {
            reason.to_string()
        } else {
            result.reason
        },
        error_kind: result.error_kind,
        failing: result.failing,
        skipped: result.skipped,
        evaluated: 1 + result.evaluated,
    }
}

fn is_mod_active(ctx: &Context, name: &str) -> bool {
    let wanted = name.trim().to_ascii_lowercase();
    ctx.active_names.contains(&wanted) || ctx.active_ids.contains(&wanted)
}

fn defname_xpath(def_type: &str, def_name: &str) -> String {
    let quote = if def_name.contains('"') { '\'' } else { '"' };
    format!("Defs/{def_type}[defName={quote}{def_name}{quote}]")
}

fn lookup_factory(class_name: &str) -> Option<OpFactory> {
    if let Some((_, f)) = BUILTIN_NAMES.iter().find(|(name, _)| *name == class_name) {
        return Some(*f);
    }
    lookup_framework_spec(class_name).map(|spec| spec.factory)
}

pub fn parse_operation(
    doc: Arc<Document>,
    element: NodeId,
    path: &Path,
    rel_path: &str,
    parent_chain: &[String],
) -> Operation {
    let class_name_raw = doc.attr(element, "Class").unwrap_or("").trim().to_string();
    let class_name = if class_name_raw.is_empty() {
        "(no Class)".to_string()
    } else {
        class_name_raw.clone()
    };
    let line = doc.line(element);
    let success = Success::parse(&doc.text_of(doc.find_child(element, "success")));
    let mut chain = parent_chain.to_vec();
    chain.push(class_name.clone());

    let make_broken = |problem: String| Operation {
        class_name: class_name.clone(),
        doc: Arc::clone(&doc),
        element,
        path: path.to_path_buf(),
        rel_path: rel_path.to_string(),
        line,
        success,
        chain: chain.clone(),
        xpath: String::new(),
        advisory: String::new(),
        kind: OpKind::Broken { problem },
        last_outcome: None,
    };

    if class_name_raw.is_empty() {
        return make_broken("operation node has no Class=\"...\" attribute".to_string());
    }

    let Some(factory) = lookup_factory(&class_name_raw) else {
        let from_assembly =
            class_name_raw.contains('.') || !class_name_raw.starts_with("PatchOperation");
        return Operation {
            class_name,
            doc,
            element,
            path: path.to_path_buf(),
            rel_path: rel_path.to_string(),
            line,
            success,
            chain,
            xpath: String::new(),
            advisory: String::new(),
            kind: OpKind::Unknown { from_assembly },
            last_outcome: None,
        };
    };

    let mut xpath = String::new();
    let mut advisory = String::new();

    let kind = match factory {
        OpFactory::MakeGunCECompatible => {
            let target_def_name = doc.text_of(doc.find_child(element, "defName"));
            let raw_xpath = doc.text_of(doc.find_child(element, "xpath"));
            xpath = if !raw_xpath.is_empty() {
                raw_xpath
            } else if !target_def_name.is_empty() {
                defname_xpath("ThingDef", &target_def_name)
            } else {
                String::new()
            };
            if xpath.is_empty() {
                return make_broken(format!(
                    "{class_name_raw} has neither <defName> nor <xpath>"
                ));
            }
            OpKind::MakeGunCECompatible { target_def_name }
        }
        OpFactory::Add
        | OpFactory::Insert
        | OpFactory::Remove
        | OpFactory::Replace
        | OpFactory::AddOrReplace
        | OpFactory::AttributeAdd
        | OpFactory::AttributeSet
        | OpFactory::AttributeRemove
        | OpFactory::AddModExtension
        | OpFactory::SetName
        | OpFactory::Test => {
            xpath = doc.text_of(doc.find_child(element, "xpath"));
            if xpath.is_empty() {
                return make_broken(format!("{class_name_raw} has no <xpath>"));
            }
            match factory {
                OpFactory::Add => OpKind::Add,
                OpFactory::Insert => OpKind::Insert,
                OpFactory::Remove => OpKind::Remove,
                OpFactory::Replace => OpKind::Replace,
                OpFactory::AddOrReplace => OpKind::AddOrReplace,
                OpFactory::AttributeAdd => OpKind::AttributeAdd,
                OpFactory::AttributeSet => OpKind::AttributeSet,
                OpFactory::AttributeRemove => OpKind::AttributeRemove,
                OpFactory::AddModExtension => OpKind::AddModExtension,
                OpFactory::SetName => OpKind::SetName,
                OpFactory::Test => OpKind::Test,
                _ => unreachable!(),
            }
        }
        OpFactory::Conditional => {
            xpath = doc.text_of(doc.find_child(element, "xpath"));
            if xpath.is_empty() {
                return make_broken(format!("{class_name_raw} has no <xpath>"));
            }
            let match_op = parse_branch(&doc, element, "match", path, rel_path, &chain);
            let nomatch_op = parse_branch(&doc, element, "nomatch", path, rel_path, &chain);
            OpKind::Conditional {
                match_op,
                nomatch_op,
            }
        }
        OpFactory::Sequence => {
            let Some(holder) = doc.find_child(element, "operations") else {
                return make_broken(format!("{class_name_raw} has no <operations>"));
            };
            let children: Vec<Operation> = doc
                .child_elements(holder)
                .into_iter()
                .map(|child| parse_operation(Arc::clone(&doc), child, path, rel_path, &chain))
                .collect();
            if children.is_empty() {
                advisory =
                    format!("{class_name_raw} has an empty <operations> list, so it does nothing");
            }
            OpKind::Sequence { children }
        }
        OpFactory::FindMod | OpFactory::FindModAll | OpFactory::PatchedBy => {
            let mut names: Vec<String> = match doc.find_child(element, "mods") {
                Some(holder) => doc
                    .child_elements(holder)
                    .into_iter()
                    .map(|item| doc.text_of(Some(item)))
                    .filter(|s| !s.is_empty())
                    .collect(),
                None => Vec::new(),
            };
            if factory == OpFactory::PatchedBy {
                let mod_name = doc.text_of(doc.find_child(element, "modName"));
                if !mod_name.is_empty() {
                    names.push(mod_name);
                }
                if names.is_empty() {
                    return make_broken(format!("{class_name_raw} has no <modName> or <mods>"));
                }
            } else if names.is_empty() {
                return make_broken(format!("{class_name_raw} has no <mods>"));
            }
            let match_op = parse_branch(&doc, element, "match", path, rel_path, &chain);
            let nomatch_op = parse_branch(&doc, element, "nomatch", path, rel_path, &chain);
            OpKind::FindMod {
                mods: names,
                require_all: factory == OpFactory::FindModAll,
                match_op,
                nomatch_op,
            }
        }
    };

    Operation {
        class_name,
        doc,
        element,
        path: path.to_path_buf(),
        rel_path: rel_path.to_string(),
        line,
        success,
        chain,
        xpath,
        advisory,
        kind,
        last_outcome: None,
    }
}

fn parse_branch(
    doc: &Arc<Document>,
    element: NodeId,
    name: &str,
    path: &Path,
    rel_path: &str,
    parent_chain: &[String],
) -> Option<Box<Operation>> {
    let node = doc.find_child(element, name)?;
    Some(Box::new(parse_operation(
        Arc::clone(doc),
        node,
        path,
        rel_path,
        parent_chain,
    )))
}
