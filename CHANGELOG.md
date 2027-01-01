# Changelog

All notable changes to rimpatch are recorded here. This project follows
[Semantic Versioning](https://semver.org/).

## 2.2.0 - 2027-01-01

### Added

- Native `--format sarif` (SARIF 2.1.0) output for GitHub Code Scanning, declaring all 5
  error rules (`no-match`, `bad-xpath`, `bad-operation`, `unknown-operation`, `parse-error`)
  and all 5 warning rules (`duplicate-defname`, `patch-root`, `dead-operation`,
  `mod-metadata`, `missing-dependency`) when warnings are enabled, plus dynamic fallback
  descriptors for any unrecognized finding kind.
- Deterministic FNV-1a 64-bit `partialFingerprints.primaryLocationLineHash` derived from
  `baseline::fingerprint(finding)`, repo-relative `artifactLocation.uri` values, 1-based
  `region.startLine`, detailed `message.text`, and `properties` (`mod`, `opClass`, `xpath`,
  `chain`, `skippedCount`).
- Optional `sarif-file` input and `sarif` output on the composite GitHub Action in
  `action.yml`, ready for `github/codeql-action/upload-sarif`.

### Fixed

- Resolved macOS `.app` bundle `Data/` and `Version.txt` paths (`Contents/Resources/...`,
  `Contents/...`, and nested `RimWorldMac.app/Contents/...`) via `resolve_data_dir()` and
  `resolve_version_file()` in `looks_like_game()`, `discover_game_mods()`, and
  `game_version_iter()`, and updated the missing-data error message to mention
  `RimWorld.exe`, `RimWorldWin64.exe`, and `RimWorldMac.app`.
- Extended Linux/Steam Deck `ModsConfig.xml` discovery to scan Proton
  `steamapps/compatdata/294100/pfx/drive_c/users/steamuser/AppData/LocalLow/Ludeon Studios/RimWorld by Ludeon Studios/Config`
  across every library returned by `steam_libraries()` (covering `~/.local/share/Steam`,
  Flatpak Steam, and SD-card libraries from `libraryfolders.vdf`), deduplicated across
  symlinked Steam roots even before `compatdata` exists.

## 2.1.0 - 2026-12-30

### Added

- Version-scoped `About.xml` resolution for `<modDependenciesByVersion>`,
  `<loadAfterByVersion>`, `<forceLoadAfterByVersion>`, `<loadBeforeByVersion>`, and
  `<forceLoadBeforeByVersion>` matching RimWorld's `Verse.ModMetaData` precedence: an
  explicit `<vX.Y>` block (including an empty `<v1.6 />`) overrides the corresponding
  unversioned tag for that version.
- `<alternativePackageIds>` support on `<modDependencies>` entries so alternate or forked
  package IDs satisfy missing-dependency checks, link load-order edges, and resolve in
  `--repo` sibling discovery.

### Fixed

- Stopped globbing `<modDependenciesByVersion>/*/li` across every game version, which
  pulled obsolete legacy dependencies (such as 1.4/1.5 `HugsLib`) into 1.6 and 1.7 checks.
- Read `ModsConfig.xml` before `--repo` sibling resolution so the detected game version
  drives both sibling dependency lookup and load-order resolution.

## 2.0.0 - 2026-12-30

### Changed

- Ported `rimpatch` from Python (`lxml`, `click`) to a single static pure-Rust binary
  (`edition = "2021"`, MSRV `1.85`, MIT), eliminating Python and C/libxml2 runtime
  dependencies.
- Replaced `lxml` with a pure-Rust arena XML DOM (UTF-8 BOM support, exact 1-based line
  tracking for nodes and parse errors, entity unescaping, and indented XML rendering) and
  a full XPath 1.0 parser and evaluator with O(depth) document-order comparison,
  descendant step fusion, and zero-allocation fast paths for common RimWorld predicates.
- Updated `action.yml` to download verified Rust release binaries (`SHA256SUMS.txt`),
  support `version: local` source builds, and retain legacy `1.x` PyPI fallback.
- Replaced Python CI and PyPI release workflows with cross-platform Rust CI and GitHub
  Release workflows publishing `rimpatch.exe`, `rimpatch-linux-x86_64`,
  `rimpatch-macos-aarch64`, and `SHA256SUMS.txt`. PyPI remains frozen at `1.2.0` and the
  floating `v1` action tag is untouched.

### Fixed

- Normalized Windows registry `SteamPath` forward slashes before deduplicating Steam
  library paths in `rimpatch where` and auto-discovery.
- Preserved deterministic load-order tie-breaking for duplicate `defName` warnings when
  two mods share the same relative file path and line number.

## 1.2.0 - 2026-12-20

### Added

- `--export-priors <json>` on `rimpatch check` emitting a `schema_version: 1` def-owner
  and patch-target graph (`mods`, `def_owners`, `def_patchers`, `finding_counts`,
  `duplicate_defs`, `suspect_package_ids`) matching `rimbisect --priors`.
- Declarative static operation summaries (`FRAMEWORK_OPERATIONS`) and safe handlers for
  common Combat Extended and Vanilla Expanded Framework patch operations (including
  `CombatExtended.PatchOperationMakeGunCECompatible`,
  `CombatExtended.PatchOperationAddModExtension`, `CombatExtended.PatchOperationFindMod`,
  `CombatExtended.PatchOperationPatchedBy`, and `PatchOperationAddOrReplace` /
  `VFECore.*` / `VEF.*` variants), keeping unsupported custom assembly operations in
  `unknown_classes`.
- High-confidence bijective rename `PatchOperationSequence` fix synthesis
  (`synthesize_rename_fixes` / `--synthesize-fixes <path>` / `synthesizedFixes` in JSON
  output), gated by re-running each synthesized patch against a deep copy of the Def tree
  so only verified patches (`effective_ok`, `worker_ok`, `matched > 0`) are emitted.

## 1.1.0 - 2026-08-24

### Fixed

- Mods outside the given `ModsConfig.xml` were appended in whatever order the disk
  returned, with none of their declared `loadAfter` or `modDependencies` rules applied.
  A mod could land ahead of the dependency it says it loads after, and every patch that
  needed what the dependency contributes then reported as unresolved. On a real 242-mod
  run this was 8 of 10 findings: Pawnmorpher sat at position 44 with Humanoid Alien
  Races, which it declares `loadAfter`, at 238. Those extras are now ordered by the same
  declared rules already used when there is no `ModsConfig.xml`, and the run drops to
  the 2 findings that are real.
- The README undercounted the worked example by one. `PatchOperationSequence` takes 76
  later operations with it, not 75.

### Added

- A warning naming a `modDependencies` entry that is not in the load order, raised only
  for mods that also have operations matching nothing, so it explains findings rather
  than linting metadata. With no vanilla defs loaded at all the existing missing-Core
  hint takes precedence, because that is the real cause and naming a dependency on top
  of it misleads.
- A note listing mods that were checked despite not being active in the `ModsConfig.xml`
  that was supplied.
- `starvedMods` in the JSON summary.

## 1.0.0 - 2026-08-23

First release.

### Added

- `rimpatch check` assembles the Def tree the game would assemble and runs every
  PatchOperation against it in load order, reporting the ones that match zero nodes with
  file, line, mod, class and xpath.
- All twelve built-in operation classes plus `PatchOperationFindMod`.
- Deepest-matching-prefix diagnosis, with near-miss defName suggestions when a def looks
  renamed rather than removed.
- Automatic discovery of the RimWorld install, including Steam libraries on other drives
  via `libraryfolders.vdf`, on Windows, macOS and Linux. Override with `RIMWORLD_DIR`,
  disable with `--no-game` or `RIMPATCH_NO_AUTODETECT=1`.
- `rimpatch check` with no arguments treats the current folder as the mod.
- `rimpatch mods` prints the resolved load order and each mod's content folders.
- `rimpatch where` shows the install and `ModsConfig.xml` it can find, and every path it
  looked at when it cannot.
- Load order from `--mods-config`, including `--mods-config auto`. Without one, mods are
  ordered by their declared `modDependencies`, `loadAfter`, `loadBefore` and the `force*`
  variants; `--no-auto-order` keeps the order given.
- `LoadFolders.xml` support, including `IfModActive`/`IfModNotActive` as an OR and
  `IfModActiveAll`/`IfModNotActiveAll` as an AND.
- `MayRequire` and `MayRequireAnyOf` gating in both def and patch files, applied before
  any xpath runs.
- `text`, `json` and `github` output formats. Exit 0 clean, 1 findings, 2 error.
- Warnings for duplicate defNames, a patch root that is not `<Patch>`, an empty
  `<operations>` list and unreadable `About.xml`. Warnings never change the exit code.
- `--write-baseline` and `--baseline`, so a mod with existing breakage can adopt this in
  CI and only fail on what it breaks next. Entries are matched on mod, file, class and
  xpath, never on line number. Entries that no longer occur are reported as unneeded.
- A composite GitHub Action at the repo root with `findings` and `report` outputs, and a
  `baseline` input.

### Notes

- Relative xpaths such as `Defs/StatDef[...]` are evaluated from the document node, the
  way `XmlDocument.SelectNodes` does. About 40% of real-world patch xpaths depend on this.
- Def inheritance is deliberately not resolved, because the game applies patches before
  resolving `ParentName`.
- Operation classes provided by mod assemblies cannot be evaluated without running C#.
  They are counted in the summary and never reported as findings.
