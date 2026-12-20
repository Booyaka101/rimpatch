"""Tests for declarative Combat Extended and Vanilla Expanded framework patch operations."""

from __future__ import annotations

from pathlib import Path

from rimpatch.discover import expand_mod_paths, resolve_load_order
from rimpatch.engine import check
from rimpatch.operations import FRAMEWORK_OPERATIONS


def _make_mod(
    root: Path,
    package_id: str,
    name: str,
    *,
    defs: dict[str, str] | None = None,
    patches: dict[str, str] | None = None,
) -> Path:
    (root / "About").mkdir(parents=True, exist_ok=True)
    (root / "About" / "About.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        f"<ModMetaData><packageId>{package_id}</packageId><name>{name}</name></ModMetaData>\n",
        encoding="utf-8",
    )
    if defs:
        defs_dir = root / "Defs"
        defs_dir.mkdir(parents=True, exist_ok=True)
        for filename, body in defs.items():
            (defs_dir / filename).write_text(body, encoding="utf-8")
    if patches:
        patches_dir = root / "Patches"
        patches_dir.mkdir(parents=True, exist_ok=True)
        for filename, body in patches.items():
            (patches_dir / filename).write_text(body, encoding="utf-8")
    return root


def _base_weapons_mod(root: Path) -> Path:
    return _make_mod(
        root,
        "Example.Weapons",
        "Example Weapons",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_AssaultRifle</defName>\n"
                "    <label>assault rifle</label>\n"
                "    <statBases><Mass>3.5</Mass></statBases>\n"
                "  </ThingDef>\n"
                "  <StatDef>\n"
                "    <defName>NotAGunStat</defName>\n"
                "  </StatDef>\n"
                "</Defs>\n"
            ),
        },
    )


def test_framework_operations_registry_exposes_declarative_specs():
    assert "CombatExtended.PatchOperationMakeGunCECompatible" in FRAMEWORK_OPERATIONS
    assert "CombatExtended.PatchOperationPatchedBy" in FRAMEWORK_OPERATIONS
    assert "CombatExtended.PatchOperationAddModExtension" in FRAMEWORK_OPERATIONS
    assert "VFECore.PatchOperationAddOrReplace" in FRAMEWORK_OPERATIONS
    assert "VEF.PatchOperationFindMod" in FRAMEWORK_OPERATIONS
    spec = FRAMEWORK_OPERATIONS["CombatExtended.PatchOperationMakeGunCECompatible"]
    assert spec.framework == "Combat Extended"
    assert spec.summary


def test_ce_make_gun_compatible_matches_updates_tree_and_tracks_patcher(tmp_path):
    base = _base_weapons_mod(tmp_path / "Base")
    ce_patch = _make_mod(
        tmp_path / "CEPatch",
        "Example.CEPatch",
        "CE Patch",
        patches={
            "Guns.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="CombatExtended.PatchOperationMakeGunCECompatible">\n'
                "    <defName>Gun_AssaultRifle</defName>\n"
                "    <statBases>\n"
                "      <Mass>3.4</Mass>\n"
                "      <Bulk>10.0</Bulk>\n"
                "    </statBases>\n"
                "    <Properties>\n"
                "      <verbClass>CombatExtended.Verb_ShootCE</verbClass>\n"
                "      <range>55</range>\n"
                "    </Properties>\n"
                "    <AmmoUser>\n"
                "      <magazineSize>30</magazineSize>\n"
                "    </AmmoUser>\n"
                "    <FireModes>\n"
                "      <aimedBurstShotCount>3</aimedBurstShotCount>\n"
                "    </FireModes>\n"
                "    <weaponTags><li>CE_AI_AR</li></weaponTags>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases/Bulk</xpath>\n'
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/verbs/li[@Class="CombatExtended.VerbPropertiesCE"]/range</xpath>\n'
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/comps/li[@Class="CombatExtended.CompProperties_AmmoUser"]/magazineSize</xpath>\n'
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/comps/li[@Class="CombatExtended.CompProperties_FireModes"]/aimedBurstShotCount</xpath>\n'
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, ce_patch]), None, auto_order=False)
    report = check(order, "1.6")
    assert report.ok, report.findings
    assert report.unknown_classes == {}
    assert report.def_patchers == {"Gun_AssaultRifle": ["example.cepatch"]}


