use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use rimpatch::baseline;
use rimpatch::discover::{
    expand_mod_paths, order_by_declared_rules, read_mod, resolve_load_order, Dependency,
    LoadFolder, Mod,
};
use rimpatch::engine::{build_priors, check, Report};
use rimpatch::locate;
use rimpatch::operations::{lookup_framework_spec, parse_operation, Context};
use rimpatch::xml_dom::Document;
use rimpatch::xmlutil::normalise_package_id;
use rimpatch::xpath;
use tempfile::TempDir;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rimpatch"))
}

fn run_cli(args: &[&str], cwd: Option<&Path>) -> (i32, String, String) {
    let mut cmd = Command::new(bin_path());
    cmd.args(args);
    cmd.env(locate::OFF_ENV, "1");
    cmd.env_remove("NO_COLOR");
    cmd.env_remove(locate::GAME_ENV);
    cmd.env_remove(locate::CONFIG_ENV);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let output = cmd.output().expect("rimpatch binary runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_fixtures(names: &[&str], strict: bool, warnings: bool) -> Report {
    let paths: Vec<PathBuf> = names.iter().map(|n| fixtures_dir().join(n)).collect();
    let mods = expand_mod_paths(&paths).expect("fixture mods load");
    let order = resolve_load_order(mods, None, false);
    check(&order, "1.6", strict, warnings)
}

fn make_mod(
    root: &Path,
    package_id: &str,
    name: &str,
    defs: &[(&str, &str)],
    patches: &[(&str, &str)],
) -> PathBuf {
    fs::create_dir_all(root.join("About")).unwrap();
    fs::write(
        root.join("About").join("About.xml"),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ModMetaData><packageId>{package_id}</packageId><name>{name}</name></ModMetaData>\n"
        ),
    )
    .unwrap();
    if !defs.is_empty() {
        let defs_dir = root.join("Defs");
        fs::create_dir_all(&defs_dir).unwrap();
        for (fname, body) in defs {
            fs::write(defs_dir.join(fname), body).unwrap();
        }
    }
    if !patches.is_empty() {
        let patches_dir = root.join("Patches");
        fs::create_dir_all(&patches_dir).unwrap();
        for (fname, body) in patches {
            fs::write(patches_dir.join(fname), body).unwrap();
        }
    }
    root.to_path_buf()
}

fn fake_install(root: &Path) -> PathBuf {
    let core = root.join("Data").join("Core");
    make_mod(
        &core,
        "Ludeon.RimWorld",
        "Core",
        &[(
            "Stats.xml",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Defs>\n  <StatDef>\n    <defName>Flammability</defName>\n    <category>BasicsNonPawn</category>\n  </StatDef>\n</Defs>\n",
        )],
        &[],
    );
    fs::write(root.join("Version.txt"), "1.6.4871 rev590\n").unwrap();
    root.to_path_buf()
}

fn make_synthetic_mod(
    package_id: &str,
    official: bool,
    after: &[&str],
    before: &[&str],
    deps: &[&str],
) -> Mod {
    Mod {
        path: PathBuf::from(package_id),
        package_id: package_id.to_string(),
        name: package_id.to_string(),
        author: String::new(),
        supported_versions: Vec::new(),
        dependencies: deps
            .iter()
            .map(|d| Dependency {
                package_id: (*d).to_string(),
                display_name: (*d).to_string(),
            })
            .collect(),
        load_after: after.iter().map(|s| normalise_package_id(s)).collect(),
        load_before: before.iter().map(|s| normalise_package_id(s)).collect(),
        load_folders: Default::default(),
        official,
        about_problem: None,
    }
}

