<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/banner-light.svg">
  <img alt="rimpatch: Find RimWorld PatchOperations that no longer resolve, without launching the game." src=".github/assets/banner-dark.svg" width="100%">
</picture>

<p align="center">
  <a href="#quick-start"><picture><source media="(prefers-color-scheme: dark)" srcset=".github/assets/btn-1-dark.svg"><source media="(prefers-color-scheme: light)" srcset=".github/assets/btn-1-light.svg"><img alt="Quick Start" src=".github/assets/btn-1-dark.svg" height="34"></picture></a>
  &nbsp;
  <a href="https://github.com/Booyaka101/rimpatch/releases"><picture><source media="(prefers-color-scheme: dark)" srcset=".github/assets/btn-2-dark.svg"><source media="(prefers-color-scheme: light)" srcset=".github/assets/btn-2-light.svg"><img alt="GitHub Releases" src=".github/assets/btn-2-dark.svg" height="34"></picture></a>
  &nbsp;
  <a href="#github-action"><picture><source media="(prefers-color-scheme: dark)" srcset=".github/assets/btn-3-dark.svg"><source media="(prefers-color-scheme: light)" srcset=".github/assets/btn-3-light.svg"><img alt="GitHub Action" src=".github/assets/btn-3-dark.svg" height="34"></picture></a>
</p>

<p align="center">
  <a href="https://github.com/Booyaka101/rimpatch/releases"><img alt="GitHub release" src="https://img.shields.io/github/v/release/Booyaka101/rimpatch?style=flat-square&amp;labelColor=181816&amp;color=c24d2c"></a>
  <a href="https://github.com/Booyaka101/rimpatch/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Booyaka101/rimpatch/ci.yml?branch=main&amp;label=ci&amp;style=flat-square&amp;labelColor=181816"></a>
  <a href="https://github.com/Booyaka101/rimpatch/actions/workflows/published.yml"><img alt="Published artifacts" src="https://img.shields.io/github/actions/workflow/status/Booyaka101/rimpatch/published.yml?branch=main&amp;label=published&amp;style=flat-square&amp;labelColor=181816"></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-MIT-5c5a54?style=flat-square&amp;labelColor=181816"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick Start</a>&nbsp;&middot;&nbsp;<a href="#pipeline">Pipeline</a>&nbsp;&middot;&nbsp;<a href="#diagnostics">Diagnostics</a>&nbsp;&middot;&nbsp;<a href="#github-action">GitHub Action</a>&nbsp;&middot;&nbsp;<a href="#telemetry">Telemetry</a>&nbsp;&middot;&nbsp;<a href="#reference">Reference</a>
</p>

RimWorld applies your `Patches/**/*.xml` to the combined Def tree at load time. When a def you target gets renamed or moved, your `<Operation>` silently matches nothing and the only signal is a line buried in the player's log:

```text
Failed to find a node with the given xpath: Defs/ThingDef[defName="Gun_Autopistol"]/statBases
```

You find out when a player opens an issue. **rimpatch** is a single static Rust binary that assembles the same Def tree the game would assemble, runs every operation against it in load order, and tells you which ones match zero nodes, with file, line, mod, class, and xpath. No game launch, no C#, no Python runtime, and no bundled game data.

