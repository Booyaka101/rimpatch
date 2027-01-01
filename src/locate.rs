use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::xmlutil::find_path;

pub const APP_ID: &str = "294100";
pub const GAME_ENV: &str = "RIMWORLD_DIR";
pub const CONFIG_ENV: &str = "RIMWORLD_CONFIG_DIR";
pub const OFF_ENV: &str = "RIMPATCH_NO_AUTODETECT";

fn vdf_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""path"\s+"([^"]+)""#).expect("valid vdf regex"))
}

pub fn autodetect_disabled() -> bool {
    let val = env::var(OFF_ENV).unwrap_or_default();
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    )
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = env::var("USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile);
            }
        }
        if let (Ok(drive), Ok(path)) = (env::var("HOMEDRIVE"), env::var("HOMEPATH")) {
            return PathBuf::from(format!("{drive}{path}"));
        }
        if let Ok(home) = env::var("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home);
            }
        }
        PathBuf::from(".")
    }
    #[cfg(not(windows))]
    {
        env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
    }
}

const GAME_CONTENT_PREFIXES: &[&[&str]] = &[
    &[],
    &["Contents", "Resources"],
    &["Contents"],
    &["RimWorldMac.app", "Contents", "Resources"],
    &["RimWorldMac.app", "Contents"],
];

fn resolve_game_entry(
    game_dir: &Path,
    leaf: &str,
    accept: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    for prefix in GAME_CONTENT_PREFIXES {
        let mut parent = game_dir.to_path_buf();
        let mut ok = true;
        for segment in *prefix {
            match find_path(&parent, segment) {
                Some(next) if next.is_dir() => parent = next,
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            if let Some(found) = find_path(&parent, leaf).filter(|p| accept(p)) {
                return Some(found);
            }
        }
    }
    None
}

pub fn resolve_data_dir(game_dir: &Path) -> Option<PathBuf> {
    resolve_game_entry(game_dir, "Data", Path::is_dir)
}

pub fn resolve_version_file(game_dir: &Path) -> Option<PathBuf> {
    resolve_game_entry(game_dir, "Version.txt", Path::is_file)
}

pub fn linux_steam_roots_for(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".steam").join("steam"),
        home.join(".steam").join("root"),
        home.join(".local").join("share").join("Steam"),
        home.join(".var")
            .join("app")
            .join("com.valvesoftware.Steam")
            .join(".local")
            .join("share")
            .join("Steam"),
    ]
}

fn proton_config_rel() -> PathBuf {
    Path::new("steamapps")
        .join("compatdata")
        .join(APP_ID)
        .join("pfx")
        .join("drive_c")
        .join("users")
        .join("steamuser")
        .join("AppData")
        .join("LocalLow")
        .join("Ludeon Studios")
        .join("RimWorld by Ludeon Studios")
        .join("Config")
}

fn path_dedup_key(path: &Path) -> String {
    let normalized = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    normalized
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

pub fn linux_config_candidates(home: &Path, libraries: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = vec![
        home.join(".config")
            .join("unity3d")
            .join("Ludeon Studios")
            .join("RimWorld by Ludeon Studios")
            .join("Config"),
        home.join(".config").join("RimWorld").join("Config"),
    ];
    let mut seen: HashSet<String> = candidates.iter().map(|p| path_dedup_key(p)).collect();
    // Deduplicate on the library root too so symlinked roots collapse before compatdata exists.
    let mut seen_libs: HashSet<String> = HashSet::new();
    let proton_rel = proton_config_rel();
    let mut push_lib = |library: &Path| {
        if !seen_libs.insert(path_dedup_key(library)) {
            return;
        }
        let path = library.join(&proton_rel);
        if seen.insert(path_dedup_key(&path)) {
            candidates.push(path);
        }
    };
    for library in libraries {
        push_lib(library);
    }
    // Keep default ~/.steam/steam in the search list even when not present on disk.
    push_lib(&home.join(".steam").join("steam"));
    candidates
}

pub fn steam_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut roots = vec![
            PathBuf::from(
                env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into()),
            )
            .join("Steam"),
            PathBuf::from(env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into()))
                .join("Steam"),
        ];
        if let Some(reg_root) = steam_root_from_registry() {
            roots.push(reg_root);
        }
        roots
    }
    #[cfg(target_os = "macos")]
    {
        vec![home_dir()
            .join("Library")
            .join("Application Support")
            .join("Steam")]
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        linux_steam_roots_for(&home_dir())
    }
}

#[cfg(windows)]
fn steam_root_from_registry() -> Option<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let keys = [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam"),
    ];
    for (hive, subkey) in keys {
        let root = RegKey::predef(hive);
        let Ok(handle) = root.open_subkey(subkey) else {
            continue;
        };
        for name in ["SteamPath", "InstallPath"] {
            if let Ok(value) = handle.get_value::<String, _>(name) {
                if !value.is_empty() {
                    // Registry SteamPath uses forward slashes; normalize so dedup matches default Steam roots.
                    return Some(PathBuf::from(value.replace('/', "\\")));
                }
            }
        }
    }
    None
}

