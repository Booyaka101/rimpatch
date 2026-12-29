use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::errors::RimpatchError;
use crate::xml_dom::{Document, NodeId};
use crate::xmlutil::{find_path, normalise_package_id, parse_failure, parse_file, ReadXmlError};

pub const OFFICIAL_ORDER: &[&str] = &[
    "ludeon.rimworld",
    "ludeon.rimworld.royalty",
    "ludeon.rimworld.ideology",
    "ludeon.rimworld.biotech",
    "ludeon.rimworld.anomaly",
    "ludeon.rimworld.odyssey",
];

fn version_dir_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d+\.\d+$").expect("valid version regex"))
}

fn version_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d+\.\d+)").expect("valid version prefix regex"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub package_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadFolder {
    pub folder: String,
    pub if_mod_active: Vec<String>,
    pub if_mod_not_active: Vec<String>,
    pub if_mod_active_all: Vec<String>,
    pub if_mod_not_active_all: Vec<String>,
}

impl LoadFolder {
    pub fn should_load(&self, active: &HashSet<String>) -> bool {
        if !self.if_mod_active.is_empty()
            && !self.if_mod_active.iter().any(|pid| active.contains(pid))
        {
            return false;
        }
        if !self.if_mod_not_active.is_empty()
            && self
                .if_mod_not_active
                .iter()
                .any(|pid| active.contains(pid))
        {
            return false;
        }
        if !self.if_mod_active_all.is_empty()
            && !self
                .if_mod_active_all
                .iter()
                .all(|pid| active.contains(pid))
        {
            return false;
        }
        if !self.if_mod_not_active_all.is_empty()
            && self
                .if_mod_not_active_all
                .iter()
                .all(|pid| active.contains(pid))
        {
            return false;
        }
        true
    }
}

#[derive(Debug, Clone)]
pub struct Mod {
    pub path: PathBuf,
    pub package_id: String,
    pub name: String,
    pub author: String,
    pub supported_versions: Vec<String>,
    pub dependencies: Vec<Dependency>,
    pub load_after: Vec<String>,
    pub load_before: Vec<String>,
    pub load_folders: HashMap<String, Vec<LoadFolder>>,
    pub official: bool,
    pub about_problem: Option<String>,
}

impl Mod {
    pub fn key(&self) -> String {
        normalise_package_id(&self.package_id)
    }

    /// Folders this mod loads content from, in ascending priority (later wins).
    pub fn content_folders(&self, active: &HashSet<String>, version: &str) -> Vec<PathBuf> {
        if let Some(entries) = self.load_folders.get(&version_key(version)) {
            if !entries.is_empty() {
                let mut folders = Vec::new();
                for entry in entries {
                    if !entry.should_load(active) {
                        continue;
                    }
                    let target = if matches!(entry.folder.as_str(), "/" | "." | "") {
                        self.path.clone()
                    } else {
                        self.path.join(&entry.folder)
                    };
                    if target.is_dir() {
                        folders.push(target);
                    }
                }
                if !folders.is_empty() {
                    return folders;
                }
            }
        }
        let mut folders = vec![self.path.clone()];
        for name in ["Common", version] {
            let candidate = self.path.join(name);
            if candidate.is_dir() {
                folders.push(candidate);
            }
        }
        folders
    }
}

fn version_key(version: &str) -> String {
    format!("v{}", version.trim_start_matches('v'))
}

fn attr_ids(doc: &Document, node: NodeId, name: &str) -> Vec<String> {
    let Some(raw) = doc.attr(node, name) else {
        return Vec::new();
    };
    raw.split(',')
        .filter(|part| !part.trim().is_empty())
        .map(normalise_package_id)
        .collect()
}

fn parse_load_folders(path: &Path) -> Result<HashMap<String, Vec<LoadFolder>>, ReadXmlError> {
    let doc = parse_file(path)?;
    let mut result = HashMap::new();
    let Some(root) = doc.root_element() else {
        return Ok(result);
    };
    for version_node in doc.child_elements(root) {
        let Some(ver_tag) = doc.tag(version_node) else {
            continue;
        };
        let mut entries = Vec::new();
        for item in doc.child_elements(version_node) {
            entries.push(LoadFolder {
                folder: doc.direct_text(item).trim().to_string(),
                if_mod_active: attr_ids(&doc, item, "IfModActive"),
                if_mod_not_active: attr_ids(&doc, item, "IfModNotActive"),
                if_mod_active_all: attr_ids(&doc, item, "IfModActiveAll"),
                if_mod_not_active_all: attr_ids(&doc, item, "IfModNotActiveAll"),
            });
        }
        result.insert(ver_tag.to_string(), entries);
    }
    Ok(result)
}