> **PyPI freeze:** The legacy Python package on PyPI stays frozen at `1.2.0` (and the floating `v1` GitHub Action tag remains frozen on Python `1.x`). Version `2.0.0` and newer ship as pure-Rust single binaries (`rimpatch.exe`, `rimpatch-linux-x86_64`, `rimpatch-macos-aarch64`) on [GitHub Releases](https://github.com/Booyaka101/rimpatch/releases) with `SHA256SUMS.txt`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/demo-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/demo-light.svg">
  <img alt="rimpatch terminal replay showing clean check and missing Core findings" src=".github/assets/demo-dark.svg" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-dark.svg" width="100%">
</picture>

## Quick Start

Download the prebuilt binary for your platform from [GitHub Releases](https://github.com/Booyaka101/rimpatch/releases) (`rimpatch.exe`, `rimpatch-linux-x86_64`, or `rimpatch-macos-aarch64`), verify it against `SHA256SUMS.txt`, and place it on `PATH`.

Or build from source with Rust 1.85 or newer:

```bash
cargo install --git https://github.com/Booyaka101/rimpatch --locked
```

Legacy Python `1.2.0` remains available on PyPI (frozen, no further Python releases):

```bash
pip install rimpatch==1.2.0
```

Stand in your mod folder and run it. rimpatch treats the current folder as the mod and finds your RimWorld install on its own, including Steam libraries on other drives:

```text
$ cd MyMod
$ rimpatch check
rimpatch: note: checking the current folder as a mod: D:\Mods\MyMod
rimpatch: note: using the RimWorld install at D:\SteamLibrary\steamapps\common\RimWorld
0 findings (2830 operations checked)
```

Vanilla defs are read from that install. rimpatch never ships game data. If detection guesses wrong or finds nothing, point at the paths directly:

```bash
rimpatch check --game "C:/Program Files (x86)/Steam/steamapps/common/RimWorld" --mods ./MyMod
```

`rimpatch where` prints what it found, and when it finds nothing, every path it tried.

In CI, where the game is not installed, check the checkout against sibling checkouts of the mods it declares in `About.xml`:

```bash
rimpatch check --repo .
```

Exit code is `0` when clean, `1` when there are findings, and `2` when rimpatch itself could not run (bad path, unreadable `ModsConfig.xml`).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-dark.svg" width="100%">
</picture>

## Pipeline

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/pipeline-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/pipeline-light.svg">
  <img alt="rimpatch 5-stage static checking pipeline: Discover, Order, Load Defs, Evaluate, Report" src=".github/assets/pipeline-dark.svg" width="100%">
</picture>

Which patches resolve depends entirely on what loaded before them. rimpatch mirrors RimWorld's load order rules, applies `LoadFolders.xml` and `MayRequire` gating before running any xpath, skips def inheritance resolution (since RimWorld patches before resolving `ParentName`), and evaluates relative xpaths from the document node just as `XmlDocument.SelectNodes` does.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-dark.svg" width="100%">
</picture>

## Diagnostics

Combat Extended's `Patches/Core/Stats/Stats.xml` opens with an operation expecting Core's `Flammability` StatDef. Compare running it standalone against running it with RimWorld 1.6 and all five expansions:

```diff
- $ rimpatch check --mods ./CombatExtended
- 1401 findings in 96 files (1459 operations checked, 4.3s), 52 operations from mod assemblies not evaluated
+ $ rimpatch check --game "D:/SteamLibrary/steamapps/common/RimWorld" --mods ./CombatExtended
+ 0 findings (2830 operations checked), 68 operations from mod assemblies not evaluated
```

Without Core, the first operation stops at `Defs` and reports `deepest match` where the assumption broke:

```text
$ rimpatch check --mods ./CombatExtended
Patches/Core/Stats/Stats.xml:6  PatchOperationAdd  matched 0 nodes
  xpath: Defs/StatDef[defName="Flammability"]
  deepest match: Defs (1 node) - no StatDef with defName="Flammability" among active mods
  mod: CETeam.CombatExtended

... one of these for every Core def Combat Extended expects ...

1401 findings in 96 files (1459 operations checked, 4.3s), 52 operations from mod assemblies not evaluated
```

Add the game and all 2,830 operations in Combat Extended's real `Patches` tree resolve against a real RimWorld 1.6 install with all five expansions:

```text
$ rimpatch check --game "D:/SteamLibrary/steamapps/common/RimWorld" --mods ./CombatExtended
0 findings (2830 operations checked), 68 operations from mod assemblies not evaluated
$ echo $?
0
```

### What a real break looks like

From a 242-mod load order on a live install. Alpha Animals renamed a base def, so a patch in Rim of Madness - Bones lands nowhere and takes 76 later operations with it, because `PatchOperationSequence` stops at the first child that fails:

```text
Patches/BonelessAlphaAnimals.xml:23  PatchOperationAdd  matched 0 nodes
  xpath: /Defs/ThingDef[@Name="AA_PseudoBaseMechanoid"]/statBases
  deepest match: Defs (1 node) - no ThingDef with @Name="AA_PseudoBaseMechanoid" among active mods
  in: PatchOperationFindMod > PatchOperationSequence > PatchOperationAdd
  skipped as a result: PatchOperationAdd (line 30), PatchOperationAdd (line 36), PatchOperationAdd (line 42), PatchOperationAdd (line 48), PatchOperationAdd (line 54), and 71 more
  mod: sihv.rombones
```

When a def looks renamed rather than gone, you get candidates:

```text
Patches/ButcherRotten.xml:3  PatchOperationReplace  matched 0 nodes
  xpath: Defs/RecipeDef[defName="ButcherCorpseRotten"]/recipeUsers
  deepest match: Defs (1 node) - no RecipeDef with defName="ButcherCorpseRotten" among active mods
  did you mean: ButcherCorpseFlesh, ButcherCorpseMechanoid
  mod: sihv.rombones
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-dark.svg" width="100%">
</picture>

## GitHub Action

`action.yml` at the repo root downloads the verified Rust release binary (`SHA256SUMS.txt`) and runs `rimpatch check --format github`, so findings land as inline annotations on the changed lines without setting up Python.

```yaml
name: Patches
on: [push, pull_request]

jobs:
  rimpatch:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      # Check out whatever your About.xml declares as a modDependency, next to your mod.
      - uses: actions/checkout@v4
        with:
          repository: CombatExtended-Continued/CombatExtended
          path: ../CombatExtended

      - uses: Booyaka101/rimpatch@v2
        with:
          repo: .
```

Inputs: `repo`, `mods` (one path per line), `game`, `mods-config`, `game-version`, `baseline`, `strict`, `warnings`, `fail-on-findings`, `sarif-file` (optional path for SARIF 2.1.0 output), `version` (empty for latest GitHub Release, `local` to build from source, or `1.x` for the frozen PyPI fallback), `python-version` (legacy input kept for `1.x` compatibility).
Outputs: `findings` (count), `report` (path to the JSON report), and `sarif` (path to the SARIF 2.1.0 report when `sarif-file` is set).

Without a RimWorld install on the runner, vanilla defs are absent, so operations targeting Core will legitimately report as unresolved. Either check out the mods you patch as siblings, or scope the action to a mod that only patches other mods.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-dark.svg" width="100%">
</picture>

## Telemetry

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/metrics-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/metrics-light.svg">
  <img alt="Measured rimpatch telemetry against Combat Extended and RimWorld 1.6" src=".github/assets/metrics-dark.svg" width="100%">
</picture>

Verified against Combat Extended's real `Patches` tree on RimWorld 1.6 with all five expansions, and verified against a 47-case CLI behavioral baseline recorded from Python `1.2.0`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/divider-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/divider-light.svg">
  <img alt="" src=".github/assets/divider-dark.svg" width="100%">
</picture>

## Reference

<details>
<summary><strong>Commands, options, and environment variables</strong></summary>

| | |
| --- | --- |
| `rimpatch check` | Run the operations and report what misses |
| `rimpatch mods` | Print the resolved load order and each mod's content folders |
| `rimpatch where` | Show the install and `ModsConfig.xml` it can find |
| `--game PATH` | RimWorld install root. Found automatically if omitted |
| `--no-game` | Do not look for an install at all |
| `--mods PATH` | A mod folder, or a folder of mod folders. Repeatable, order is load order |
| `--repo PATH` | Check this checkout and resolve its `modDependencies` from sibling folders |
| `--mods-config PATH` | Take the active list and order from a `ModsConfig.xml`, or `auto` to find it |
| `--no-auto-order` | Use the order given instead of the mods' declared rules |
| `--game-version 1.6` | Version used for `LoadFolders` and version subfolders |
| `--format text\|json\|github\|sarif` | Output format |
| `--strict` | Also report operations whose `<success>` mode hides the failure |
| `--no-warnings` | Hide warnings |
| `--exit-zero` | Always exit 0 |
| `--baseline FILE` | Accept the findings recorded in FILE, report only new ones |
| `--write-baseline FILE` | Record the current findings and exit 0 |
| `--export-priors FILE` | Write `schema_version: 1` def-owner, patcher, and suspect priors JSON for `rimbisect` |
| `--synthesize-fixes FILE` | Write verified bijective rename `PatchOperationSequence` fixes to XML or JSON |

Environment: `RIMWORLD_DIR` and `RIMWORLD_CONFIG_DIR` point detection straight at an install or a Config folder. `RIMPATCH_NO_AUTODETECT=1` turns detection off entirely, so a run cannot depend on what happens to be installed. Set it in CI for reproducibility.

</details>

<details>
<summary><strong>Adopting it on a mod that is already broken (baselines)</strong></summary>

A mod with a dozen stale patches would go red the day you add this, and a permanently red check gets deleted rather than fixed. Record what is already broken and CI will only fail on what you break next:

```text
$ rimpatch check --write-baseline rimpatch-baseline.json
wrote 12 finding(s) to rimpatch-baseline.json. Commit it, then pass --baseline to report only what is new.

$ rimpatch check --baseline rimpatch-baseline.json
0 findings (412 operations checked), 12 accepted by the baseline
```

Commit the file. From then on a new break comes through on its own:

```text
$ rimpatch check --baseline rimpatch-baseline.json
Patches/Guns.xml:14  PatchOperationAdd  matched 0 nodes
  xpath: Defs/ThingDef[defName="Gun_Autopistol"]/statBases
  ...
1 finding in 1 file (413 operations checked, 0.4s), 12 accepted by the baseline
```

Fix one and rimpatch tells you the entry is dead: `2 baseline entries no longer needed`. Regenerate with `--write-baseline` to clear them. Entries are matched on mod, file, class, and xpath, and deliberately **not** on line number, so adding a comment above an operation does not silently un-baseline everything below it.

The GitHub Action takes the same file via the `baseline` input.

</details>

<details>
<summary><strong>Getting the load order right</strong></summary>

- `--mods-config auto` is the exact answer: the active list and order the game itself will use, found for you. Pass a path instead if you keep it somewhere unusual. `rimpatch where` shows which one it picked.
- Otherwise official content loads first, then your mods are ordered by what they declare: `modDependencies`, `loadAfter`, `loadBefore`, the `force*` variants, and their `*ByVersion` blocks for the active game version (with `<vX.Y>` overriding the unversioned tag, and `<alternativePackageIds>` satisfying dependencies and ordering edges). Anything the mods do not constrain keeps the order you gave. `--no-auto-order` turns this off and uses your order verbatim.
- Mods you pass that are not in the `ModsConfig.xml` you gave are still checked, and are still ordered by those declared rules. They are listed in a note so it is clear they are not part of the active list.
- If a mod declares a `modDependencies` entry that is not loaded at all, and that mod has operations matching nothing, rimpatch says so. Those findings usually say more about the load order than about the mod.
- `rimpatch mods ...` prints the resolved order and each mod's content folders, which is the fastest way to see why something did or did not load.

</details>

<details>
<summary><strong>What rimpatch models (12 built-in operations + FindMod + CE/VEF)</strong></summary>

Every one of these is a place a naive checker would invent failures that the game never reports:

| Behaviour | What rimpatch does |
| --- | --- |
| `PatchOperationSequence` | Runs children in order, stops at the first failure, reports that child and lists the ones skipped as a result |
| `PatchOperationTest` | Reports success or failure, mutates nothing |
| `PatchOperationConditional` | Its own xpath matching nothing is normal, not a finding; runs `<match>` or `<nomatch>` |
| `PatchOperationFindMod` | Taking the `<nomatch>` branch because the named mods are inactive is normal, not a finding |
| `<success>Always</success>` | A failure the author asked to ignore, suppressed unless `--strict` |
| `<success>Invert</success>` | Failure is the intended result, handled as the game does |
| `MayRequire` / `MayRequireAnyOf` | Gated nodes are dropped at load time, before any xpath runs, in both defs and patch files |
| `LoadFolders.xml` | `IfModActive` / `IfModNotActive` are an OR, `IfModActiveAll` / `IfModNotActiveAll` an AND |
| Def inheritance | Not resolved, because the game applies patches *before* resolving `ParentName`. A patch cannot see an inherited field, and rimpatch cannot either |
| Relative xpaths | `Defs/StatDef[...]` is evaluated from the document node, as `XmlDocument.SelectNodes` does. Roughly 40% of real-world patch xpaths are written this way |

All twelve built-in operation classes are implemented: `Add`, `Insert`, `Remove`, `Replace`, `AttributeAdd`, `AttributeSet`, `AttributeRemove`, `AddModExtension`, `SetName`, `Sequence`, `Test`, `Conditional`, plus `FindMod` and static handlers for common Combat Extended and Vanilla Expanded Framework patch operations (`PatchOperationMakeGunCECompatible`, `PatchOperationAddOrReplace`, `PatchOperationFindModAll`, `PatchOperationPatchedBy`, and aliases).

</details>

<details>
<summary><strong>Findings, warnings, and output formats</strong></summary>

Findings set the exit code. Kinds: `no-match`, `bad-xpath` (the xpath does not parse), `bad-operation` (a class is missing something it needs), `unknown-operation` (a misspelled built-in such as `PatchOperationsequence`), `parse-error` (malformed XML, reported with file and line while every other file still loads).

Warnings never affect the exit code and are hidden with `--no-warnings`: duplicate defNames across active mods, a patch file whose root is not `<Patch>`, a `PatchOperationSequence` with an empty `<operations>` list, unreadable `About.xml`.

Output formats: `--format text` (default), `--format json` for tooling, `--format github` for inline annotations, and `--format sarif` for SARIF 2.1.0 Code Scanning (upload with `github/codeql-action/upload-sarif` via the action's `sarif-file` input and `sarif` output):

```text
::error file=Patches/Core/Stats/Stats.xml,line=6,title=PatchOperationAdd::matched 0 nodes%0Axpath: Defs/StatDef[defName="Flammability"]%0A...
```

The JSON report carries the full skipped list, the diagnosis, synthesized rename fixes, and a summary with `operationsChecked`, `defsLoaded`, `nodesGatedByMayRequire`, and the mods in load order.

</details>

<details>
<summary><strong>Limitations, tests, and audience</strong></summary>

**Limitations**

- Unsupported operation classes provided by mod assemblies cannot be evaluated without running C#. They are counted in the summary and never reported as findings.
- rimpatch checks whether an xpath resolves. It does not check that the value you patch in is a field the game's classes actually have; that needs `Assembly-CSharp.dll`.
- `PatchOperationFindMod` matches on mod name, as the game does, and falls back to packageId.
- Vanilla defs come from your own install via `--game`. No game data is bundled.

**Tests**

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

**Who this is for**

Anyone who ships a RimWorld mod with a `Patches/` folder and keeps the source in git. There are roughly 500 repos tagged `rimworld-mod` on GitHub and about 53,000 XML files using `PatchOperationAdd`, so the thing it checks is everywhere, but the audience that can wire it into CI is the subset who version their mod rather than editing straight in the Workshop folder.

It is not a mod manager and not a player-facing tool. If you do not write patches, it has nothing to tell you.

</details>

---

**Support:** If rimpatch saves you time catching broken patches, you can support maintenance via [GitHub Sponsors](https://github.com/Booyaka101/rimpatch).

**License:** [MIT](LICENSE).