#[test]
fn semantics_fixture_suite() {
    let clean = run_fixtures(&["base", "patcher"], false, true);
    assert!(clean.ok());
    assert_eq!(clean.operations_checked, 2);

    let miss = run_fixtures(&["patcher"], false, true);
    assert_eq!(miss.findings.len(), 2);
    let first = &miss.findings[0];
    assert_eq!(first.kind, "no-match");
    assert_eq!(first.rel_path, "Patches/Stats.xml");
    assert_eq!(first.line, 6);
    assert_eq!(first.op_class, "PatchOperationAdd");
    assert_eq!(first.xpath, r#"Defs/StatDef[defName="Flammability"]"#);
    assert_eq!(first.message, "matched 0 nodes");
    assert_eq!(first.mod_id, "Example.Patcher");
    let diag = first.diagnosis.as_ref().unwrap();
    assert_eq!(diag.prefix, "Defs");
    assert_eq!(diag.matched, 1);
    assert_eq!(
        diag.line(),
        r#"deepest match: Defs (1 node) - no StatDef with defName="Flammability" among active mods"#
    );

    let seq = run_fixtures(&["base", "sequence"], false, true);
    assert_eq!(seq.findings.len(), 1);
    assert_eq!(seq.findings[0].line, 11);
    assert_eq!(
        seq.findings[0].chain,
        "PatchOperationSequence > PatchOperationAdd"
    );
    assert_eq!(
        seq.findings[0].skipped,
        vec![("PatchOperationAdd".to_string(), 17)]
    );

    assert!(run_fixtures(&["base", "findmod"], false, true).ok());
    assert!(run_fixtures(&["base", "conditional"], false, true).ok());
    assert!(run_fixtures(&["base", "always"], false, true).ok());

    let strict_always = run_fixtures(&["base", "always"], true, true);
    assert_eq!(strict_always.findings.len(), 1);
    assert_eq!(strict_always.findings[0].suppressed_by, "success=Always");
    assert_eq!(strict_always.findings[0].line, 3);

    let gated = run_fixtures(&["base", "gated"], false, true);
    assert!(gated.ok());
    assert_eq!(gated.operations_checked, 1);
    assert_eq!(gated.gated_nodes, 2);

    let lf = run_fixtures(&["base", "loadfolders"], false, true);
    assert!(lf.ok());
    assert_eq!(lf.operations_checked, 2);

    let ops = run_fixtures(&["base", "ops"], false, true);
    assert!(ops.ok(), "unexpected findings: {:?}", ops.findings);

    let dupe = run_fixtures(&["base", "dupe"], false, true);
    assert!(dupe.ok());
    assert_eq!(
        dupe.warnings
            .iter()
            .filter(|w| w.kind == "duplicate-defname")
            .count(),
        1
    );

    let empty = run_fixtures(&["empty"], false, true);
    assert!(empty.ok());
    assert_eq!(empty.operations_checked, 0);
}

#[test]
fn edge_cases_broken_fixture() {
    let report = run_fixtures(&["broken"], false, true);
    let parse_errors: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "parse-error")
        .collect();
    assert_eq!(parse_errors.len(), 1);
    assert_eq!(parse_errors[0].rel_path, "Defs/Malformed.xml");
    assert!(parse_errors[0].line > 0);
    assert_eq!(report.defs_loaded, 1);

    let bad_xpath: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "bad-xpath")
        .collect();
    assert_eq!(bad_xpath.len(), 1);
    assert_eq!(bad_xpath[0].xpath, "Defs/StatDef[defName=");

    let unknown: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == "unknown-operation")
        .collect();
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].op_class, "PatchOperationsequence");
    assert_eq!(
        report
            .unknown_classes
            .get("SomeMod.PatchOperationCustomThing"),
        Some(&1)
    );
}