fn about_path(path: &Path) -> Option<PathBuf> {
    let about_dir = find_path(path, "About")?;
    if !about_dir.is_dir() {
        return None;
    }
    find_path(&about_dir, "About.xml")
}

pub fn is_mod_dir(path: &Path) -> bool {
    about_path(path).is_some()
}

fn id_list(doc: &Document, root: NodeId, holders: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for holder in holders {
        for item in doc.findall_path(root, &format!("{holder}/li")) {
            let value = doc.text_of(Some(item));
            if !value.is_empty() {
                found.push(normalise_package_id(&value));
            }
        }
    }
    found
}

fn fallback_mod(path: &Path, about_problem: String) -> Mod {
    let dir_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    Mod {
        path: path.to_path_buf(),
        package_id: dir_name.to_ascii_lowercase(),
        name: dir_name,
        author: String::new(),
        supported_versions: Vec::new(),
        dependencies: Vec::new(),
        load_after: Vec::new(),
        load_before: Vec::new(),
        load_folders: HashMap::new(),
        official: false,
        about_problem: Some(about_problem),
    }
}

pub fn read_mod(path: &Path) -> Mod {
    let Some(about) = about_path(path) else {
        return fallback_mod(path, "no About/About.xml".to_string());
    };
    let doc = match parse_file(&about) {
        Ok(d) => d,
        Err(ReadXmlError::Syntax(err)) => {
            let failure = parse_failure(&about, &err);
            return fallback_mod(
                path,
                format!("About.xml line {}: {}", failure.line, failure.message),
            );
        }
        Err(ReadXmlError::Io(err)) => {
            return fallback_mod(path, format!("About.xml: {err}"));
        }
    };
    let Some(root) = doc.root_element() else {
        return fallback_mod(path, "About.xml is empty".to_string());
    };

    let dir_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut package_id = doc.text_of(doc.find_child(root, "packageId"));
    let name_raw = doc.text_of(doc.find_child(root, "name"));
    let name = if name_raw.is_empty() {
        dir_name.clone()
    } else {
        name_raw
    };
    let mut problem = if package_id.is_empty() {
        package_id = dir_name.to_ascii_lowercase();
        Some("About.xml has no <packageId>".to_string())
    } else {
        None
    };

    let versions: Vec<String> = doc
        .findall_path(root, "supportedVersions/li")
        .into_iter()
        .map(|n| doc.text_of(Some(n)))
        .filter(|s| !s.is_empty())
        .collect();

    let mut dependencies = Vec::new();
    for holder in ["modDependencies/li", "modDependenciesByVersion/*/li"] {
        for item in doc.findall_path(root, holder) {
            let dep_id = doc.text_of(doc.find_child(item, "packageId"));
            if !dep_id.is_empty() {
                let display = doc.text_of(doc.find_child(item, "displayName"));
                dependencies.push(Dependency {
                    display_name: if display.is_empty() {
                        dep_id.clone()
                    } else {
                        display
                    },
                    package_id: dep_id,
                });
            }
        }
    }

    let mut load_folders = HashMap::new();
    if let Some(folders_file) = find_path(path, "LoadFolders.xml") {
        match parse_load_folders(&folders_file) {
            Ok(parsed) => load_folders = parsed,
            Err(ReadXmlError::Syntax(err)) => {
                let failure = parse_failure(&folders_file, &err);
                problem = Some(format!(
                    "LoadFolders.xml line {}: {}",
                    failure.line, failure.message
                ));
            }
            Err(ReadXmlError::Io(err)) => {
                problem = Some(format!("LoadFolders.xml: {err}"));
            }
        }
    }

    Mod {
        path: path.to_path_buf(),
        package_id,
        name,
        author: doc.text_of(doc.find_child(root, "author")),
        supported_versions: versions,
        dependencies,
        load_after: id_list(&doc, root, &["loadAfter", "forceLoadAfter"]),
        load_before: id_list(&doc, root, &["loadBefore", "forceLoadBefore"]),
        load_folders,
        official: false,
        about_problem: problem,
    }
}

fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    entries
}

pub fn discover_game_mods(game_dir: &Path) -> Result<Vec<Mod>, RimpatchError> {
    let Some(data) = find_path(game_dir, "Data").filter(|p| p.is_dir()) else {
        return Err(RimpatchError::GameDataNotFound(format!(
            "no Data folder under {}. --game should point at the RimWorld install root, the folder containing Data/ and RimWorldWin64.exe.",
            game_dir.display()
        )));
    };
    let mut mods = Vec::new();
    for child in sorted_dir_entries(&data) {
        if child.is_dir() && is_mod_dir(&child) {
            let mut m = read_mod(&child);
            m.official = true;
            mods.push(m);
        }
    }
    if mods.is_empty() {
        return Err(RimpatchError::GameDataNotFound(format!(
            "{} contains no mod folders with an About/About.xml",
            data.display()
        )));
    }
    let order: HashMap<&str, usize> = OFFICIAL_ORDER
        .iter()
        .enumerate()
        .map(|(idx, &pid)| (pid, idx))
        .collect();
    mods.sort_by(|a, b| {
        let ak = a.key();
        let bk = b.key();
        let ao = order.get(ak.as_str()).copied().unwrap_or(order.len());
        let bo = order.get(bk.as_str()).copied().unwrap_or(order.len());
        ao.cmp(&bo).then_with(|| ak.cmp(&bk))
    });
    Ok(mods)
}

pub fn expand_mod_paths(paths: &[PathBuf]) -> Result<Vec<Mod>, RimpatchError> {
    let mut mods = Vec::new();
    for path in paths {
        if !path.exists() {
            return Err(RimpatchError::new(format!(
                "path does not exist: {}",
                path.display()
            )));
        }
        if !path.is_dir() {
            return Err(RimpatchError::new(format!(
                "not a directory: {}",
                path.display()
            )));
        }
        if is_mod_dir(path) {
            mods.push(read_mod(path));
            continue;
        }
        let children: Vec<PathBuf> = sorted_dir_entries(path)
            .into_iter()
            .filter(|c| c.is_dir() && is_mod_dir(c))
            .collect();
        if children.is_empty() {
            return Err(RimpatchError::NoModsFound(format!(
                "{} is not a mod (no About/About.xml) and contains no mod folders",
                path.display()
            )));
        }
        mods.extend(children.iter().map(|c| read_mod(c)));
    }
    Ok(mods)
}

pub fn read_mods_config(path: &Path) -> Result<(Vec<String>, Option<String>), RimpatchError> {
    if !path.exists() {
        return Err(RimpatchError::new(format!(
            "ModsConfig.xml not found: {}",
            path.display()
        )));
    }
    let doc = match parse_file(path) {
        Ok(d) => d,
        Err(ReadXmlError::Syntax(err)) => {
            let failure = parse_failure(path, &err);
            return Err(RimpatchError::new(format!(
                "ModsConfig.xml is not valid XML (line {}: {})",
                failure.line, failure.message
            )));
        }
        Err(ReadXmlError::Io(err)) => {
            return Err(RimpatchError::new(format!(
                "could not read ModsConfig.xml {}: {err}",
                path.display()
            )));
        }
    };
    let Some(root) = doc.root_element() else {
        return Err(RimpatchError::new(format!(
            "{} has no <activeMods> entries",
            path.display()
        )));
    };
    let active: Vec<String> = doc
        .findall_path(root, "activeMods/li")
        .into_iter()
        .map(|n| doc.text_of(Some(n)))
        .filter(|s| !s.is_empty())
        .map(|s| normalise_package_id(&s))
        .collect();
    if active.is_empty() {
        return Err(RimpatchError::new(format!(
            "{} has no <activeMods> entries",
            path.display()
        )));
    }
    let ver = doc.text_of(doc.find_child(root, "version"));
    Ok((active, (!ver.is_empty()).then_some(ver)))
}

