"""Tests for the high-confidence bijective rename PatchOperationSequence fix synthesizer."""

from __future__ import annotations

import json
from pathlib import Path

from click.testing import CliRunner
from lxml import etree

from rimpatch.cli import main
from rimpatch.discover import expand_mod_paths, resolve_load_order
from rimpatch.engine import check
from rimpatch.operations import Context, parse_operation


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


def test_synthesizes_and_verifies_high_confidence_bijective_rename(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_AssaultRifleV2</defName>\n"
                "    <statBases><Mass>3.5</Mass></statBases>\n"
                "  </ThingDef>\n"
                "  <ThingDef>\n"
                "    <defName>Apparel_FlakVest</defName>\n"
                "    <statBases><Mass>4.0</Mass></statBases>\n"
                "  </ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>\n'
                "    <value><AccuracyTouch>0.75</AccuracyTouch></value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")

    assert len(report.findings) == 1
    assert len(report.synthesized_fixes) == 1
    fix = report.synthesized_fixes[0]
    assert report.findings[0].suggested_fix == fix
    assert fix.verified is True
    assert fix.def_type == "ThingDef"
    assert fix.old_def_name == "Gun_AssaultRifle"
    assert fix.new_def_name == "Gun_AssaultRifleV2"
    assert fix.fixed_xpath == 'Defs/ThingDef[defName="Gun_AssaultRifleV2"]/statBases'
    assert fix.matched == 1
    assert 'Class="PatchOperationSequence"' in fix.patch_xml

    # Re-parse the emitted XML and verify it evaluates cleanly against the base Defs.
    op_el = etree.fromstring(fix.patch_xml.encode("utf-8"))
    assert op_el.tag == "Operation"
    assert op_el.get("Class") == "PatchOperationSequence"
    tree = etree.ElementTree(
        etree.fromstring((base / "Defs" / "Weapons.xml").read_bytes())
    )
    outcome = parse_operation(op_el, Path("fix.xml"), "fix.xml").apply(Context(tree=tree))
    assert outcome.effective_ok is True
    assert outcome.worker_ok is True
    assert tree.xpath('/Defs/ThingDef[defName="Gun_AssaultRifleV2"]/statBases/AccuracyTouch')


