"""Walk every mod's Patches folder in load order and collect what no longer resolves."""

from __future__ import annotations

import json
import time
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

from lxml import etree

from .defs import DefDatabase, load_defs, xml_files
from .diagnose import Diagnosis, SynthesizedFix, diagnose, synthesize_rename_fixes
from .discover import OFFICIAL_ORDER, LoadOrder, Mod
from .errors import RimpatchError
from .operations import (
    Context,
    Operation,
    Outcome,
    Success,
    describe_chain,
    parse_operation,
)
from .xmlutil import (
    apply_may_require,
    child_elements,
    display_path,
    normalise_package_id,
    parse_failure,
    parse_file,
)

ERROR = "error"
WARNING = "warning"


@dataclass
class Finding:
    kind: str
    severity: str
    rel_path: str
    path: Path
    line: int
    mod: str
    op_class: str
    message: str
    xpath: str = ""
    chain: str = ""
    diagnosis: Diagnosis | None = None
    suggested_fix: SynthesizedFix | None = None
    skipped: tuple[tuple[str, int], ...] = ()
    suppressed_by: str = ""
    related: tuple[str, ...] = ()


@dataclass
class Report:
    findings: list[Finding] = field(default_factory=list)
    warnings: list[Finding] = field(default_factory=list)
    operations_checked: int = 0
    operations_evaluated: int = 0
    patch_files: int = 0
    def_files: int = 0
    defs_loaded: int = 0
    gated_nodes: int = 0
    unknown_classes: dict[str, int] = field(default_factory=dict)
    mods: list[str] = field(default_factory=list)
    missing_mods: list[str] = field(default_factory=list)
    # Mods in the order whose declared dependencies are not all present.
    starved_mods: list[str] = field(default_factory=list)
    baselined: list[Finding] = field(default_factory=list)
    stale_baseline: int = 0
    vanilla_loaded: bool = True
    elapsed: float = 0.0
    game_version: str = ""
    def_owners: dict[str, list[str]] = field(default_factory=dict)
    def_patchers: dict[str, list[str]] = field(default_factory=dict)
    duplicate_defs: list[dict[str, object]] = field(default_factory=list)
    official_mods: frozenset[str] = field(default_factory=frozenset)
    synthesized_fixes: list[SynthesizedFix] = field(default_factory=list)

    @property
    def files_with_findings(self) -> int:
        return len({finding.rel_path for finding in self.findings})

    @property
    def ok(self) -> bool:
        return not self.findings

    def to_priors(self) -> dict[str, object]:
        return build_priors(self)


def _skipped_pairs(operations) -> tuple[tuple[str, int], ...]:
    return tuple((op.class_name, op.line) for op in operations)


def check(
    order: LoadOrder,
    version: str,
    *,
    strict: bool = False,
    warnings: bool = True,
) -> Report:
    """Assemble the Def tree, run every operation against it, and report the failures."""
    started = time.perf_counter()
    active = order.active_ids
    database = load_defs(order.mods, active, version)

    def_owners_sets: dict[str, set[str]] = defaultdict(set)
    for source in database.sources.values():
        if source.def_name:
            def_owners_sets[source.def_name].add(source.mod.key)

    official_ids = frozenset(mod.key for mod in order.mods if mod.official) | frozenset(
        OFFICIAL_ORDER
    )
    duplicate_defs = [
        {
            "def_type": duplicate.def_type,
            "def_name": duplicate.def_name,
            "owners": sorted({source.mod.key for source in duplicate.sources}),
        }
        for duplicate in database.duplicates()
        if not all(
            source.mod.official or source.mod.key in OFFICIAL_ORDER
            for source in duplicate.sources
        )
    ]

    report = Report(
        def_files=database.files_read,
        defs_loaded=database.def_count,
        gated_nodes=database.gated_nodes,
        mods=[mod.package_id for mod in order.mods],
        missing_mods=list(order.missing),
        vanilla_loaded=any(mod.official for mod in order.mods),
        starved_mods=sorted({package_id for package_id, _ in order.unsatisfied}),
        game_version=version,
        def_owners={name: sorted(owners) for name, owners in sorted(def_owners_sets.items())},
        duplicate_defs=duplicate_defs,
        official_mods=official_ids,
    )

    for mod, failure in database.parse_errors:
        report.findings.append(
            Finding(
                kind="parse-error",
                severity=ERROR,
                rel_path=display_path(failure.path, mod.path),
                path=failure.path,
                line=failure.line,
                mod=mod.package_id,
                op_class="XML",
                message=f"could not parse def file: {failure.message}",
            )
        )

    ctx = Context(
        tree=database.tree,
        active_ids=active,
        active_names=frozenset(mod.name.strip().lower() for mod in order.mods),
    )

    failed_ops: list[tuple[Finding, Operation]] = []
    for mod in order.mods:
        ctx.current_mod = mod.key
        folders = mod.content_folders(active, version)
        for _, path in xml_files(folders, "Patches"):
            report.patch_files += 1
            _check_patch_file(
                path, mod, ctx, database, report, failed_ops, strict=strict
            )
    ctx.current_mod = ""

    report.def_patchers = {
        name: sorted(patchers) for name, patchers in sorted(ctx.def_patchers.items())
    }
    report.operations_evaluated = ctx.evaluated

    if failed_ops:
        for finding, fix in synthesize_rename_fixes(failed_ops, ctx, database):
            finding.suggested_fix = fix
            report.synthesized_fixes.append(fix)

    if warnings:
        _add_warnings(order, database, report)
    report.elapsed = time.perf_counter() - started
    return report


