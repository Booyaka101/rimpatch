use std::collections::HashSet;
use std::env;
use std::io::{self, IsTerminal};
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::baseline;
use crate::diagnose::write_synthesized_fixes;
use crate::discover::{
    discover_game_mods, expand_mod_paths, find_sibling_dependencies_for_version, game_version,
    game_version_iter, is_mod_dir, read_mod, read_mods_config, resolve_load_order_for_version,
    LoadOrder, Mod,
};
use crate::engine::{check as run_check, write_priors};
use crate::errors::RimpatchError;
use crate::locate;
use crate::report::{render, wants_color};

pub const EXIT_OK: i32 = 0;
pub const EXIT_FINDINGS: i32 = 1;
pub const EXIT_ERROR: i32 = 2;

#[derive(Debug, Parser)]
#[command(
    name = "rimpatch",
    version,
    about = "Find RimWorld PatchOperations that no longer resolve, without launching the game.",
    long_about = "Find RimWorld PatchOperations that no longer resolve, without launching the game.\n\nWith no arguments, `rimpatch check` treats the current folder as the mod and looks for your RimWorld install automatically."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run every PatchOperation against the assembled Def tree and report what misses.
    Check(CheckArgs),
    /// Print the resolved load order, which is what `check` will run against.
    Mods(LoadOrderArgs),
    /// Show the RimWorld install and ModsConfig.xml rimpatch can find, and where it looked.
    Where,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
    Github,
    Sarif,
}

impl OutputFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
            Self::Github => "github",
            Self::Sarif => "sarif",
        }
    }
}

#[derive(Debug, Args)]
pub struct LoadOrderArgs {
    /// RimWorld install root (holding Data/ or a RimWorldMac.app bundle). Found automatically if omitted.
    #[arg(long)]
    pub game: Option<PathBuf>,

    /// Do not look for a RimWorld install. Vanilla defs will be absent.
    #[arg(long)]
    pub no_game: bool,

    /// A mod folder, or a folder of mod folders. Repeatable; order is load order.
    #[arg(long = "mods")]
    pub mod_paths: Vec<PathBuf>,

    /// Check this checkout as a mod and resolve its modDependencies from sibling folders.
    #[arg(long)]
    pub repo: Option<PathBuf>,

    /// ModsConfig.xml to take the active list and load order from, or "auto" to find it.
    #[arg(long, value_name = "PATH")]
    pub mods_config: Option<String>,

    /// Do not reorder mods by their declared loadAfter/loadBefore/modDependencies.
    #[arg(long)]
    pub no_auto_order: bool,

    /// Version used for LoadFolders and version subfolders, e.g. "1.6".
    #[arg(long)]
    pub game_version: Option<String>,
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    #[command(flatten)]
    pub load: LoadOrderArgs,

    /// Output format. github emits ::error annotations; sarif emits SARIF 2.1.0.
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub format: OutputFormat,

    /// Also report operations whose <success> mode hides the failure.
    #[arg(long)]
    pub strict: bool,

    /// Hide warnings such as duplicate defNames.
    #[arg(long)]
    pub no_warnings: bool,

    /// Always exit 0, even when there are findings.
    #[arg(long)]
    pub exit_zero: bool,

    /// Accept the findings recorded in this file, so only new ones are reported.
    #[arg(long)]
    pub baseline: Option<PathBuf>,

    /// Write the current findings to this file and exit 0.
    #[arg(long)]
    pub write_baseline: Option<PathBuf>,

    /// Write def ownership, patcher, and suspect priors JSON for rimbisect.
    #[arg(long)]
    pub export_priors: Option<PathBuf>,

    /// Write verified PatchOperationSequence rename fixes to this XML or JSON file.
    #[arg(long)]
    pub synthesize_fixes: Option<PathBuf>,
}

fn resolve_mods_config(
    value: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Option<PathBuf>, RimpatchError> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.trim().eq_ignore_ascii_case("auto") {
        let Some(found) = locate::find_mods_config() else {
            return Err(RimpatchError::new(format!(
                "could not find ModsConfig.xml automatically. Pass the path instead, or set {}. `rimpatch where` shows everywhere it looked.",
                locate::CONFIG_ENV
            )));
        };
        notes.push(format!("using ModsConfig.xml at {}", found.display()));
        return Ok(Some(found));
    }
    let path = PathBuf::from(raw);
    if !path.exists() {
        return Err(RimpatchError::new(format!(
            "ModsConfig.xml not found: {}",
            path.display()
        )));
    }
    Ok(Some(path))
}

