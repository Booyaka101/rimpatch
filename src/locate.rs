use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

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
        let home = home_dir();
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
    let data = path.join("Data");
    if !data.is_dir() {
        return false;
    }
    if data.join("Core").is_dir() {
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

pub fn config_candidates_with(home: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(override_dir) = env::var(CONFIG_ENV) {
        if !override_dir.is_empty() {
            candidates.push(PathBuf::from(override_dir));
        }
    }

    #[cfg(windows)]
    {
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
        candidates.push(
            home.join(".config")
                .join("unity3d")
                .join("Ludeon Studios")
                .join("RimWorld by Ludeon Studios")
                .join("Config"),
        );
        candidates.push(home.join(".config").join("RimWorld").join("Config"));
        candidates.push(
            home.join(".steam")
                .join("steam")
                .join("steamapps")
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
                .join("Config"),
        );
    }

    candidates
}

pub fn config_candidates() -> Vec<PathBuf> {
    config_candidates_with(&home_dir())
}

pub fn find_mods_config() -> Option<PathBuf> {
    let files = config_candidates()
        .into_iter()
        .map(|folder| folder.join("ModsConfig.xml"))
        .collect();
    first_confirmed(files, |p| p.is_file())
}