#[test]
fn load_order_rules_and_modsconfig() {
    let mods = vec![
        make_synthetic_mod("b.later", false, &[], &[], &["a.earlier"]),
        make_synthetic_mod("a.earlier", false, &[], &[], &[]),
    ];
    let (ordered, cyclic) = order_by_declared_rules(mods);
    let ids: Vec<&str> = ordered.iter().map(|m| m.package_id.as_str()).collect();
    assert_eq!(ids, vec!["a.earlier", "b.later"]);
    assert!(cyclic.is_empty());

    // Harmony loadBefore Ludeon.RimWorld must beat official content without deadlock.
    let harmony_mods = vec![
        make_synthetic_mod("ludeon.rimworld", true, &[], &[], &[]),
        make_synthetic_mod(
            "ludeon.rimworld.anomaly",
            true,
            &["ludeon.rimworld"],
            &[],
            &[],
        ),
        make_synthetic_mod("brrainz.harmony", false, &[], &["ludeon.rimworld"], &[]),
        make_synthetic_mod("some.mod", false, &[], &[], &[]),
    ];
    let (ordered, cyclic) = order_by_declared_rules(harmony_mods);
    assert!(cyclic.is_empty());
    assert_eq!(ordered[0].package_id, "brrainz.harmony");

    // Genuine cycle must not strand independent mods.
    let cyc_mods = vec![
        make_synthetic_mod("a.one", false, &["b.two"], &[], &[]),
        make_synthetic_mod("b.two", false, &["a.one"], &[], &[]),
        make_synthetic_mod("c.independent", false, &[], &[], &[]),
    ];
    let (ordered, cyclic) = order_by_declared_rules(cyc_mods);
    assert_eq!(ordered.len(), 3);
    assert!(!cyclic.is_empty());

    // Mods outside ModsConfig are still ordered by declared rules.
    let cfg_mods = vec![
        make_synthetic_mod("z.dependent", false, &["a.provider"], &[], &[]),
        make_synthetic_mod("a.provider", false, &[], &[], &[]),
        make_synthetic_mod("in.config", false, &[], &[], &[]),
    ];
    let active = vec!["in.config".to_string()];
    let order = resolve_load_order(cfg_mods, Some(&active), true);
    let ids: Vec<&str> = order.mods.iter().map(|m| m.package_id.as_str()).collect();
    assert_eq!(ids, vec!["in.config", "a.provider", "z.dependent"]);
    assert_eq!(order.inactive, vec!["a.provider", "z.dependent"]);

    // Suffix normalization and LoadFolder AND/OR semantics.
    assert_eq!(normalise_package_id("Author.Mod_steam"), "author.mod");
    assert_eq!(normalise_package_id("Author.Mod_copy"), "author.mod");
    let lf = LoadFolder {
        folder: "X".into(),
        if_mod_active: vec![],
        if_mod_not_active: vec![],
        if_mod_active_all: vec!["a".into(), "b".into()],
        if_mod_not_active_all: vec![],
    };
    assert!(!lf.should_load(&HashSet::from(["a".to_string()])));
    assert!(lf.should_load(&HashSet::from(["a".to_string(), "b".to_string()])));

    let subject = read_mod(&fixtures_dir().join("loadfolders"));
    let active_set = HashSet::from([
        "example.base".to_string(),
        "example.loadfolders".to_string(),
    ]);
    let names: Vec<String> = subject
        .content_folders(&active_set, "1.6")
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["loadfolders", "WithBase"]);
}

#[test]
fn framework_operations_ce_and_vef() {
    assert!(lookup_framework_spec("CombatExtended.PatchOperationMakeGunCECompatible").is_some());
    assert!(lookup_framework_spec("VFECore.PatchOperationAddOrReplace").is_some());
    assert!(lookup_framework_spec("VEF.PatchOperationFindModAll").is_some());

    let tmp = TempDir::new().unwrap();
    let base = make_mod(
        &tmp.path().join("Base"),
        "Example.Weapons",
        "Example Weapons",
        &[(
            "Weapons.xml",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Defs>\n  <ThingDef><defName>Gun_AssaultRifle</defName><statBases><Mass>3.5</Mass></statBases></ThingDef>\n</Defs>\n",
        )],
        &[],
    );
    let extra = make_mod(
        &tmp.path().join("Extra"),
        "Example.Extra",
        "Example Extra",
        &[],
        &[],
    );
    let patcher = make_mod(
        &tmp.path().join("Patcher"),
        "Example.Patcher",
        "Patcher",
        &[],
        &[(
            "Ops.xml",
            r#"<?xml version="1.0" encoding="utf-8"?>
<Patch>
  <Operation Class="CombatExtended.PatchOperationMakeGunCECompatible">
    <defName>Gun_AssaultRifle</defName>
    <statBases><Mass>3.4</Mass><Bulk>10.0</Bulk></statBases>
    <Properties><verbClass>CombatExtended.Verb_ShootCE</verbClass><range>55</range></Properties>
    <AmmoUser><magazineSize>30</magazineSize></AmmoUser>
    <FireModes><aimedBurstShotCount>3</aimedBurstShotCount></FireModes>
    <weaponTags><li>CE_AI_AR</li></weaponTags>
  </Operation>
  <Operation Class="VFECore.PatchOperationFindModAll">
    <mods><li>Example Weapons</li><li>Example Extra</li></mods>
    <match Class="VFECore.PatchOperationAddOrReplace">
      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>
      <value><Mass>4.2</Mass><MarketValue>600</MarketValue></value>
    </match>
  </Operation>
  <Operation Class="PatchOperationTest">
    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases[Mass="4.2" and MarketValue="600"]</xpath>
  </Operation>
  <Operation Class="CombatExtended.PatchOperationLoadAmmoSet">
    <ammoSet>AmmoSet_556</ammoSet>
  </Operation>
</Patch>"#,
        )],
    );

    let mods = expand_mod_paths(&[base, extra, patcher]).unwrap();
    let order = resolve_load_order(mods, None, false);
    let report = check(&order, "1.6", false, true);
    assert!(report.ok(), "findings: {:?}", report.findings);
    assert_eq!(
        report
            .unknown_classes
            .get("CombatExtended.PatchOperationLoadAmmoSet"),
        Some(&1)
    );
    assert_eq!(
        report.def_patchers.get("Gun_AssaultRifle"),
        Some(&vec!["example.patcher".to_string()])
    );
}