pub fn steam_libraries_from(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut remember = |path: PathBuf| {
        #[cfg(windows)]
        let path = PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        let key = path.to_string_lossy().to_ascii_lowercase();
        if !seen.contains(&key) && path.is_dir() {
            seen.insert(key);
            libraries.push(path);
        }
    };

    let re = vdf_path_re();
    for root in roots {
        remember(root.clone());
        let manifests = [
            root.join("steamapps").join("libraryfolders.vdf"),
            root.join("config").join("libraryfolders.vdf"),
        ];
        for manifest in manifests {
            if !manifest.is_file() {
                continue;
            }
            let Ok(bytes) = fs::read(&manifest) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            for cap in re.captures_iter(&text) {
                let raw = cap[1].replace("\\\\", "\\");
                remember(PathBuf::from(raw));
            }
        }
    }
    libraries
}

pub fn steam_libraries() -> Vec<PathBuf> {
    steam_libraries_from(&steam_roots())
}

pub fn looks_like_game(path: &Path) -> bool {
    let Some(data) = resolve_data_dir(path) else {
        return false;
    };
    if find_path(&data, "Core").is_some_and(|p| p.is_dir()) {
        return true;
    }
    let Ok(entries) = fs::read_dir(&data) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let p = entry.path();
        p.is_dir() && p.join("About").join("About.xml").exists()
    })
}

pub fn game_candidates_with(libraries: &[PathBuf], home: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(override_dir) = env::var(GAME_ENV) {
        if !override_dir.is_empty() {
            candidates.push(PathBuf::from(override_dir));
        }
    }

    for library in libraries {
        let common = library.join("steamapps").join("common");
        candidates.push(common.join("RimWorld"));
        candidates.push(common.join("RimWorld").join("RimWorldMac.app"));
    }

    #[cfg(windows)]
    {
        let _ = home;
        for drive in ["C:", "D:", "E:"] {
            candidates.push(PathBuf::from(format!("{drive}\\GOG Games\\RimWorld")));
            candidates.push(PathBuf::from(format!("{drive}\\Games\\RimWorld")));
            candidates.push(PathBuf::from(format!("{drive}\\RimWorld")));
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/Applications/RimWorld.app"));
        candidates.push(home.join("Applications").join("RimWorld.app"));
        candidates.push(
            home.join("Library")
                .join("Application Support")
                .join("RimWorld"),
        );
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        candidates.push(home.join("GOG Games").join("RimWorld"));
        candidates.push(home.join("games").join("rimworld"));
        candidates.push(PathBuf::from("/opt/RimWorld"));
    }

    candidates
}

pub fn game_candidates() -> Vec<PathBuf> {
    game_candidates_with(&steam_libraries(), &home_dir())
}

fn first_confirmed<F>(candidates: Vec<PathBuf>, confirm: F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    if autodetect_disabled() {
        return None;
    }
    candidates.into_iter().find(|candidate| confirm(candidate))
}

pub fn find_game() -> Option<PathBuf> {
    first_confirmed(game_candidates(), |p| p.is_dir() && looks_like_game(p))
}

pub fn config_candidates_with_libraries(home: &Path, libraries: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(override_dir) = env::var(CONFIG_ENV) {
        if !override_dir.is_empty() {
            candidates.push(PathBuf::from(override_dir));
        }
    }

    #[cfg(windows)]
    {
        let _ = libraries;
        candidates.push(
            home.join("AppData")
                .join("LocalLow")
                .join("Ludeon Studios")
                .join("RimWorld by Ludeon Studios")
                .join("Config"),
        );
    }
    #[cfg(target_os = "macos")]
    {
        let _ = libraries;
        let support = home.join("Library").join("Application Support");
        candidates.push(support.join("RimWorld").join("Config"));
        candidates.push(
            support
                .join("Ludeon Studios")
                .join("RimWorld by Ludeon Studios")
                .join("Config"),
        );
        candidates.push(
            support
                .join("unity.Ludeon Studios.RimWorld by Ludeon Studios")
                .join("Config"),
        );
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        candidates.extend(linux_config_candidates(home, libraries));
    }

    candidates
}

pub fn config_candidates_with(home: &Path) -> Vec<PathBuf> {
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let libraries = steam_libraries_from(&linux_steam_roots_for(home));
    #[cfg(not(all(not(windows), not(target_os = "macos"))))]
    let libraries: Vec<PathBuf> = Vec::new();
    config_candidates_with_libraries(home, &libraries)
}

pub fn config_candidates() -> Vec<PathBuf> {
    config_candidates_with_libraries(&home_dir(), &steam_libraries())
}

pub fn find_mods_config() -> Option<PathBuf> {
    let files = config_candidates()
        .into_iter()
        .map(|folder| folder.join("ModsConfig.xml"))
        .collect();
    first_confirmed(files, |p| p.is_file())
}