def _check_patch_file(
    path: Path,
    mod: Mod,
    ctx: Context,
    database: DefDatabase,
    report: Report,
    failed_ops: list[tuple[Finding, Operation]],
    *,
    strict: bool,
) -> None:
    rel_path = display_path(path, mod.path)
    try:
        root = parse_file(path)
    except etree.XMLSyntaxError as exc:
        failure = parse_failure(path, exc)
        report.findings.append(
            Finding(
                kind="parse-error",
                severity=ERROR,
                rel_path=rel_path,
                path=path,
                line=failure.line,
                mod=mod.package_id,
                op_class="XML",
                message=f"could not parse patch file: {failure.message}",
            )
        )
        return
    except OSError as exc:
        report.findings.append(
            Finding(
                kind="parse-error",
                severity=ERROR,
                rel_path=rel_path,
                path=path,
                line=0,
                mod=mod.package_id,
                op_class="XML",
                message=f"could not read patch file: {exc}",
            )
        )
        return

    gated = apply_may_require(root, ctx.active_ids)
    if gated < 0:
        return
    report.gated_nodes += gated

    if root.tag != "Patch":
        report.warnings.append(
            Finding(
                kind="patch-root",
                severity=WARNING,
                rel_path=rel_path,
                path=path,
                line=root.sourceline or 1,
                mod=mod.package_id,
                op_class=root.tag,
                message=f"patch file root is <{root.tag}>, the game expects <Patch>",
            )
        )

    for node in child_elements(root):
        operation = parse_operation(node, path, rel_path)
        report.operations_checked += 1
        outcome = operation.apply(ctx)
        _record(operation, outcome, mod, ctx, database, report, failed_ops, strict=strict)


def _record(
    operation: Operation,
    outcome: Outcome,
    mod: Mod,
    ctx: Context,
    database: DefDatabase,
    report: Report,
    failed_ops: list[tuple[Finding, Operation]],
    *,
    strict: bool,
) -> None:
    failing = outcome.failing or operation
    _scan_tree(operation, mod, report)

    if outcome.effective_ok:
        # The author asked for this to pass regardless; only --strict cares.
        if strict and not outcome.worker_ok:
            report.findings.append(
                _finding(
                    operation, failing, outcome, mod, ctx, database,
                    suppressed_by=f"success={operation.success.value}",
                )
            )
        return

    if operation.success is Success.NEVER and not strict:
        return

    finding = _finding(operation, failing, outcome, mod, ctx, database)
    report.findings.append(finding)
    if finding.kind == "no-match":
        failed_ops.append((finding, failing))


def _scan_tree(operation: Operation, mod: Mod, report: Report) -> None:
    """Tally operations rimpatch cannot evaluate, and collect advisories."""
    from .operations import OpUnknown

    stack = [operation]
    while stack:
        current = stack.pop()
        if isinstance(current, OpUnknown) and current.from_assembly:
            report.unknown_classes[current.class_name] = (
                report.unknown_classes.get(current.class_name, 0) + 1
            )
        if current.advisory:
            report.warnings.append(
                Finding(
                    kind="dead-operation",
                    severity=WARNING,
                    rel_path=current.rel_path,
                    path=current.path,
                    line=current.line,
                    mod=mod.package_id,
                    op_class=current.class_name,
                    message=current.advisory,
                )
            )
        stack.extend(getattr(current, "children", ()) or ())
        for name in ("match", "nomatch"):
            branch = getattr(current, name, None)
            if branch is not None:
                stack.append(branch)


def _finding(
    operation: Operation,
    failing: Operation,
    outcome: Outcome,
    mod: Mod,
    ctx: Context,
    database: DefDatabase,
    *,
    suppressed_by: str = "",
) -> Finding:
    inner = failing.outcome or outcome
    kind = inner.error_kind or outcome.error_kind or "no-match"
    xpath = getattr(failing, "xpath", "") or ""
    message = inner.reason or outcome.reason or "failed"

    hint = None
    if kind == "no-match" and xpath:
        hint = diagnose(xpath, ctx, database)

    skipped = _skipped_pairs(outcome.skipped)
    if not skipped and failing is not operation:
        parent = failing.parent
        if parent is not None and parent.outcome is not None:
            skipped = _skipped_pairs(parent.outcome.skipped)

    return Finding(
        kind=kind,
        severity=ERROR,
        rel_path=failing.rel_path,
        path=failing.path,
        line=failing.line,
        mod=mod.package_id,
        op_class=failing.class_name,
        message=message,
        xpath=xpath,
        chain=describe_chain(failing) if failing.parent is not None else "",
        diagnosis=hint,
        skipped=skipped,
        suppressed_by=suppressed_by,
    )