#[derive(Debug, Clone, Default)]
pub struct LoadOrder {
    pub mods: Vec<Mod>,
    pub missing: Vec<String>,
    pub duplicates: Vec<String>,
    pub cyclic: Vec<String>,
    pub unsatisfied: Vec<(String, String)>,
    pub inactive: Vec<String>,
}

impl LoadOrder {
    pub fn active_ids(&self) -> HashSet<String> {
        self.mods.iter().map(Mod::key).collect()
    }
}

pub fn unsatisfied_dependencies(mods: &[Mod]) -> Vec<(String, String)> {
    let present: HashSet<String> = mods.iter().map(Mod::key).collect();
    let mut gaps = Vec::new();
    for m in mods {
        let mut seen: HashSet<String> = HashSet::new();
        for dep in &m.dependencies {
            let key = normalise_package_id(&dep.package_id);
            if present.contains(&key) || !seen.insert(key) {
                continue;
            }
            let display = if dep.display_name.is_empty() {
                dep.package_id.clone()
            } else {
                dep.display_name.clone()
            };
            gaps.push((m.package_id.clone(), display));
        }
    }
    gaps
}

pub fn order_by_declared_rules(mods: Vec<Mod>) -> (Vec<Mod>, Vec<String>) {
    let keys: Vec<String> = mods.iter().map(Mod::key).collect();
    let index: HashMap<String, usize> = keys
        .iter()
        .enumerate()
        .map(|(pos, key)| (key.clone(), pos))
        .collect();
    let mut successors: Vec<HashSet<usize>> = vec![HashSet::new(); mods.len()];
    let mut incoming: Vec<isize> = vec![0; mods.len()];

    let mut link = |earlier: usize, later: usize| {
        if earlier == later {
            return;
        }
        if successors[earlier].insert(later) {
            incoming[later] += 1;
        }
    };

    let official_indices: Vec<usize> = mods
        .iter()
        .enumerate()
        .filter_map(|(idx, m)| m.official.then_some(idx))
        .collect();
    let official_keys: HashSet<&str> = official_indices
        .iter()
        .map(|&idx| keys[idx].as_str())
        .collect();

    for (pos, m) in mods.iter().enumerate() {
        for other in &m.load_after {
            if let Some(&earlier) = index.get(other) {
                link(earlier, pos);
            }
        }
        for dep in &m.dependencies {
            let dk = normalise_package_id(&dep.package_id);
            if let Some(&earlier) = index.get(&dk) {
                link(earlier, pos);
            }
        }
        for other in &m.load_before {
            if let Some(&later) = index.get(other) {
                link(pos, later);
            }
        }
        if !m.official
            && !m
                .load_before
                .iter()
                .any(|lb| official_keys.contains(lb.as_str()))
        {
            for &off_idx in &official_indices {
                link(off_idx, pos);
            }
        }
    }

    let mut ready: BinaryHeap<Reverse<usize>> = incoming
        .iter()
        .enumerate()
        .filter_map(|(idx, &deg)| (deg == 0).then_some(Reverse(idx)))
        .collect();
    let mut ordered_indices = Vec::with_capacity(mods.len());
    let mut broken = Vec::new();
    let mut placed = vec![false; mods.len()];

    while ordered_indices.len() < mods.len() {
        if ready.is_empty() {
            let forced = (0..mods.len())
                .find(|&i| !placed[i])
                .expect("at least one unplaced mod");
            broken.push(mods[forced].package_id.clone());
            incoming[forced] = 0;
            ready.push(Reverse(forced));
        }
        let Reverse(idx) = ready.pop().expect("ready non-empty");
        if placed[idx] {
            continue;
        }
        placed[idx] = true;
        ordered_indices.push(idx);
        let mut succs: Vec<usize> = successors[idx].iter().copied().collect();
        succs.sort_unstable();
        for succ in succs {
            incoming[succ] -= 1;
            if incoming[succ] <= 0 && !placed[succ] {
                ready.push(Reverse(succ));
            }
        }
    }

    let mut slots: Vec<Option<Mod>> = mods.into_iter().map(Some).collect();
    let ordered: Vec<Mod> = ordered_indices
        .into_iter()
        .map(|i| slots[i].take().expect("unique index"))
        .collect();
    (ordered, broken)
}