fn build_load_order(
    args: &LoadOrderArgs,
) -> Result<(LoadOrder, String, Vec<String>), RimpatchError> {
    let mut notes: Vec<String> = Vec::new();
    let mut mods: Vec<Mod> = Vec::new();

    let config_path = resolve_mods_config(args.mods_config.as_deref(), &mut notes)?;
    let (active, config_version) = match config_path {
        Some(ref cfg) => {
            let (act, ver) = read_mods_config(cfg)?;
            (Some(act), ver)
        }
        None => (None, None),
    };

    let mut repo = args.repo.clone();
    if repo.is_none() && args.mod_paths.is_empty() {
        if let Ok(here) = env::current_dir() {
            if is_mod_dir(&here) {
                notes.push(format!(
                    "checking the current folder as a mod: {}",
                    here.display()
                ));
                repo = Some(here);
            }
        }
    }

    let explicit_game = args.game.is_some();
    let mut game = args.game.clone();
    if game.is_none() && !args.no_game {
        if let Some(found) = locate::find_game() {
            notes.push(format!("using the RimWorld install at {}", found.display()));
            game = Some(found);
        }
    }

    if let Some(ref game_dir) = game {
        mods.extend(discover_game_mods(game_dir)?);
    }

    if let Some(ref repo_dir) = repo {
        if !repo_dir.exists() {
            return Err(RimpatchError::new(format!(
                "--repo path does not exist: {}",
                repo_dir.display()
            )));
        }
        if !is_mod_dir(repo_dir) {
            return Err(RimpatchError::new(format!(
                "{} has no About/About.xml, so it is not a mod folder. Point --repo at the folder containing About/, Defs/ and Patches/.",
                repo_dir.display()
            )));
        }
        let subject = read_mod(repo_dir);
        let repo_version = args.game_version.clone().unwrap_or_else(|| {
            game_version_iter(
                game.as_deref(),
                config_version.as_deref(),
                mods.iter().chain(std::iter::once(&subject)),
            )
        });
        let mut already: HashSet<String> = mods.iter().map(Mod::key).collect();
        already.insert(subject.key());
        let (resolved, unresolved) =
            find_sibling_dependencies_for_version(repo_dir, &subject, &mut already, &repo_version);
        mods.extend(resolved);
        mods.push(subject);
        for name in unresolved {
            notes.push(format!(
                "declared dependency not found beside the checkout: {name}"
            ));
        }
    }

    if !args.mod_paths.is_empty() {
        mods.extend(expand_mod_paths(&args.mod_paths)?);
    }

    if mods.is_empty() || (!explicit_game && !mods.iter().any(|m| !m.official)) {
        return Err(RimpatchError::new(
            "nothing to check. Run rimpatch from inside a mod folder, or pass --mods, --repo or --game (see `rimpatch check --help`).",
        ));
    }

    let version = args
        .game_version
        .clone()
        .unwrap_or_else(|| game_version(game.as_deref(), config_version.as_deref(), &mods));
    let order =
        resolve_load_order_for_version(mods, active.as_deref(), !args.no_auto_order, &version);

    for package_id in &order.duplicates {
        notes.push(format!(
            "packageId given more than once, later copy ignored: {package_id}"
        ));
    }
    if !order.cyclic.is_empty() {
        let shown: Vec<&str> = order.cyclic.iter().take(5).map(String::as_str).collect();
        let ellipsis = if order.cyclic.len() > 5 { "..." } else { "" };
        notes.push(format!(
            "circular load order rules, forced an order for {}{ellipsis}",
            shown.join(", ")
        ));
    }
    if !order.inactive.is_empty() {
        let shown: Vec<&str> = order.inactive.iter().take(3).map(String::as_str).collect();
        let ellipsis = if order.inactive.len() > 3 { "..." } else { "" };
        notes.push(format!(
            "{} mod(s) are not active in ModsConfig but were checked anyway: {}{ellipsis}",
            order.inactive.len(),
            shown.join(", ")
        ));
    }

    Ok((order, version, notes))
}