def _add_warnings(order: LoadOrder, database: DefDatabase, report: Report) -> None:
    for duplicate in database.duplicates():
        # Ludeon's expansions deliberately override Core defs; nothing to act on there.
        if all(source.mod.official for source in duplicate.sources):
            continue
        first = duplicate.sources[0]
        others = ", ".join(
            f"{src.mod.package_id}:{src.rel_path}:{src.line}" for src in duplicate.sources[1:]
        )
        report.warnings.append(
            Finding(
                kind="duplicate-defname",
                severity=WARNING,
                rel_path=first.rel_path,
                path=first.path,
                line=first.line,
                mod=first.mod.package_id,
                op_class=duplicate.def_type,
                message=(
                    f'{duplicate.def_type} "{duplicate.def_name}" is defined '
                    f"{len(duplicate.sources)} times; the last one wins"
                ),
                related=(others,),
            )
        )

    for mod in order.mods:
        if mod.about_problem:
            report.warnings.append(
                Finding(
                    kind="mod-metadata",
                    severity=WARNING,
                    rel_path="About/About.xml",
                    path=mod.path / "About" / "About.xml",
                    line=1,
                    mod=mod.package_id,
                    op_class="About",
                    message=mod.about_problem,
                )
            )

    # Only worth saying when it explains something. A mod can declare a dependency it
    # does not need for its patches to resolve, and warning about that is metadata
    # linting rather than the job here.
    # With no vanilla defs at all every patch misses, and the missing Core is the
    # explanation; naming a dependency on top of that just sends people the wrong way.
    if not report.vanilla_loaded:
        return
    by_id = {mod.package_id: mod for mod in order.mods}
    unresolved_in = {finding.mod for finding in report.findings if finding.kind == "no-match"}
    for package_id, dependency in order.unsatisfied:
        mod = by_id.get(package_id)
        if mod is None or package_id not in unresolved_in:
            continue
        report.warnings.append(
            Finding(
                kind="missing-dependency",
                severity=WARNING,
                rel_path="About/About.xml",
                path=mod.path / "About" / "About.xml",
                line=1,
                mod=package_id,
                op_class="About",
                message=(
                    f'declares a dependency on "{dependency}", which is not in the load '
                    "order; patches in this mod can report as unresolved for that reason "
                    "alone"
                ),
            )
        )


def build_priors(report: Report) -> dict[str, object]:
    """Build the schema_version=1 priors payload for rimbisect --priors."""
    finding_counts_raw: dict[str, int] = {}
    for finding in report.findings:
        if finding.severity != ERROR:
            continue
        pid = normalise_package_id(finding.mod)
        if pid:
            finding_counts_raw[pid] = finding_counts_raw.get(pid, 0) + 1
    finding_counts = {
        pid: finding_counts_raw[pid]
        for pid in sorted(finding_counts_raw)
        if finding_counts_raw[pid] > 0
    }

    duplicate_involvement: dict[str, int] = {}
    for entry in report.duplicate_defs:
        owners = entry.get("owners", ())
        if isinstance(owners, list):
            for owner in owners:
                pid = normalise_package_id(str(owner))
                if pid:
                    duplicate_involvement[pid] = duplicate_involvement.get(pid, 0) + 1

    patched_def_counts: dict[str, int] = {}
    for patchers in report.def_patchers.values():
        for pid in patchers:
            key = normalise_package_id(pid)
            if key:
                patched_def_counts[key] = patched_def_counts.get(key, 0) + 1

    official_ids = set(report.official_mods) | set(OFFICIAL_ORDER)
    suspect_candidates = (
        set(finding_counts) | set(duplicate_involvement) | set(patched_def_counts)
    ) - official_ids
    suspect_package_ids = sorted(
        suspect_candidates,
        key=lambda pid: (
            -finding_counts.get(pid, 0),
            -duplicate_involvement.get(pid, 0),
            -patched_def_counts.get(pid, 0),
            pid,
        ),
    )

    return {
        "schema_version": 1,
        "producer": "rimpatch",
        "game_version": report.game_version,
        "mods": [normalise_package_id(pid) for pid in report.mods],
        "def_owners": {
            def_name: sorted({normalise_package_id(pid) for pid in owners})
            for def_name, owners in sorted(report.def_owners.items())
        },
        "def_patchers": {
            def_name: sorted({normalise_package_id(pid) for pid in patchers})
            for def_name, patchers in sorted(report.def_patchers.items())
        },
        "finding_counts": finding_counts,
        "duplicate_defs": list(report.duplicate_defs),
        "suspect_package_ids": suspect_package_ids,
    }


def write_priors(path: Path, report: Report) -> dict[str, object]:
    """Write the schema_version=1 priors JSON file for rimbisect."""
    payload = build_priors(report)
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    except OSError as exc:
        raise RimpatchError(f"could not write priors {path}: {exc}") from exc
    return payload


__all__ = [
    "ERROR",
    "WARNING",
    "Finding",
    "Report",
    "build_priors",
    "check",
    "write_priors",
]
