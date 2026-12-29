use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use walkdir::WalkDir;

use crate::discover::Mod;
use crate::xml_dom::{Document, NodeId};
use crate::xmlutil::{
    apply_may_require, display_path, find_path, parse_failure, parse_file, ParseFailure,
    ReadXmlError,
};

#[derive(Debug, Clone)]
pub struct DefSource {
    pub mod_info: Mod,
    pub path: PathBuf,
    pub rel_path: String,
    pub line: usize,
    pub def_type: String,
    pub def_name: String,
    pub name: String,
    pub parent_name: String,
    pub is_abstract: bool,
}

#[derive(Debug, Clone)]
pub struct DuplicateDef {
    pub def_type: String,
    pub def_name: String,
    pub sources: Vec<DefSource>,
}

pub struct DefDatabase {
    pub doc: Document,
    pub root: NodeId,
    pub sources: HashMap<NodeId, DefSource>,
    pub parse_errors: Vec<(Mod, ParseFailure)>,
    pub files_read: usize,
    pub gated_nodes: usize,
}

impl DefDatabase {
    pub fn new() -> Self {
        let (doc, root) = Document::new_with_root("Defs");
        Self {
            doc,
            root,
            sources: HashMap::new(),
            parse_errors: Vec::new(),
            files_read: 0,
            gated_nodes: 0,
        }
    }

    pub fn def_count(&self) -> usize {
        self.doc.child_elements(self.root).len()
    }

    fn collect_def_names(&self, def_type: Option<&str>) -> Vec<String> {
        let set: BTreeSet<String> = self
            .sources
            .values()
            .filter(|s| {
                !s.def_name.is_empty() && def_type.is_none_or(|wanted| s.def_type == wanted)
            })
            .map(|s| s.def_name.clone())
            .collect();
        set.into_iter().collect()
    }

    pub fn def_names(&self, def_type: &str) -> Vec<String> {
        self.collect_def_names(Some(def_type))
    }

    pub fn all_def_names(&self) -> Vec<String> {
        self.collect_def_names(None)
    }

    pub fn all_def_types(&self) -> Vec<String> {
        let set: BTreeSet<String> = self.sources.values().map(|s| s.def_type.clone()).collect();
        set.into_iter().collect()
    }

    pub fn duplicates(&self) -> Vec<DuplicateDef> {
        let mut buckets: BTreeMap<(String, String), Vec<DefSource>> = BTreeMap::new();
        for source in self.sources.values() {
            if !source.def_name.is_empty() {
                buckets
                    .entry((source.def_type.clone(), source.def_name.clone()))
                    .or_default()
                    .push(source.clone());
            }
        }
        let mut result = Vec::new();
        for ((def_type, def_name), mut sources) in buckets {
            if sources.len() > 1 {
                sources.sort_by(|a, b| {
                    a.rel_path
                        .cmp(&b.rel_path)
                        .then_with(|| a.line.cmp(&b.line))
                });
                result.push(DuplicateDef {
                    def_type,
                    def_name,
                    sources,
                });
            }
        }
        result
    }
}

impl Default for DefDatabase {
    fn default() -> Self {
        Self::new()
    }
}

/// (relative path, absolute path) for every .xml under `<folder>/<subdir>`, later folders winning.
pub fn xml_files(folders: &[PathBuf], subdir: &str) -> Vec<(String, PathBuf)> {
    let mut chosen: BTreeMap<String, PathBuf> = BTreeMap::new();
    for folder in folders {
        let Some(target) = find_path(folder, subdir).filter(|p| p.is_dir()) else {
            continue;
        };
        for entry in WalkDir::new(&target).into_iter().flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
            {
                let rel = path
                    .strip_prefix(&target)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/");
                chosen.insert(rel, path.to_path_buf());
            }
        }
    }
    chosen.into_iter().collect()
}

pub fn load_defs(mods: &[Mod], active: &HashSet<String>, version: &str) -> DefDatabase {
    let mut database = DefDatabase::new();

    for m in mods {
        let folders = m.content_folders(active, version);
        for (_, path) in xml_files(&folders, "Defs") {
            let mut file_doc = match parse_file(&path) {
                Ok(d) => d,
                Err(ReadXmlError::Syntax(err)) => {
                    database
                        .parse_errors
                        .push((m.clone(), parse_failure(&path, &err)));
                    continue;
                }
                Err(ReadXmlError::Io(err)) => {
                    database.parse_errors.push((
                        m.clone(),
                        ParseFailure {
                            path: path.clone(),
                            line: 0,
                            message: err.to_string(),
                        },
                    ));
                    continue;
                }
            };

            let Some(file_root) = file_doc.root_element() else {
                continue;
            };
            database.files_read += 1;
            let removed = apply_may_require(&mut file_doc, file_root, active);
            if removed < 0 {
                continue;
            }
            database.gated_nodes += removed as usize;

            let rel_path = display_path(&path, &m.path);
            for element in file_doc.child_elements(file_root) {
                let line = file_doc.line(element);
                let def_type = file_doc.tag(element).unwrap_or_default().to_string();
                let def_name = file_doc.text_of(file_doc.find_child(element, "defName"));
                let name = file_doc
                    .attr(element, "Name")
                    .unwrap_or_default()
                    .to_string();
                let parent_name = file_doc
                    .attr(element, "ParentName")
                    .unwrap_or_default()
                    .to_string();
                let is_abstract = file_doc
                    .attr(element, "Abstract")
                    .unwrap_or_default()
                    .eq_ignore_ascii_case("true");

                let imported = database.doc.import_subtree(&file_doc, element);
                database.doc.append_child(database.root, imported);
                database.sources.insert(
                    imported,
                    DefSource {
                        mod_info: m.clone(),
                        path: path.clone(),
                        rel_path: rel_path.clone(),
                        line,
                        def_type,
                        def_name,
                        name,
                        parent_name,
                        is_abstract,
                    },
                );
            }
        }
    }

    database
}