#[test]
fn rename_synthesis_bijective_and_verification_gate() {
    let tmp = TempDir::new().unwrap();
    let base = make_mod(
        &tmp.path().join("Base"),
        "Example.Base",
        "Base",
        &[(
            "Weapons.xml",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Defs>\n  <ThingDef ExistingAttr=\"yes\"><defName>Gun_AssaultRifleV2</defName><statBases><Mass>3.5</Mass></statBases></ThingDef>\n  <ThingDef><defName>Apparel_FlakVest</defName><statBases><Mass>4.0</Mass></statBases></ThingDef>\n</Defs>\n",
        )],
        &[],
    );
    let patcher = make_mod(
        &tmp.path().join("Patcher"),
        "Example.Patcher",
        "Patcher",
        &[],
        &[(
            "P.xml",
            r#"<?xml version="1.0" encoding="utf-8"?>
<Patch>
  <Operation Class="PatchOperationAdd">
    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>
    <value><AccuracyTouch>0.75</AccuracyTouch></value>
  </Operation>
  <Operation Class="PatchOperationAttributeAdd">
    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>
    <attribute>ExistingAttr</attribute>
    <value>no</value>
  </Operation>
</Patch>"#,
        )],
    );

    let mods = expand_mod_paths(&[base.clone(), patcher]).unwrap();
    let order = resolve_load_order(mods, None, false);
    let report = check(&order, "1.6", false, true);
    assert_eq!(report.findings.len(), 2);
    // Only the first op passes the sandbox verification gate; AttributeAdd fails because ExistingAttr exists.
    assert_eq!(report.synthesized_fixes.len(), 1);
    let fix = &report.synthesized_fixes[0];
    assert!(fix.verified);
    assert_eq!(fix.old_def_name, "Gun_AssaultRifle");
    assert_eq!(fix.new_def_name, "Gun_AssaultRifleV2");
    assert_eq!(fix.matched, 1);

    // Re-parse emitted patch_xml and apply against base defs.
    let op_doc = Arc::new(Document::parse_str(&fix.patch_xml).unwrap());
    let op_root = op_doc.root_element().unwrap();
    let base_doc =
        Document::parse_bytes(&fs::read(base.join("Defs").join("Weapons.xml")).unwrap()).unwrap();
    let base_root = base_doc.root_element().unwrap();
    let mut ctx = Context::new(base_doc, base_root, HashSet::new(), HashSet::new());
    let mut op = parse_operation(op_doc, op_root, Path::new("fix.xml"), "fix.xml", &[]);
    let out = op.apply(&mut ctx);
    assert!(out.effective_ok && out.worker_ok);
    let expr =
        xpath::compile(r#"/Defs/ThingDef[defName="Gun_AssaultRifleV2"]/statBases/AccuracyTouch"#)
            .unwrap();
    assert_eq!(xpath::evaluate(&ctx.doc, &expr, "").unwrap().len(), 1);
}

#[test]
fn priors_ranking_and_cli_baseline_lifecycle() {
    let tmp = TempDir::new().unwrap();
    let game = fake_install(&tmp.path().join("RimWorld"));
    let mod_a = make_mod(
        &tmp.path().join("ModA"),
        "Mod.A",
        "Mod A",
        &[(
            "D.xml",
            "<Defs><ThingDef><defName>Shared</defName></ThingDef></Defs>",
        )],
        &[],
    );
    let mod_b = make_mod(
        &tmp.path().join("ModB"),
        "Mod.B",
        "Mod B",
        &[(
            "D.xml",
            "<Defs><ThingDef><defName>Shared</defName></ThingDef></Defs>",
        )],
        &[(
            "P.xml",
            r#"<Patch><Operation Class="PatchOperationAdd"><xpath>Defs/ThingDef[defName="MissingGun"]</xpath><value><A>1</A></value></Operation></Patch>"#,
        )],
    );

    let mods = expand_mod_paths(&[game.join("Data").join("Core"), mod_a, mod_b]).unwrap();
    let mut mods = mods;
    mods[0].official = true;
    let order = resolve_load_order(mods, None, false);
    let report = check(&order, "1.6", false, true);
    let priors = build_priors(&report);
    assert_eq!(priors.schema_version, 1);
    assert_eq!(priors.producer, "rimpatch");
    assert_eq!(priors.suspect_package_ids, vec!["mod.b", "mod.a"]);

    // Baseline fingerprint survives line shift via CLI.
    let shifting = tmp.path().join("shifting");
    let patch_file = shifting.join("Patches").join("P.xml");
    make_mod(
        &shifting,
        "Example.Shift",
        "Shift",
        &[],
        &[(
            "P.xml",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Patch>\n  <Operation Class=\"PatchOperationAdd\">\n    <xpath>Defs/StatDef[defName=\"Nope\"]</xpath>\n    <value><a>1</a></value>\n  </Operation>\n</Patch>\n",
        )],
    );
    let record = tmp.path().join("base.json");
    let (code, stdout, _) = run_cli(
        &[
            "check",
            "--mods",
            shifting.to_str().unwrap(),
            "--write-baseline",
            record.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code, 0);
    assert!(stdout.contains("wrote 1 finding(s)"));
    assert_eq!(baseline::load(&record).unwrap().len(), 1);

    fs::write(
        &patch_file,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Patch>\n  <!-- moved -->\n  <Operation Class=\"PatchOperationAdd\">\n    <xpath>Defs/StatDef[defName=\"Nope\"]</xpath>\n    <value><a>1</a></value>\n  </Operation>\n</Patch>\n",
    )
    .unwrap();
    let (code2, stdout2, _) = run_cli(
        &[
            "check",
            "--mods",
            shifting.to_str().unwrap(),
            "--baseline",
            record.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code2, 0);
    assert!(stdout2.contains("1 accepted by the baseline"));
}

#[test]
fn locate_vdf_and_version_flag() {
    let tmp = TempDir::new().unwrap();
    let steam = tmp.path().join("Steam");
    fs::create_dir_all(steam.join("steamapps")).unwrap();
    let other = tmp.path().join("SecondDrive");
    fs::create_dir_all(&other).unwrap();
    let vdf = format!(
        "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
        steam.to_string_lossy().replace('\\', "\\\\"),
        other.to_string_lossy().replace('\\', "\\\\")
    );
    fs::write(steam.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
    let libs = locate::steam_libraries_from(std::slice::from_ref(&steam));
    assert!(libs.contains(&steam));
    assert!(libs.contains(&other));

    let (code, stdout, _) = run_cli(&["--version"], None);
    assert_eq!(code, 0);
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn duplicate_defnames_same_relpath_and_line_preserve_deterministic_load_order() {
    let tmp = TempDir::new().unwrap();
    let def_xml = "<Defs>\n  <StatDef><defName>SameName</defName></StatDef>\n</Defs>\n";
    let mod_a = make_mod(
        &tmp.path().join("ModA"),
        "Example.First",
        "First",
        &[("Shared.xml", def_xml)],
        &[],
    );
    let mod_b = make_mod(
        &tmp.path().join("ModB"),
        "Example.Second",
        "Second",
        &[("Shared.xml", def_xml)],
        &[],
    );
    let mods = expand_mod_paths(&[mod_a, mod_b]).unwrap();
    let order = resolve_load_order(mods, None, false);
    let report = check(&order, "1.6", false, true);
    assert_eq!(report.warnings.len(), 1);
    assert_eq!(report.warnings[0].mod_id, "Example.First");
    assert_eq!(
        report.warnings[0].related,
        vec!["Example.Second:Defs/Shared.xml:2".to_string()]
    );
}