def test_ce_make_gun_compatible_fails_when_def_missing_or_wrong_def_type(tmp_path):
    base = _base_weapons_mod(tmp_path / "Base")
    ce_patch = _make_mod(
        tmp_path / "CEBad",
        "Example.CEBad",
        "CE Bad",
        patches={
            "Guns.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="CombatExtended.PatchOperationMakeGunCECompatible">\n'
                "    <defName>Gun_Missing</defName>\n"
                "    <statBases><Bulk>5</Bulk></statBases>\n"
                "  </Operation>\n"
                '  <Operation Class="CombatExtended.PatchOperationMakeGunCECompatible">\n'
                "    <defName>NotAGunStat</defName>\n"
                "    <statBases><Bulk>5</Bulk></statBases>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, ce_patch]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 2
    assert all(f.kind == "no-match" for f in report.findings)
    assert report.findings[0].xpath == 'Defs/ThingDef[defName="Gun_Missing"]'
    assert report.findings[1].xpath == 'Defs/ThingDef[defName="NotAGunStat"]'


def test_add_or_replace_upserts_and_fails_on_no_match(tmp_path):
    base = _base_weapons_mod(tmp_path / "Base")
    ve_patch = _make_mod(
        tmp_path / "VEPatch",
        "Example.VEPatch",
        "VE Patch",
        patches={
            "Upsert.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="VFECore.PatchOperationAddOrReplace">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>\n'
                "    <value>\n"
                "      <Mass>4.2</Mass>\n"
                "      <MarketValue>600</MarketValue>\n"
                "    </value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases[Mass="4.2" and MarketValue="600"]</xpath>\n'
                "  </Operation>\n"
                '  <Operation Class="VEF.PatchOperationAddOrReplace">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_DoesNotExist"]/statBases</xpath>\n'
                "    <value><Mass>1</Mass></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationAddOrReplace">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>\n'
                "    <value><techLevel>Spacer</techLevel></value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, ve_patch]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 1
    assert report.findings[0].op_class == "VEF.PatchOperationAddOrReplace"
    assert report.findings[0].kind == "no-match"
    assert report.unknown_classes == {}


def test_ce_and_ve_findmod_add_mod_extension_and_patched_by(tmp_path):
    base = _base_weapons_mod(tmp_path / "Base")
    patcher = _make_mod(
        tmp_path / "FrameworkPatcher",
        "Example.FrameworkPatcher",
        "Framework Patcher",
        patches={
            "Ops.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="CombatExtended.PatchOperationAddModExtension">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>\n'
                '    <value><li Class="CombatExtended.GunDrawExtension" /></value>\n'
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/modExtensions/li[@Class="CombatExtended.GunDrawExtension"]</xpath>\n'
                "  </Operation>\n"
                '  <Operation Class="VEF.PatchOperationFindMod">\n'
                "    <mods><li>Example Weapons</li></mods>\n"
                '    <match Class="VFECore.PatchOperationAddModExtension">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>\n'
                '      <value><li Class="VEF.SampleExtension" /></value>\n'
                "    </match>\n"
                "  </Operation>\n"
                '  <Operation Class="VFECore.PatchOperationFindMod">\n'
                "    <mods><li>Missing Mod</li></mods>\n"
                '    <match Class="PatchOperationAdd">\n'
                '      <xpath>Defs/ThingDef[defName="NeverRuns"]</xpath>\n'
                "      <value><a /></value>\n"
                "    </match>\n"
                '    <nomatch Class="PatchOperationTest">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/modExtensions/li[@Class="VEF.SampleExtension"]</xpath>\n'
                "    </nomatch>\n"
                "  </Operation>\n"
                '  <Operation Class="CombatExtended.PatchOperationFindMod">\n'
                "    <mods><li>example.weapons</li></mods>\n"
                '    <match Class="PatchOperationTest">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>\n'
                "    </match>\n"
                "  </Operation>\n"
                '  <Operation Class="CombatExtended.PatchOperationPatchedBy">\n'
                "    <modName>Example Weapons</modName>\n"
                "  </Operation>\n"
                '  <Operation Class="CombatExtended.PatchOperationPatchedBy">\n'
                "    <modName>Missing Mod</modName>\n"
                '    <match Class="PatchOperationAdd">\n'
                '      <xpath>Defs/ThingDef[defName="WouldFailIfActive"]</xpath>\n'
                "      <value><a /></value>\n"
                "    </match>\n"
                '    <nomatch Class="PatchOperationTest">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>\n'
                "    </nomatch>\n"
                "  </Operation>\n"
                '  <Operation Class="CombatExtended.PatchOperationLoadAmmoSet">\n'
                "    <ammoSet>AmmoSet_556</ammoSet>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert report.ok, report.findings
    # Unsupported custom assembly ops remain cleanly recorded in unknown_classes.
    assert report.unknown_classes == {"CombatExtended.PatchOperationLoadAmmoSet": 1}


def test_ve_findmod_all_requires_every_listed_mod(tmp_path):
    base = _base_weapons_mod(tmp_path / "Base")
    extra = _make_mod(tmp_path / "Extra", "Example.Extra", "Example Extra")
    patcher = _make_mod(
        tmp_path / "FindAllPatcher",
        "Example.FindAll",
        "Find All",
        patches={
            "All.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="VFECore.PatchOperationFindModAll">\n'
                "    <mods><li>Example Weapons</li><li>Example Extra</li></mods>\n"
                '    <match Class="PatchOperationAdd">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>\n'
                "      <value><BothPresent>1</BothPresent></value>\n"
                "    </match>\n"
                '    <nomatch Class="PatchOperationAdd">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>\n'
                "      <value><OnlyOnePresent>1</OnlyOnePresent></value>\n"
                "    </nomatch>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationTest">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases/BothPresent</xpath>\n'
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    both_order = resolve_load_order(
        expand_mod_paths([base, extra, patcher]), None, auto_order=False
    )
    assert check(both_order, "1.6").ok

    missing_order = resolve_load_order(
        expand_mod_paths([base, patcher]), None, auto_order=False
    )
    missing_report = check(missing_order, "1.6")
    assert len(missing_report.findings) == 1
    assert "BothPresent" in missing_report.findings[0].xpath