pub fn run() -> i32 {
    let cli = Cli::parse();
    match cli.command {
        Command::Check(args) => run_check_cmd(args),
        Command::Mods(args) => run_mods_cmd(args),
        Command::Where => run_where_cmd(),
    }
}

fn run_check_cmd(args: CheckArgs) -> i32 {
    let result = (|| -> Result<i32, RimpatchError> {
        let (order, version, notes) = build_load_order(&args.load)?;
        let mut report = run_check(&order, &version, args.strict, !args.no_warnings);

        if let Some(ref write_path) = args.write_baseline {
            if let Some(ref priors_path) = args.export_priors {
                write_priors(priors_path, &report)?;
            }
            if let Some(ref synth_path) = args.synthesize_fixes {
                write_synthesized_fixes(synth_path, &report.synthesized_fixes)?;
            }
            let written = baseline::write(write_path, &report.findings)?;
            for note in &notes {
                eprintln!("rimpatch: note: {note}");
            }
            println!(
                "wrote {written} finding(s) to {}. Commit it, then pass --baseline to report only what is new.",
                write_path.display()
            );
            return Ok(EXIT_OK);
        }

        if let Some(ref baseline_path) = args.baseline {
            let known = baseline::load(baseline_path)?;
            let (reported, accepted, stale) = baseline::apply(report.findings, &known);
            report.findings = reported;
            report.baselined = accepted;
            report.stale_baseline = stale;
            report.synthesized_fixes = report
                .findings
                .iter()
                .filter_map(|f| f.suggested_fix.clone())
                .collect();
        }

        if let Some(ref priors_path) = args.export_priors {
            write_priors(priors_path, &report)?;
        }
        if let Some(ref synth_path) = args.synthesize_fixes {
            write_synthesized_fixes(synth_path, &report.synthesized_fixes)?;
        }

        for note in &notes {
            eprintln!("rimpatch: note: {note}");
        }

        let fmt = args.format.as_str();
        let output = render(
            &report,
            fmt,
            !args.no_warnings,
            wants_color(fmt, io::stdout().is_terminal()),
            !args.load.no_game,
        );
        println!("{output}");

        if args.exit_zero || report.ok() {
            Ok(EXIT_OK)
        } else {
            Ok(EXIT_FINDINGS)
        }
    })();

    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("rimpatch: {err}");
            EXIT_ERROR
        }
    }
}

fn run_mods_cmd(args: LoadOrderArgs) -> i32 {
    let (order, version, notes) = match build_load_order(&args) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("rimpatch: {err}");
            return EXIT_ERROR;
        }
    };

    for note in &notes {
        eprintln!("rimpatch: note: {note}");
    }

    println!("game version {version}");
    let active = order.active_ids();
    for (idx, m) in order.mods.iter().enumerate() {
        let folders = m.content_folders(&active, &version);
        let suffix = if m.official { " [official]" } else { "" };
        println!("{:3}. {}{suffix}  {}", idx + 1, m.package_id, m.name);
        for folder in folders {
            println!("       {}", folder.display());
        }
    }
    for missing in &order.missing {
        println!("     active but not found on disk: {missing}");
    }
    EXIT_OK
}

fn run_where_cmd() -> i32 {
    let game = locate::find_game();
    match &game {
        Some(p) => println!("RimWorld install : {}", p.display()),
        None => println!("RimWorld install : not found"),
    }
    let config = locate::find_mods_config();
    match &config {
        Some(p) => println!("ModsConfig.xml   : {}", p.display()),
        None => println!("ModsConfig.xml   : not found"),
    }

    let libraries = locate::steam_libraries();
    println!("\nSteam libraries:");
    if libraries.is_empty() {
        println!("  none found");
    } else {
        for lib in &libraries {
            println!("  {}", lib.display());
        }
    }

    if game.is_none() {
        println!("\nLooked for the install in:");
        for candidate in locate::game_candidates() {
            println!("  {}", candidate.display());
        }
        println!("\nSet {} to point at it directly.", locate::GAME_ENV);
    }
    if config.is_none() {
        println!("\nLooked for the config in:");
        for candidate in locate::config_candidates() {
            println!("  {}", candidate.display());
        }
        println!("\nSet {} to point at that folder.", locate::CONFIG_ENV);
    }
    EXIT_OK
}