def test_synthesizes_fix_for_ce_make_gun_compatible(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_AssaultRifle_CE</defName>\n"
                "    <statBases><Mass>3.5</Mass></statBases>\n"
                "  </ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "CEPatcher",
        "Example.CEPatcher",
        "CE Patcher",
        patches={
            "Guns.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="CombatExtended.PatchOperationMakeGunCECompatible">\n'
                "    <defName>Gun_AssaultRifle</defName>\n"
                "    <statBases><Bulk>9.5</Bulk></statBases>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.synthesized_fixes) == 1
    fix = report.synthesized_fixes[0]
    assert fix.old_def_name == "Gun_AssaultRifle"
    assert fix.new_def_name == "Gun_AssaultRifle_CE"
    assert "<defName>Gun_AssaultRifle_CE</defName>" in fix.patch_xml


def test_rejects_ambiguous_runner_up(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef><defName>Gun_Rifle_Mk1</defName><statBases /></ThingDef>\n"
                "  <ThingDef><defName>Gun_Rifle_Mk2</defName><statBases /></ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "P.xml": (
                "<Patch>"
                '<Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="Gun_Rifle_Mk3"]/statBases</xpath>'
                "<value><Mass>2</Mass></value>"
                "</Operation>"
                "</Patch>"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 1
    assert report.synthesized_fixes == []
    assert report.findings[0].suggested_fix is None


def test_rejects_non_bijective_two_missing_defs_mapping_to_same_target(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef><defName>Gun_AssaultRifle</defName><statBases /></ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "P.xml": (
                "<Patch>"
                '<Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="Gun_AssaultRifleA"]/statBases</xpath>'
                "<value><Mass>2</Mass></value>"
                "</Operation>"
                '<Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="Gun_AssaultRifleB"]/statBases</xpath>'
                "<value><Mass>3</Mass></value>"
                "</Operation>"
                "</Patch>"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 2
    assert report.synthesized_fixes == []


def test_rejects_candidate_that_fails_engine_verification_gate(tmp_path):
    """Even a unique high-similarity rename MUST be rejected if the rewritten op fails verification."""
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                '  <ThingDef ExistingAttr="yes">\n'
                "    <defName>Gun_AssaultRifleV2</defName>\n"
                "    <label>assault rifle</label>\n"
                "  </ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "P.xml": (
                "<Patch>\n"
                # Child <nonExistentSubNode> is absent on Gun_AssaultRifleV2 -> matched=0!
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/nonExistentSubNode</xpath>\n'
                "    <value><Mass>2</Mass></value>\n"
                "  </Operation>\n"
                # ExistingAttr already exists on Gun_AssaultRifleV2 -> AttributeAdd worker_ok=False!
                '  <Operation Class="PatchOperationAttributeAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]</xpath>\n'
                "    <attribute>ExistingAttr</attribute>\n"
                "    <value>no</value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 2
    assert report.synthesized_fixes == []


def test_rejects_remapping_onto_def_already_matched_by_same_mod(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef><defName>Gun_Revolver</defName><statBases /></ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "P.xml": (
                "<Patch>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_Revolver"]/statBases</xpath>\n'
                "    <value><Mass>1</Mass></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_RevolverOld"]/statBases</xpath>\n'
                "    <value><Mass>2</Mass></value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 1
    assert report.synthesized_fixes == []


def test_cli_synthesize_fixes_xml_and_json_outputs(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Stats.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <StatDef>\n"
                "    <defName>FlammabilityFactor</defName>\n"
                "    <category>BasicsNonPawn</category>\n"
                "  </StatDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "Stats.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/StatDef[defName="Flammability"]</xpath>\n'
                "    <value><minValue>0</minValue></value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    fixes_xml = tmp_path / "fixes.xml"
    fixes_json = tmp_path / "fixes.json"

    res_xml = CliRunner().invoke(
        main,
        [
            "check",
            "--mods",
            str(base),
            "--mods",
            str(patcher),
            "--format",
            "json",
            "--synthesize-fixes",
            str(fixes_xml),
        ],
    )
    assert res_xml.exit_code == 1
    payload = json.loads(res_xml.output)
    assert len(payload["synthesizedFixes"]) == 1
    assert payload["findings"][0]["synthesizedFix"]["newDefName"] == "FlammabilityFactor"
    assert fixes_xml.is_file()

    # The emitted XML must itself pass rimpatch check with 0 findings when placed in a mod!
    fixed_mod = _make_mod(
        tmp_path / "FixedMod",
        "Example.Fixed",
        "Fixed",
        patches={"AppliedFix.xml": fixes_xml.read_text(encoding="utf-8")},
    )
    verify_res = CliRunner().invoke(
        main, ["check", "--mods", str(base), "--mods", str(fixed_mod)]
    )
    assert verify_res.exit_code == 0, verify_res.output

    res_json = CliRunner().invoke(
        main,
        [
            "check",
            "--mods",
            str(base),
            "--mods",
            str(patcher),
            "--synthesize-fixes",
            str(fixes_json),
        ],
    )
    assert res_json.exit_code == 1
    fixes_payload = json.loads(fixes_json.read_text(encoding="utf-8"))
    assert fixes_payload["schema_version"] == 1
    assert len(fixes_payload["fixes"]) == 1
    assert fixes_payload["fixes"][0]["verified"] is True
    assert fixes_payload["fixes"][0]["matched"] == 1


def test_synthesizes_multiple_independent_bijective_renames_and_repeated_missing_def(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Example.Base",
        "Base",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef><defName>Gun_AlphaCarbineV2</defName><statBases /><label>a</label></ThingDef>\n"
                "  <ThingDef><defName>Gun_ZetaShotgunV2</defName><statBases /><label>z</label></ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Example.Patcher",
        "Patcher",
        patches={
            "P.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AlphaCarbine"]/statBases</xpath>\n'
                "    <value><Mass>2</Mass></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationReplace">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AlphaCarbine"]/label</xpath>\n'
                "    <value><label>alpha</label></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_ZetaShotgun"]/statBases</xpath>\n'
                "    <value><Mass>4</Mass></value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    assert len(report.findings) == 3
    assert len(report.synthesized_fixes) == 3
    mappings = {(f.old_def_name, f.new_def_name) for f in report.synthesized_fixes}
    assert mappings == {
        ("Gun_AlphaCarbine", "Gun_AlphaCarbineV2"),
        ("Gun_ZetaShotgun", "Gun_ZetaShotgunV2"),
    }
    assert all(f.verified and f.matched == 1 for f in report.synthesized_fixes)
