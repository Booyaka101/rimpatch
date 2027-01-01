use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use rimpatch::baseline;
use rimpatch::discover::{
    discover_game_mods, expand_mod_paths, find_sibling_dependencies_for_version, game_version,
    order_by_declared_rules, order_by_declared_rules_for_version, read_mod, resolve_load_order,
    resolve_load_order_for_version, unsatisfied_dependencies_for_version, Dependency, LoadFolder,
    Mod,
};
use rimpatch::engine::{build_priors, check, Finding, Report};
use rimpatch::locate;
use rimpatch::operations::{lookup_framework_spec, parse_operation, Context};
use rimpatch::report;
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
    let about_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ModMetaData><packageId>{package_id}</packageId><name>{name}</name></ModMetaData>\n"
    );
    make_mod_with_about(root, &about_xml, defs, patches)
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
        dependencies: deps
            .iter()
            .map(|d| Dependency {
                package_id: (*d).to_string(),
                display_name: (*d).to_string(),
                alternative_package_ids: Vec::new(),
            })
            .collect(),
        load_after: after.iter().map(|s| normalise_package_id(s)).collect(),
        load_before: before.iter().map(|s| normalise_package_id(s)).collect(),
        official,
        ..Mod::default()
    }
}

fn make_mod_with_about(
    root: &Path,
    about_xml: &str,
    defs: &[(&str, &str)],
    patches: &[(&str, &str)],
) -> PathBuf {
    fs::create_dir_all(root.join("About")).unwrap();
    fs::write(root.join("About").join("About.xml"), about_xml).unwrap();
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

#[test]
fn byversion_empty_override_and_case_insensitivity() {
    let tmp = TempDir::new().unwrap();
    let about = r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>MultiVer</name>
  <packageId>Example.MultiVer</packageId>
  <supportedVersions>
    <li>1.5</li>
    <li>1.6</li>
    <li>1.7</li>
  </supportedVersions>
  <modDependencies>
    <li>
      <packageId>Legacy.Required</packageId>
      <displayName>Legacy Required</displayName>
    </li>
  </modDependencies>
  <ModDependenciesByVersion>
    <v1.5>
      <li>
        <PackageId>UnlimitedHugs.HugsLib</PackageId>
        <DisplayName>HugsLib</DisplayName>
      </li>
    </v1.5>
    <V1.6 />
    <v1.7>
      <LI>
        <packageId>Framework.V17</packageId>
        <displayName>Framework 1.7</displayName>
        <AlternativePackageIds>
          <LI>Framework.V17.Fork_steam</LI>
          <li>Framework.V17.Alt_copy</li>
        </AlternativePackageIds>
      </LI>
    </v1.7>
  </ModDependenciesByVersion>
  <loadAfter>
    <li>unversioned.after</li>
  </loadAfter>
  <forceLoadAfter>
    <li>unversioned.force.after</li>
  </forceLoadAfter>
  <LoadAfterByVersion>
    <V1.6>
      <li>v16.after</li>
    </V1.6>
    <v1.7 />
  </LoadAfterByVersion>
  <forceLoadAfterByVersion>
    <v1.7>
      <li>v17.force.after</li>
    </v1.7>
  </forceLoadAfterByVersion>
  <loadBefore>
    <li>unversioned.before</li>
  </loadBefore>
  <forceLoadBefore>
    <li>unversioned.force.before</li>
  </forceLoadBefore>
  <loadBeforeByVersion>
    <v1.6>
      <li>Ludeon.RimWorld</li>
    </v1.6>
  </loadBeforeByVersion>
  <forceLoadBeforeByVersion>
    <v1.6 />
  </forceLoadBeforeByVersion>
</ModMetaData>
"#;
    let dir = make_mod_with_about(&tmp.path().join("MultiVer"), about, &[], &[]);
    let m = read_mod(&dir);

    // 1.4 has no *ByVersion entry -> falls back to unversioned tags.
    assert_eq!(m.effective_dependencies("1.4").len(), 1);
    assert_eq!(
        m.effective_dependencies("1.4")[0].package_id,
        "Legacy.Required"
    );
    assert_eq!(
        m.effective_load_after("1.4"),
        vec!["unversioned.after", "unversioned.force.after"]
    );
    assert_eq!(
        m.effective_load_before("1.4"),
        vec!["unversioned.before", "unversioned.force.before"]
    );

    // 1.5 uses <v1.5> dependencies.
    assert_eq!(m.effective_dependencies("1.5").len(), 1);
    assert_eq!(
        m.effective_dependencies("1.5")[0].package_id,
        "UnlimitedHugs.HugsLib"
    );

    // Empty <V1.6 /> overrides non-empty unversioned <modDependencies>.
    assert!(m.effective_dependencies("1.6").is_empty());
    // <V1.6> overrides <loadAfter> while preserving unversioned <forceLoadAfter>.
    assert_eq!(
        m.effective_load_after("1.6"),
        vec!["v16.after", "unversioned.force.after"]
    );
    // <v1.6> overrides <loadBefore> and empty <v1.6 /> clears <forceLoadBefore>.
    assert_eq!(m.effective_load_before("1.6"), vec!["ludeon.rimworld"]);

    // 1.7 resolves <v1.7> deps with normalized alternativePackageIds, empty loadAfter, and v1.7 forceLoadAfter.
    let deps_17 = m.effective_dependencies("1.7");
    assert_eq!(deps_17.len(), 1);
    assert_eq!(deps_17[0].package_id, "Framework.V17");
    assert_eq!(
        deps_17[0].alternative_package_ids,
        vec!["framework.v17.fork", "framework.v17.alt"]
    );
    assert_eq!(m.effective_load_after("1.7"), vec!["v17.force.after"]);
    // Also verify major.minor version normalization (e.g. "V1.7.4976 rev1043").
    assert_eq!(
        m.effective_load_after("V1.7.4976 rev1043"),
        vec!["v17.force.after"]
    );
}

#[test]
fn byversion_ordering_and_loadbefore_official() {
    let tmp = TempDir::new().unwrap();
    let core_dir = make_mod(
        &tmp.path().join("Core"),
        "Ludeon.RimWorld",
        "Core",
        &[],
        &[],
    );
    let harmony_dir = make_mod_with_about(
        &tmp.path().join("Harmony"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>Harmony</name>
  <packageId>brrainz.harmony</packageId>
  <loadBeforeByVersion>
    <v1.6><li>Ludeon.RimWorld</li></v1.6>
    <v1.7 />
  </loadBeforeByVersion>
</ModMetaData>"#,
        &[],
        &[],
    );
    let dep_dir = make_mod(
        &tmp.path().join("Dep"),
        "dep.framework",
        "Dep Framework",
        &[],
        &[],
    );
    let mod_dir = make_mod_with_about(
        &tmp.path().join("MyMod"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>MyMod</name>
  <packageId>my.mod</packageId>
  <forceLoadAfterByVersion>
    <v1.6><li>dep.framework</li></v1.6>
  </forceLoadAfterByVersion>
  <loadBeforeByVersion>
    <v1.7><li>dep.framework</li></v1.7>
  </loadBeforeByVersion>
</ModMetaData>"#,
        &[],
        &[],
    );

    let mut core = read_mod(&core_dir);
    core.official = true;
    let harmony = read_mod(&harmony_dir);
    let dep = read_mod(&dep_dir);
    let my_mod = read_mod(&mod_dir);

    // On 1.6: harmony loads before Core without cycle, and dep.framework loads before my.mod.
    let (ordered_16, cyclic_16) = order_by_declared_rules_for_version(
        vec![core.clone(), my_mod.clone(), dep.clone(), harmony.clone()],
        "1.6",
    );
    assert!(cyclic_16.is_empty());
    let ids_16: Vec<&str> = ordered_16.iter().map(|m| m.package_id.as_str()).collect();
    assert_eq!(ids_16[0], "brrainz.harmony");
    let pos_dep_16 = ids_16.iter().position(|&id| id == "dep.framework").unwrap();
    let pos_my_16 = ids_16.iter().position(|&id| id == "my.mod").unwrap();
    assert!(pos_dep_16 < pos_my_16);

    // On 1.7: my.mod declares loadBefore dep.framework, and harmony has empty <v1.7 /> so Core loads first.
    let (ordered_17, cyclic_17) =
        order_by_declared_rules_for_version(vec![core, dep, my_mod, harmony], "1.7");
    assert!(cyclic_17.is_empty());
    let ids_17: Vec<&str> = ordered_17.iter().map(|m| m.package_id.as_str()).collect();
    assert_eq!(ids_17[0], "Ludeon.RimWorld");
    let pos_dep_17 = ids_17.iter().position(|&id| id == "dep.framework").unwrap();
    let pos_my_17 = ids_17.iter().position(|&id| id == "my.mod").unwrap();
    assert!(pos_my_17 < pos_dep_17);
}

#[test]
fn alternative_package_ids_satisfy_order_and_resolve_siblings() {
    let tmp = TempDir::new().unwrap();
    let consumer_dir = make_mod_with_about(
        &tmp.path().join("Consumer"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>Consumer</name>
  <packageId>example.consumer</packageId>
  <modDependencies>
    <li>
      <packageId>orig.framework</packageId>
      <displayName>Original Framework</displayName>
      <alternativePackageIds>
        <li>fork.framework</li>
      </alternativePackageIds>
    </li>
  </modDependencies>
</ModMetaData>"#,
        &[],
        &[(
            "P.xml",
            r#"<Patch><Operation Class="PatchOperationAdd"><xpath>Defs/StatDef[defName="ForkStat"]</xpath><value><defaultBaseValue>2</defaultBaseValue></value></Operation></Patch>"#,
        )],
    );
    let fork_dir = make_mod(
        &tmp.path().join("ForkFramework"),
        "Fork.Framework",
        "Fork Framework",
        &[(
            "Stats.xml",
            "<Defs><StatDef><defName>ForkStat</defName></StatDef></Defs>",
        )],
        &[],
    );

    let consumer = read_mod(&consumer_dir);
    let fork = read_mod(&fork_dir);

    // Unsatisfied check treats fork.framework as satisfying orig.framework.
    assert!(
        unsatisfied_dependencies_for_version(&[consumer.clone(), fork.clone()], "1.6").is_empty()
    );
    assert_eq!(
        unsatisfied_dependencies_for_version(std::slice::from_ref(&consumer), "1.6"),
        vec![(
            "example.consumer".to_string(),
            "Original Framework".to_string()
        )]
    );

    // Ordering links consumer after whichever alt ID is loaded, even when consumer is passed first.
    let order =
        resolve_load_order_for_version(vec![consumer.clone(), fork.clone()], None, true, "1.6");
    let ids: Vec<&str> = order.mods.iter().map(|m| m.package_id.as_str()).collect();
    assert_eq!(ids, vec!["Fork.Framework", "example.consumer"]);
    assert!(order.unsatisfied.is_empty());

    // Sibling resolution finds Fork.Framework via alternativePackageIds.
    let mut already = HashSet::from([consumer.key()]);
    let (resolved, unresolved) =
        find_sibling_dependencies_for_version(&consumer_dir, &consumer, &mut already, "1.6");
    assert!(unresolved.is_empty());
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].package_id, "Fork.Framework");
    assert!(already.contains("fork.framework"));

    // If an alternative is already present, sibling lookup skips it without reporting unresolved.
    let (resolved_again, unresolved_again) =
        find_sibling_dependencies_for_version(&consumer_dir, &consumer, &mut already, "1.6");
    assert!(resolved_again.is_empty());
    assert!(unresolved_again.is_empty());

    // When both primary and alternative siblings exist, primary packageId is preferred.
    let both_ws = tmp.path().join("both_ws");
    let both_consumer = make_mod_with_about(
        &both_ws.join("Consumer"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>Consumer</name>
  <packageId>example.consumer</packageId>
  <modDependencies>
    <li>
      <packageId>orig.framework</packageId>
      <alternativePackageIds><li>fork.framework</li></alternativePackageIds>
    </li>
  </modDependencies>
</ModMetaData>"#,
        &[],
        &[],
    );
    let _primary_sib = make_mod(
        &both_ws.join("Orig"),
        "orig.framework",
        "Original Framework",
        &[],
        &[],
    );
    let _alt_sib = make_mod(
        &both_ws.join("Fork"),
        "fork.framework",
        "Fork Framework",
        &[],
        &[],
    );
    let both_mod = read_mod(&both_consumer);
    let mut both_already = HashSet::from([both_mod.key()]);
    let (both_resolved, both_unresolved) =
        find_sibling_dependencies_for_version(&both_consumer, &both_mod, &mut both_already, "1.6");
    assert!(both_unresolved.is_empty());
    assert_eq!(both_resolved.len(), 1);
    assert_eq!(both_resolved[0].package_id, "orig.framework");

    // Mods without *ByVersion blocks preserve unversioned v2.0.0 behavior across versions.
    let plain_dir = make_mod_with_about(
        &tmp.path().join("Plain"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>Plain</name>
  <packageId>example.plain</packageId>
  <modDependencies><li><packageId>req.one</packageId></li></modDependencies>
  <loadAfter><li>after.one</li></loadAfter>
  <forceLoadAfter><li>force.after.one</li></forceLoadAfter>
  <loadBefore><li>before.one</li></loadBefore>
  <forceLoadBefore><li>force.before.one</li></forceLoadBefore>
</ModMetaData>"#,
        &[],
        &[],
    );
    let plain = read_mod(&plain_dir);
    for ver in ["1.5", "1.6", "1.7"] {
        assert_eq!(plain.effective_dependencies(ver).len(), 1);
        assert_eq!(plain.effective_dependencies(ver)[0].package_id, "req.one");
        assert_eq!(
            plain.effective_load_after(ver),
            vec!["after.one", "force.after.one"]
        );
        assert_eq!(
            plain.effective_load_before(ver),
            vec!["before.one", "force.before.one"]
        );
    }

    // End-to-end CLI --repo resolves the fork sibling and passes with 0 findings.
    let (code, stdout, stderr) = run_cli(
        &[
            "check",
            "--no-game",
            "--game-version",
            "1.6",
            "--repo",
            consumer_dir.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("declared dependency not found"));
    let parsed: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["summary"]["findings"], 0);
    assert_eq!(parsed["summary"]["starvedMods"], serde_json::json!([]));
}

#[test]
fn cli_worked_example_and_modsconfig_before_repo_resolution() {
    let tmp = TempDir::new().unwrap();
    let my_mod = make_mod_with_about(
        &tmp.path().join("my_mod"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>My Mod</name>
  <packageId>my.mod</packageId>
  <modDependenciesByVersion>
    <v1.5>
      <li>
        <packageId>UnlimitedHugs.HugsLib</packageId>
        <displayName>HugsLib</displayName>
      </li>
    </v1.5>
    <v1.6 />
  </modDependenciesByVersion>
  <loadAfterByVersion>
    <v1.6>
      <li>dep.framework</li>
    </v1.6>
  </loadAfterByVersion>
</ModMetaData>"#,
        &[],
        &[(
            "Patch.xml",
            r#"<Patch><Operation Class="PatchOperationAdd"><xpath>Defs/StatDef[defName="DepStat"]</xpath><value><defaultBaseValue>1</defaultBaseValue></value></Operation></Patch>"#,
        )],
    );
    let dep_framework = make_mod(
        &tmp.path().join("dep_framework"),
        "dep.framework",
        "Dep Framework",
        &[(
            "Stats.xml",
            "<Defs><StatDef><defName>DepStat</defName></StatDef></Defs>",
        )],
        &[],
    );

    // Worked example: my_mod passed before dep_framework -> ordered after dep.framework on 1.6,
    // 0 findings, and NO HugsLib dependency warning/starvedMod.
    let (code, stdout, stderr) = run_cli(
        &[
            "check",
            "--no-game",
            "--game-version",
            "1.6",
            "--mods",
            my_mod.to_str().unwrap(),
            "--mods",
            dep_framework.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["summary"]["findings"], 0);
    assert_eq!(report["summary"]["starvedMods"], serde_json::json!([]));
    assert_eq!(
        report["summary"]["mods"],
        serde_json::json!(["dep.framework", "my.mod"])
    );

    // On 1.5 with vanilla loaded and an unmatched patch, HugsLib IS reported as missing-dependency;
    // on 1.6 it is NOT reported.
    let game = fake_install(&tmp.path().join("RimWorld"));
    let broken_ver_mod = make_mod_with_about(
        &tmp.path().join("broken_ver"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>Broken Ver</name>
  <packageId>example.brokenver</packageId>
  <modDependenciesByVersion>
    <v1.5><li><packageId>UnlimitedHugs.HugsLib</packageId><displayName>HugsLib</displayName></li></v1.5>
    <v1.6 />
  </modDependenciesByVersion>
</ModMetaData>"#,
        &[],
        &[(
            "Miss.xml",
            r#"<Patch><Operation Class="PatchOperationAdd"><xpath>Defs/StatDef[defName="NoSuchStat"]</xpath><value><x>1</x></value></Operation></Patch>"#,
        )],
    );
    let (code16, out16, _) = run_cli(
        &[
            "check",
            "--game",
            game.to_str().unwrap(),
            "--game-version",
            "1.6",
            "--mods",
            broken_ver_mod.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(code16, 1);
    let rep16: serde_json::Value = serde_json::from_str(&out16).unwrap();
    assert_eq!(rep16["summary"]["starvedMods"], serde_json::json!([]));
    assert!(
        !out16.contains("HugsLib"),
        "1.6 should not warn about v1.5 HugsLib dependency: {out16}"
    );

    let (code15, out15, _) = run_cli(
        &[
            "check",
            "--game",
            game.to_str().unwrap(),
            "--game-version",
            "1.5",
            "--mods",
            broken_ver_mod.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(code15, 1);
    let rep15: serde_json::Value = serde_json::from_str(&out15).unwrap();
    assert_eq!(
        rep15["summary"]["starvedMods"],
        serde_json::json!(["example.brokenver"])
    );
    assert!(
        out15.contains("HugsLib"),
        "1.5 should warn about v1.5 HugsLib dependency: {out15}"
    );

    // Verify ModsConfig.xml is read before --repo sibling resolution so v1.7 dependencies are used.
    let ws = tmp.path().join("workspace");
    let repo_mod = make_mod_with_about(
        &ws.join("SubjectMod"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModMetaData>
  <name>Subject</name>
  <packageId>example.subject</packageId>
  <supportedVersions>
    <li>1.6</li>
    <li>1.7</li>
  </supportedVersions>
  <modDependenciesByVersion>
    <v1.6><li><packageId>legacy.v16.only</packageId><displayName>Legacy 1.6</displayName></li></v1.6>
    <v1.7><li><packageId>modern.v17.lib</packageId><displayName>Modern 1.7</displayName></li></v1.7>
  </modDependenciesByVersion>
</ModMetaData>"#,
        &[],
        &[(
            "P.xml",
            r#"<Patch><Operation Class="PatchOperationAdd"><xpath>Defs/StatDef[defName="V17Stat"]</xpath><value><defaultBaseValue>3</defaultBaseValue></value></Operation></Patch>"#,
        )],
    );
    let _v17_sibling = make_mod(
        &ws.join("ModernLib"),
        "modern.v17.lib",
        "Modern 1.7",
        &[(
            "Stats.xml",
            "<Defs><StatDef><defName>V17Stat</defName></StatDef></Defs>",
        )],
        &[],
    );
    let mods_cfg = tmp.path().join("ModsConfig.xml");
    fs::write(
        &mods_cfg,
        r#"<?xml version="1.0" encoding="utf-8"?>
<ModsConfigData>
  <version>1.7.4976 rev1043</version>
  <activeMods>
    <li>modern.v17.lib</li>
    <li>example.subject</li>
  </activeMods>
</ModsConfigData>
"#,
    )
    .unwrap();

    let (code_cfg, out_cfg, err_cfg) = run_cli(
        &[
            "check",
            "--no-game",
            "--repo",
            repo_mod.to_str().unwrap(),
            "--mods-config",
            mods_cfg.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(code_cfg, 0, "stdout: {out_cfg}\nstderr: {err_cfg}");
    assert!(
        !err_cfg.contains("Legacy 1.6"),
        "should not look for v1.6 sibling when ModsConfig.xml is 1.7: {err_cfg}"
    );
    let rep_cfg: serde_json::Value = serde_json::from_str(&out_cfg).unwrap();
    assert_eq!(
        rep_cfg["summary"]["mods"],
        serde_json::json!(["modern.v17.lib", "example.subject"])
    );
    assert_eq!(rep_cfg["summary"]["findings"], 0);
    assert_eq!(rep_cfg["summary"]["starvedMods"], serde_json::json!([]));

    let (code_mods, out_mods, err_mods) = run_cli(
        &[
            "mods",
            "--no-game",
            "--repo",
            repo_mod.to_str().unwrap(),
            "--mods-config",
            mods_cfg.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(code_mods, 0, "stdout: {out_mods}\nstderr: {err_mods}");
    assert!(
        out_mods.starts_with("game version 1.7"),
        "expected game version 1.7 in mods output: {out_mods}"
    );
}

#[test]
fn macos_app_bundle_data_and_version_discovery() {
    let tmp = TempDir::new().unwrap();
    let core_defs = [(
        "Stats.xml",
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Defs>\n  <StatDef><defName>Flammability</defName></StatDef>\n</Defs>\n",
    )];

    // Standard macOS bundle layout: RimWorldMac.app/Contents/Resources/{Data,Version.txt}
    let steam_common_rimworld = tmp.path().join("common").join("RimWorld");
    let app_bundle = steam_common_rimworld.join("RimWorldMac.app");
    let resources = app_bundle.join("Contents").join("Resources");
    make_mod(
        &resources.join("Data").join("Core"),
        "Ludeon.RimWorld",
        "Core",
        &core_defs,
        &[],
    );
    fs::write(resources.join("Version.txt"), "1.6.4871 rev590\n").unwrap();

    // Direct --game /path/to/RimWorldMac.app
    assert!(locate::looks_like_game(&app_bundle));
    assert_eq!(
        locate::resolve_data_dir(&app_bundle).as_deref(),
        Some(resources.join("Data").as_path())
    );
    assert_eq!(
        locate::resolve_version_file(&app_bundle).as_deref(),
        Some(resources.join("Version.txt").as_path())
    );
    let mods_from_app = discover_game_mods(&app_bundle).unwrap();
    assert_eq!(mods_from_app.len(), 1);
    assert_eq!(mods_from_app[0].key(), "ludeon.rimworld");
    assert!(mods_from_app[0].official);
    assert_eq!(game_version(Some(&app_bundle), None, &mods_from_app), "1.6");

    // Parent install dir containing nested RimWorldMac.app
    assert!(locate::looks_like_game(&steam_common_rimworld));
    assert_eq!(
        locate::resolve_data_dir(&steam_common_rimworld).as_deref(),
        Some(resources.join("Data").as_path())
    );
    assert_eq!(
        locate::resolve_version_file(&steam_common_rimworld).as_deref(),
        Some(resources.join("Version.txt").as_path())
    );
    let mods_from_parent = discover_game_mods(&steam_common_rimworld).unwrap();
    assert_eq!(mods_from_parent.len(), 1);
    assert_eq!(
        game_version(Some(&steam_common_rimworld), None, &mods_from_parent),
        "1.6"
    );

    // Fallback macOS bundle layout: Contents/{Data,Version.txt}
    let alt_app = tmp.path().join("AltRimWorld.app");
    let alt_contents = alt_app.join("Contents");
    make_mod(
        &alt_contents.join("Data").join("Core"),
        "Ludeon.RimWorld",
        "Core",
        &core_defs,
        &[],
    );
    fs::write(alt_contents.join("Version.txt"), "1.7.1000\n").unwrap();
    assert!(locate::looks_like_game(&alt_app));
    assert_eq!(
        locate::resolve_data_dir(&alt_app).as_deref(),
        Some(alt_contents.join("Data").as_path())
    );
    assert_eq!(
        locate::resolve_version_file(&alt_app).as_deref(),
        Some(alt_contents.join("Version.txt").as_path())
    );
    assert_eq!(game_version(Some(&alt_app), None, &[]), "1.7");

    // Non-directory root Data file does not shadow Contents/Resources/Data.
    let shadowed_app = tmp.path().join("Shadowed.app");
    let shadowed_res = shadowed_app.join("Contents").join("Resources");
    make_mod(
        &shadowed_res.join("Data").join("Core"),
        "Ludeon.RimWorld",
        "Core",
        &core_defs,
        &[],
    );
    fs::write(shadowed_app.join("Data"), "not a directory").unwrap();
    assert_eq!(
        locate::resolve_data_dir(&shadowed_app).as_deref(),
        Some(shadowed_res.join("Data").as_path())
    );

    // Invalid directory error mentions RimWorld.exe, RimWorldWin64.exe, and RimWorldMac.app.
    let empty_dir = tmp.path().join("NotRimWorld");
    fs::create_dir_all(&empty_dir).unwrap();
    let err = discover_game_mods(&empty_dir).unwrap_err().to_string();
    assert!(err.contains("RimWorld.exe"), "unexpected error: {err}");
    assert!(err.contains("RimWorldWin64.exe"), "unexpected error: {err}");
    assert!(err.contains("RimWorldMac.app"), "unexpected error: {err}");

    // End-to-end CLI check against RimWorldMac.app bundle.
    let mod_dir = make_mod(
        &tmp.path().join("MyMod"),
        "Example.MacMod",
        "Mac Mod",
        &[],
        &[(
            "P.xml",
            r#"<Patch><Operation Class="PatchOperationAdd"><xpath>Defs/StatDef[defName="Flammability"]</xpath><value><defaultBaseValue>0.5</defaultBaseValue></value></Operation></Patch>"#,
        )],
    );
    let (code, stdout, stderr) = run_cli(
        &[
            "check",
            "--game",
            app_bundle.to_str().unwrap(),
            "--mods",
            mod_dir.to_str().unwrap(),
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let rep: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(rep["summary"]["vanillaLoaded"], true);
    assert_eq!(rep["summary"]["findings"], 0);
}

#[test]
fn linux_multi_library_proton_config_candidates() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let local_steam = home.join(".local").join("share").join("Steam");
    let flatpak_steam = home
        .join(".var")
        .join("app")
        .join("com.valvesoftware.Steam")
        .join(".local")
        .join("share")
        .join("Steam");
    let sd_card = tmp.path().join("run").join("media").join("mmcblk0p1");
    fs::create_dir_all(local_steam.join("steamapps")).unwrap();
    fs::create_dir_all(flatpak_steam.join("steamapps")).unwrap();
    fs::create_dir_all(&sd_card).unwrap();

    // libraryfolders.vdf on Flatpak Steam points to the SD card and repeats local_steam.
    let vdf = format!(
        "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
        sd_card.to_string_lossy().replace('\\', "\\\\"),
        local_steam.to_string_lossy().replace('\\', "\\\\")
    );
    fs::write(
        flatpak_steam.join("steamapps").join("libraryfolders.vdf"),
        vdf,
    )
    .unwrap();

    let roots = locate::linux_steam_roots_for(&home);
    assert!(roots.contains(&home.join(".steam").join("steam")));
    assert!(roots.contains(&local_steam));
    assert!(roots.contains(&flatpak_steam));

    let libs = locate::steam_libraries_from(&roots);
    assert!(libs.contains(&local_steam));
    assert!(libs.contains(&flatpak_steam));
    assert!(libs.contains(&sd_card));

    let mut dup_libs = libs.clone();
    dup_libs.push(sd_card.clone());
    let candidates = locate::linux_config_candidates(&home, &dup_libs);

    let proton_tail = Path::new("steamapps")
        .join("compatdata")
        .join(locate::APP_ID)
        .join("pfx")
        .join("drive_c")
        .join("users")
        .join("steamuser")
        .join("AppData")
        .join("LocalLow")
        .join("Ludeon Studios")
        .join("RimWorld by Ludeon Studios")
        .join("Config");

    assert_eq!(
        candidates[0],
        home.join(".config")
            .join("unity3d")
            .join("Ludeon Studios")
            .join("RimWorld by Ludeon Studios")
            .join("Config")
    );
    assert_eq!(
        candidates[1],
        home.join(".config").join("RimWorld").join("Config")
    );
    assert!(candidates.contains(&local_steam.join(&proton_tail)));
    assert!(candidates.contains(&flatpak_steam.join(&proton_tail)));
    assert!(candidates.contains(&sd_card.join(&proton_tail)));
    assert!(candidates.contains(&home.join(".steam").join("steam").join(&proton_tail)));

    // Every candidate appears exactly once.
    let unique: HashSet<&PathBuf> = candidates.iter().collect();
    assert_eq!(unique.len(), candidates.len());

    // Symlinked ~/.steam/steam pointing to ~/.local/share/Steam deduplicates before compatdata exists.
    #[cfg(unix)]
    {
        let link = home.join(".steam").join("steam");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&local_steam, &link).unwrap();
        let sym_libs = locate::steam_libraries_from(&locate::linux_steam_roots_for(&home));
        let sym_candidates = locate::linux_config_candidates(&home, &sym_libs);
        let tail_depth = proton_tail.components().count();
        let matches = sym_candidates
            .iter()
            .filter(|p| {
                p.ends_with(&proton_tail)
                    && p.ancestors()
                        .nth(tail_depth)
                        .and_then(|root| fs::canonicalize(root).ok())
                        == fs::canonicalize(&local_steam).ok()
            })
            .count();
        assert_eq!(
            matches, 1,
            "expected symlinked Steam root once: {sym_candidates:?}"
        );
    }
}

#[test]
fn sarif_schema_rules_fingerprints_and_uris() {
    assert!(report::FORMATS.contains(&"sarif"));

    // Empty findings: valid SARIF 2.1.0 with 5 error rules (no warning rules when disabled)
    // and all 5 warning rule IDs when enabled.
    let empty_report = Report::default();
    let empty_no_warn: serde_json::Value =
        serde_json::from_str(&report::render_sarif(&empty_report, false)).unwrap();
    assert_eq!(
        empty_no_warn["$schema"],
        "https://json.schemastore.org/sarif-2.1.0.json"
    );
    assert_eq!(empty_no_warn["version"], "2.1.0");
    let driver = &empty_no_warn["runs"][0]["tool"]["driver"];
    assert_eq!(driver["name"], "rimpatch");
    assert_eq!(driver["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        driver["informationUri"],
        "https://github.com/Booyaka101/rimpatch"
    );
    let err_rule_ids: Vec<&str> = driver["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        err_rule_ids,
        vec![
            "no-match",
            "bad-xpath",
            "bad-operation",
            "unknown-operation",
            "parse-error"
        ]
    );
    assert_eq!(empty_no_warn["runs"][0]["results"], serde_json::json!([]));

    let empty_with_warn: serde_json::Value =
        serde_json::from_str(&report::render_sarif(&empty_report, true)).unwrap();
    let all_rule_ids: Vec<&str> = empty_with_warn["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        all_rule_ids,
        vec![
            "no-match",
            "bad-xpath",
            "bad-operation",
            "unknown-operation",
            "parse-error",
            "duplicate-defname",
            "patch-root",
            "dead-operation",
            "mod-metadata",
            "missing-dependency"
        ]
    );

    // Worked example via CLI: unresolved PatchOperationAdd at Patches/Guns.xml:14
    let tmp = TempDir::new().unwrap();
    let mod_dir = tmp.path().join("MyMod");
    let padding = "\n".repeat(10);
    let patch_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Patch>{padding}\n  <!-- target -->\n  <Operation Class=\"PatchOperationAdd\">\n    <xpath>Defs/ThingDef[defName=\"Gun_Autopistol\"]/statBases</xpath>\n    <value><Mass>1.2</Mass></value>\n  </Operation>\n</Patch>\n"
    );
    make_mod(
        &mod_dir,
        "Example.Guns",
        "Example Guns",
        &[(
            "Defs.xml",
            "<Defs><ThingDef><defName>Gun_Autopistols</defName></ThingDef></Defs>",
        )],
        &[("Guns.xml", &patch_xml)],
    );
    let (code, stdout, stderr) = run_cli(
        &[
            "check",
            "--no-game",
            "--repo",
            "./MyMod",
            "--format",
            "sarif",
        ],
        Some(tmp.path()),
    );
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let sarif: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(r["ruleId"], "no-match");
    assert_eq!(r["level"], "error");
    let phys = &r["locations"][0]["physicalLocation"];
    assert_eq!(phys["artifactLocation"]["uri"], "Patches/Guns.xml");
    assert_eq!(phys["region"]["startLine"], 14);
    let msg = r["message"]["text"].as_str().unwrap();
    assert!(msg.contains("PatchOperationAdd"), "msg: {msg}");
    assert!(msg.contains("matched 0 nodes"), "msg: {msg}");
    assert!(
        msg.contains("Defs/ThingDef[defName=\"Gun_Autopistol\"]/statBases"),
        "msg: {msg}"
    );
    assert!(msg.contains("deepest match:"), "msg: {msg}");
    assert!(msg.contains("did you mean: Gun_Autopistols"), "msg: {msg}");
    assert_eq!(r["properties"]["mod"], "Example.Guns");
    assert_eq!(r["properties"]["opClass"], "PatchOperationAdd");
    assert_eq!(
        r["properties"]["xpath"],
        "Defs/ThingDef[defName=\"Gun_Autopistol\"]/statBases"
    );
    assert_eq!(r["properties"]["chain"], "");
    assert_eq!(r["properties"]["skippedCount"], 0);
    let fp1 = r["partialFingerprints"]["primaryLocationLineHash"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(fp1.len(), 16);
    assert!(fp1.chars().all(|c| c.is_ascii_hexdigit()));

    // Fingerprint is stable across line shifts (matching --baseline parity).
    let shifted_xml = patch_xml.replace("<!-- target -->", "<!-- shift -->\n  <!-- target -->");
    fs::write(mod_dir.join("Patches").join("Guns.xml"), shifted_xml).unwrap();
    let (code_shift, out_shift, _) = run_cli(
        &[
            "check",
            "--no-game",
            "--repo",
            "./MyMod",
            "--format",
            "sarif",
        ],
        Some(tmp.path()),
    );
    assert_eq!(code_shift, 1);
    let sarif_shift: serde_json::Value = serde_json::from_str(&out_shift).unwrap();
    let r_shift = &sarif_shift["runs"][0]["results"][0];
    assert_eq!(r_shift["ruleId"], "no-match");
    assert_eq!(
        r_shift["locations"][0]["physicalLocation"]["region"]["startLine"],
        15
    );
    assert_eq!(
        r_shift["partialFingerprints"]["primaryLocationLineHash"],
        fp1
    );

    // Leading ./ stripped, outside-cwd falls back to rel_path, and custom rule kinds get dynamic rule descriptors.
    let mut custom_report = Report::default();
    custom_report.findings.push(Finding {
        kind: "custom-lint".to_string(),
        severity: "error".to_string(),
        rel_path: "./Patches\\Weird.xml".to_string(),
        path: PathBuf::from("/completely/unrelated/path/Patches/Weird.xml"),
        line: 0,
        mod_id: "Example.Custom".to_string(),
        op_class: "PatchOperationCustom".to_string(),
        message: "custom failure".to_string(),
        xpath: String::new(),
        chain: String::new(),
        diagnosis: None,
        suggested_fix: None,
        skipped: vec![("PatchOperationAdd".to_string(), 9)],
        suppressed_by: String::new(),
        related: Vec::new(),
    });
    custom_report.warnings.push(Finding {
        kind: "patch-root".to_string(),
        severity: "warning".to_string(),
        rel_path: "Patches/BadRoot.xml".to_string(),
        path: std::env::current_dir()
            .unwrap()
            .join("Patches")
            .join("BadRoot.xml"),
        line: 1,
        mod_id: "Example.Custom".to_string(),
        op_class: "Defs".to_string(),
        message: "patch file root is <Defs>, the game expects <Patch>".to_string(),
        xpath: String::new(),
        chain: String::new(),
        diagnosis: None,
        suggested_fix: None,
        skipped: Vec::new(),
        suppressed_by: String::new(),
        related: Vec::new(),
    });
    let custom_sarif: serde_json::Value =
        serde_json::from_str(&report::render_sarif(&custom_report, true)).unwrap();
    let custom_rules = custom_sarif["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap();
    assert!(custom_rules.iter().any(|rule| rule["id"] == "custom-lint"));
    let custom_results = custom_sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(custom_results.len(), 2);
    assert_eq!(
        custom_results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "Patches/Weird.xml"
    );
    assert_eq!(
        custom_results[0]["locations"][0]["physicalLocation"]["region"]["startLine"],
        1
    );
    assert_eq!(custom_results[0]["properties"]["skippedCount"], 1);
    assert_eq!(custom_results[1]["ruleId"], "patch-root");
    assert_eq!(custom_results[1]["level"], "warning");
    assert_eq!(
        custom_results[1]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "Patches/BadRoot.xml"
    );
    let custom_no_warn: serde_json::Value =
        serde_json::from_str(&report::render_sarif(&custom_report, false)).unwrap();
    assert_eq!(
        custom_no_warn["runs"][0]["results"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
