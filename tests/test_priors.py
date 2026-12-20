"""Tests for --export-priors JSON export, def tracking, and suspect ranking."""

from __future__ import annotations

import json
from pathlib import Path

from click.testing import CliRunner

from rimpatch.cli import main
from rimpatch.discover import expand_mod_paths, resolve_load_order
from rimpatch.engine import build_priors, check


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


def _make_game(root: Path) -> Path:
    core = root / "Data" / "Core"
    _make_mod(
        core,
        "Ludeon.RimWorld",
        "Core",
        defs={
            "Weapons.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_AssaultRifle</defName>\n"
                "    <label>assault rifle</label>\n"
                "    <statBases><Mass>3.5</Mass></statBases>\n"
                "  </ThingDef>\n"
                "  <ThingDef>\n"
                "    <defName>OfficialOverride</defName>\n"
                "    <label>base</label>\n"
                "  </ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    royalty = root / "Data" / "Royalty"
    _make_mod(
        royalty,
        "Ludeon.RimWorld.Royalty",
        "Royalty",
        defs={
            "Override.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef>\n"
                "    <defName>OfficialOverride</defName>\n"
                "    <label>royalty</label>\n"
                "  </ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    (root / "Version.txt").write_text("1.6.4871 rev590\n", encoding="utf-8")
    return root


def test_export_priors_cli_schema_and_ranking(tmp_path):
    game = _make_game(tmp_path / "RimWorld")
    mod_a = _make_mod(
        tmp_path / "ModA",
        "Mod.A",
        "Mod A",
        defs={
            "Stats.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <StatDef><defName>MyStat</defName></StatDef>\n"
                "  <ThingDef><defName>SharedThing</defName></ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    mod_b = _make_mod(
        tmp_path / "ModB",
        "Mod.B",
        "Mod B",
        defs={
            "Dupes.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef><defName>SharedThing</defName></ThingDef>\n"
                "</Defs>\n"
            ),
        },
        patches={
            "Patch.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="Gun_AssaultRifle"]/statBases</xpath>\n'
                "    <value><AccuracyTouch>0.7</AccuracyTouch></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[defName="MissingGunOne"]/statBases</xpath>\n'
                "    <value><Mass>1</Mass></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                "    <xpath>Defs/ThingDef[defName='MissingGunTwo']/statBases</xpath>\n"
                "    <value><Mass>1</Mass></value>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )
    mod_clean = _make_mod(
        tmp_path / "ModClean",
        "Mod.Clean",
        "Clean Content Only",
        defs={
            "Extra.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs><ThingDef><defName>CleanItem</defName></ThingDef></Defs>\n"
            ),
        },
    )

    priors_path = tmp_path / "out" / "priors.json"
    result = CliRunner().invoke(
        main,
        [
            "check",
            "--game",
            str(game),
            "--mods",
            str(mod_a),
            "--mods",
            str(mod_b),
            "--mods",
            str(mod_clean),
            "--export-priors",
            str(priors_path),
        ],
    )
    assert result.exit_code == 1
    assert priors_path.is_file()

    priors = json.loads(priors_path.read_text(encoding="utf-8"))
    assert priors["schema_version"] == 1
    assert priors["producer"] == "rimpatch"
    assert priors["game_version"] == "1.6"
    assert priors["mods"] == [
        "ludeon.rimworld",
        "ludeon.rimworld.royalty",
        "mod.a",
        "mod.b",
        "mod.clean",
    ]
    assert priors["def_owners"] == {
        "CleanItem": ["mod.clean"],
        "Gun_AssaultRifle": ["ludeon.rimworld"],
        "MyStat": ["mod.a"],
        "OfficialOverride": ["ludeon.rimworld", "ludeon.rimworld.royalty"],
        "SharedThing": ["mod.a", "mod.b"],
    }
    assert priors["def_patchers"] == {
        "Gun_AssaultRifle": ["mod.b"],
        "MissingGunOne": ["mod.b"],
        "MissingGunTwo": ["mod.b"],
    }
    assert priors["finding_counts"] == {"mod.b": 2}
    # Official-only OfficialOverride duplicate must be excluded.
    assert priors["duplicate_defs"] == [
        {"def_type": "ThingDef", "def_name": "SharedThing", "owners": ["mod.a", "mod.b"]}
    ]
    # mod.b (2 findings, 1 dup, 3 patched defs) > mod.a (0 findings, 1 dup, 0 patched);
    # official mods and zero-signal mod.clean are excluded.
    assert priors["suspect_package_ids"] == ["mod.b", "mod.a"]


def test_def_patchers_tracks_matched_nodes_without_defname_predicate_and_ignores_inactive_branches(
    tmp_path,
):
    base = _make_mod(
        tmp_path / "Base",
        "Author.Base",
        "Base",
        defs={
            "Items.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_LabelTarget</defName>\n"
                "    <label>special rifle</label>\n"
                "    <statBases><Mass>3</Mass></statBases>\n"
                "  </ThingDef>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_ToRemove</defName>\n"
                "    <label>obsolete</label>\n"
                "  </ThingDef>\n"
                "  <ThingDef>\n"
                "    <defName>Gun_Untouched</defName>\n"
                "    <label>untouched</label>\n"
                "  </ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    patcher = _make_mod(
        tmp_path / "Patcher",
        "Author.Patcher_steam",
        "Patcher",
        patches={
            "P.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Patch>\n"
                '  <Operation Class="PatchOperationAdd">\n'
                '    <xpath>Defs/ThingDef[label="special rifle"]/statBases</xpath>\n'
                "    <value><WorkToMake>500</WorkToMake></value>\n"
                "  </Operation>\n"
                '  <Operation Class="PatchOperationRemove">\n'
                '    <xpath>Defs/ThingDef[label="obsolete"]</xpath>\n'
                "  </Operation>\n"
                '  <Operation Class="PatchOperationFindMod">\n'
                "    <mods><li>NotInstalledMod</li></mods>\n"
                '    <match Class="PatchOperationAdd">\n'
                '      <xpath>Defs/ThingDef[defName="Gun_Untouched"]</xpath>\n'
                "      <value><tradeability>None</tradeability></value>\n"
                "    </match>\n"
                "  </Operation>\n"
                "</Patch>\n"
            ),
        },
    )

    order = resolve_load_order(expand_mod_paths([base, patcher]), None, auto_order=False)
    report = check(order, "1.6")
    priors = build_priors(report)

    assert report.ok
    assert priors["mods"] == ["author.base", "author.patcher"]
    assert priors["def_patchers"] == {
        "Gun_LabelTarget": ["author.patcher"],
        "Gun_ToRemove": ["author.patcher"],
    }
    assert "Gun_Untouched" not in priors["def_patchers"]
    assert priors["finding_counts"] == {}
    assert priors["suspect_package_ids"] == ["author.patcher"]


def test_suspect_ranking_tie_breakers(tmp_path):
    base = _make_mod(
        tmp_path / "Base",
        "Ludeon.RimWorld",
        "Core",
        defs={
            "Defs.xml": (
                '<?xml version="1.0" encoding="utf-8"?>\n'
                "<Defs>\n"
                "  <ThingDef><defName>T1</defName><statBases /></ThingDef>\n"
                "  <ThingDef><defName>T2</defName><statBases /></ThingDef>\n"
                "  <ThingDef><defName>T3</defName><statBases /></ThingDef>\n"
                "</Defs>\n"
            ),
        },
    )
    # z.finder: 1 finding, 0 dupes, 1 patched
    mod_finder = _make_mod(
        tmp_path / "ZFinder",
        "Z.Finder",
        "ZFinder",
        patches={
            "P.xml": (
                '<Patch><Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="NoSuch"]/statBases</xpath>'
                "<value><A>1</A></value></Operation></Patch>"
            ),
        },
    )
    # m.duper: 0 findings, 1 dupe, 0 patched
    mod_duper_a = _make_mod(
        tmp_path / "MDuper",
        "M.Duper",
        "MDuper",
        defs={"D.xml": "<Defs><ThingDef><defName>DupDef</defName></ThingDef></Defs>"},
    )
    # k.duper_patcher: 0 findings, 1 dupe, 1 patched -> outranks m.duper!
    mod_duper_b = _make_mod(
        tmp_path / "KDuperPatcher",
        "K.DuperPatcher",
        "KDuperPatcher",
        defs={"D.xml": "<Defs><ThingDef><defName>DupDef</defName></ThingDef></Defs>"},
        patches={
            "P.xml": (
                '<Patch><Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="T1"]/statBases</xpath>'
                "<value><A>1</A></value></Operation></Patch>"
            ),
        },
    )
    # b.patcher2: 0 findings, 0 dupes, 2 patched
    mod_p2 = _make_mod(
        tmp_path / "BPatcher2",
        "B.Patcher2",
        "BPatcher2",
        patches={
            "P.xml": (
                "<Patch>"
                '<Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="T1"]/statBases</xpath>'
                "<value><B>1</B></value></Operation>"
                '<Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="T2"]/statBases</xpath>'
                "<value><B>2</B></value></Operation>"
                "</Patch>"
            ),
        },
    )
    # a.patcher1 and c.patcher1: both (0, 0, 1) -> alphabetical tie-break: a.patcher1 < c.patcher1
    mod_pa = _make_mod(
        tmp_path / "APatcher1",
        "A.Patcher1",
        "APatcher1",
        patches={
            "P.xml": (
                '<Patch><Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="T3"]/statBases</xpath>'
                "<value><C>1</C></value></Operation></Patch>"
            ),
        },
    )
    mod_pc = _make_mod(
        tmp_path / "CPatcher1",
        "C.Patcher1",
        "CPatcher1",
        patches={
            "P.xml": (
                '<Patch><Operation Class="PatchOperationAdd">'
                '<xpath>Defs/ThingDef[defName="T3"]/statBases</xpath>'
                "<value><D>1</D></value></Operation></Patch>"
            ),
        },
    )

    order = resolve_load_order(
        expand_mod_paths([base, mod_pc, mod_pa, mod_p2, mod_duper_a, mod_duper_b, mod_finder]),
        None,
        auto_order=False,
    )
    report = check(order, "1.6")
    priors = report.to_priors()

    assert priors["suspect_package_ids"] == [
        "z.finder",
        "k.duperpatcher",
        "m.duper",
        "b.patcher2",
        "a.patcher1",
        "c.patcher1",
    ]