pub fn resolve_load_order(
    mods: Vec<Mod>,
    active: Option<&[String]>,
    auto_order: bool,
) -> LoadOrder {
    let mut by_key: HashMap<String, Mod> = HashMap::new();
    let mut insertion_keys: Vec<String> = Vec::new();
    let mut duplicates = Vec::new();

    for m in mods {
        let key = m.key();
        if by_key.contains_key(&key) {
            duplicates.push(m.package_id);
            continue;
        }
        insertion_keys.push(key.clone());
        by_key.insert(key, m);
    }

    let finish = |mut order: LoadOrder| {
        order.unsatisfied = unsatisfied_dependencies(&order.mods);
        order
    };

    let Some(active_list) = active else {
        let deduped: Vec<Mod> = insertion_keys
            .into_iter()
            .filter_map(|k| by_key.remove(&k))
            .collect();
        let (official, rest): (Vec<Mod>, Vec<Mod>) = deduped.into_iter().partition(|m| m.official);
        let mut seeded = official;
        seeded.extend(rest);
        if !auto_order {
            return finish(LoadOrder {
                mods: seeded,
                duplicates,
                ..LoadOrder::default()
            });
        }
        let (ordered, cyclic) = order_by_declared_rules(seeded);
        return finish(LoadOrder {
            mods: ordered,
            duplicates,
            cyclic,
            ..LoadOrder::default()
        });
    };

    let mut ordered = Vec::new();
    let mut missing = Vec::new();
    for package_id in active_list {
        if let Some(m) = by_key.remove(package_id) {
            ordered.push(m);
        } else {
            missing.push(package_id.clone());
        }
    }

    let mut extra: Vec<Mod> = insertion_keys
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect();
    let mut cyclic = Vec::new();
    if auto_order && !extra.is_empty() {
        let (reordered, cyc) = order_by_declared_rules(extra);
        extra = reordered;
        cyclic = cyc;
    }
    let inactive: Vec<String> = extra.iter().map(|m| m.package_id.clone()).collect();
    ordered.extend(extra);

    finish(LoadOrder {
        mods: ordered,
        missing,
        duplicates,
        cyclic,
        unsatisfied: Vec::new(),
        inactive,
    })
}

pub fn find_sibling_dependencies(
    repo: &Path,
    subject: &Mod,
    already: &mut HashSet<String>,
) -> (Vec<Mod>, Vec<String>) {
    let resolved_repo = fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let mut candidates: HashMap<String, Mod> = HashMap::new();
    if let Some(parent) = resolved_repo.parent() {
        if parent.is_dir() {
            for child in sorted_dir_entries(parent) {
                if !child.is_dir() {
                    continue;
                }
                let resolved_child = fs::canonicalize(&child).unwrap_or_else(|_| child.clone());
                if resolved_child != resolved_repo && is_mod_dir(&child) {
                    let found = read_mod(&child);
                    candidates.entry(found.key()).or_insert(found);
                }
            }
        }
    }

    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();
    for dep in &subject.dependencies {
        let key = normalise_package_id(&dep.package_id);
        if already.contains(&key) {
            continue;
        }
        if let Some(matched) = candidates.get(&key) {
            resolved.push(matched.clone());
            already.insert(key);
        } else {
            let name = if dep.display_name.is_empty() {
                dep.package_id.clone()
            } else {
                dep.display_name.clone()
            };
            unresolved.push(name);
        }
    }
    (resolved, unresolved)
}

pub fn game_version(
    game_dir: Option<&Path>,
    mods_config_version: Option<&str>,
    mods: &[Mod],
) -> String {
    let prefix_re = version_prefix_re();
    if let Some(gdir) = game_dir {
        if let Some(vfile) = find_path(gdir, "Version.txt").filter(|p| p.is_file()) {
            if let Ok(bytes) = fs::read(&vfile) {
                let raw = String::from_utf8_lossy(&bytes);
                if let Some(cap) = prefix_re.captures(raw.trim()) {
                    return cap[1].to_string();
                }
            }
        }
    }
    if let Some(cfg_ver) = mods_config_version {
        if let Some(cap) = prefix_re.captures(cfg_ver.trim()) {
            return cap[1].to_string();
        }
    }
    let dir_re = version_dir_re();
    for m in mods {
        for version in m.supported_versions.iter().rev() {
            if dir_re.is_match(version) {
                return version.clone();
            }
        }
    }
    "1.6".to_string()
}
