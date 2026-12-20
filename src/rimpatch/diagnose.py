"""Turn "matched 0 nodes" into "the StatDef you named is not there".

Walks the failing xpath one location step at a time and reports the deepest prefix that
still selects something, which is where the author's assumption stopped being true.
"""

from __future__ import annotations

import copy
import difflib
import json
import re
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import TYPE_CHECKING

from lxml import etree

from .defs import DefDatabase
from .errors import RimpatchError
from .operations import (
    BadXPath,
    Context,
    Operation,
    OpMakeGunCECompatible,
    OpSequence,
    parse_operation,
    split_union,
)
from .xmlutil import normalise_package_id

if TYPE_CHECKING:
    from .engine import Finding

_PREDICATE = re.compile(r"""^\s*(@?[\w:.\-]+)\s*=\s*(['"])(.*?)\2\s*$""", re.S)
_STEP = re.compile(r"^([\w:.\-*@]+)(?:\[(.*)\])?$", re.S)

RENAME_MIN_SIMILARITY = 0.75
RENAME_MIN_MARGIN = 0.08


@dataclass(frozen=True)
class SynthesizedFix:
    mod: str
    rel_path: str
    line: int
    def_type: str
    old_def_name: str
    new_def_name: str
    similarity: float
    original_xpath: str
    fixed_xpath: str
    matched: int
    verified: bool
    patch_xml: str

    def to_dict(self) -> dict[str, object]:
        return {
            "mod": self.mod,
            "file": self.rel_path,
            "line": self.line,
            "defType": self.def_type,
            "oldDefName": self.old_def_name,
            "newDefName": self.new_def_name,
            "similarity": self.similarity,
            "originalXpath": self.original_xpath,
            "fixedXpath": self.fixed_xpath,
            "matched": self.matched,
            "verified": self.verified,
            "patchXml": self.patch_xml,
        }


@dataclass(frozen=True)
class Diagnosis:
    prefix: str
    matched: int
    failing_step: str
    explanation: str
    suggestions: tuple[str, ...] = ()

    def line(self) -> str:
        node_word = "node" if self.matched == 1 else "nodes"
        head = self.prefix if self.prefix else "(document root)"
        return f"deepest match: {head} ({self.matched} {node_word}) - {self.explanation}"


def split_steps(expression: str) -> list[tuple[str, str]]:
    """[(separator, step)] where separator is "", "/" or "//"."""
    steps: list[tuple[str, str]] = []
    depth = 0
    quote = ""
    current: list[str] = []
    separator = ""
    index = 0
    while index < len(expression):
        char = expression[index]
        if quote:
            current.append(char)
            if char == quote:
                quote = ""
            index += 1
            continue
        if char in "'\"":
            quote = char
            current.append(char)
            index += 1
            continue
        if char in "[(":
            depth += 1
        elif char in "])":
            depth -= 1
        if char == "/" and depth == 0:
            token = "".join(current).strip()
            if token or steps:
                steps.append((separator, token))
            separator = "//" if expression[index : index + 2] == "//" else "/"
            index += 2 if separator == "//" else 1
            current = []
            continue
        current.append(char)
        index += 1
    token = "".join(current).strip()
    if token:
        steps.append((separator, token))
    return [(sep, step) for sep, step in steps if step]


def _render(steps: list[tuple[str, str]]) -> str:
    out = []
    for index, (separator, step) in enumerate(steps):
        if index == 0:
            out.append(step if separator in ("", "/") else separator + step)
        else:
            out.append(separator + step)
    return "".join(out)


def _describe_step(step: str) -> str:
    match = _STEP.match(step)
    if match is None:
        return f"no node matching {step}"
    name, predicate = match.group(1), match.group(2)
    if name.startswith("@"):
        return f"no {name} attribute"
    if predicate:
        inner = _PREDICATE.match(predicate)
        if inner is not None:
            key, quote, value = inner.group(1), inner.group(2), inner.group(3)
            subject = "any element" if name == "*" else name
            return f"no {subject} with {key}={quote}{value}{quote}"
        subject = "element" if name == "*" else name
        return f"no {subject} matching [{predicate}]"
    if name == "*":
        return "no child element"
    return f"no <{name}> child"


def _step_parts(step: str) -> tuple[str, str, str]:
    """(element name, predicate key, predicate value) - empty strings when absent."""
    match = _STEP.match(step)
    if match is None:
        return "", "", ""
    name, predicate = match.group(1), match.group(2) or ""
    inner = _PREDICATE.match(predicate) if predicate else None
    if inner is None:
        return name, "", ""
    return name, inner.group(1), inner.group(3)


def diagnose(expression: str, ctx: Context, database: DefDatabase) -> Diagnosis | None:
    """Deepest prefix of `expression` that still matches, and why the next step does not."""
    branch = split_union(expression)[0].strip()
    steps = split_steps(branch)
    if not steps:
        return None

    best_prefix: list[tuple[str, str]] = []
    best_count = 0
    for index in range(len(steps)):
        candidate = steps[: index + 1]
        rendered = _render(candidate)
        try:
            matched = ctx.select(rendered)
        except BadXPath:
            break
        if not matched:
            break
        best_prefix = candidate
        best_count = len(matched)
    else:
        # Every step matched: the union as a whole failed for another reason.
        return None

    failing = steps[len(best_prefix)]
    explanation = _describe_step(failing[1])
    if len(best_prefix) <= 1:
        explanation += " among active mods"
    elif best_prefix:
        explanation += f" under {best_prefix[-1][1]}"

    return Diagnosis(
        prefix=_render(best_prefix),
        matched=best_count,
        failing_step=failing[1],
        explanation=explanation,
        suggestions=_suggest(failing[1], database),
    )


def _suggest(step: str, database: DefDatabase) -> tuple[str, ...]:
    """Near-miss defNames, which is what a renamed def looks like from the outside."""
    name, key, value = _step_parts(step)
    if key != "defName" or not value:
        return ()
    if name and name != "*":
        candidates = database.def_names(name)
        if not candidates:
            known = database.all_def_types()
            close = difflib.get_close_matches(name, known, n=3, cutoff=0.75)
            if close:
                return tuple(f"def type {other} exists" for other in close)
            return ()
    else:
        candidates = sorted(
            {source.def_name for source in database.sources.values() if source.def_name}
        )
    close = difflib.get_close_matches(value, candidates, n=3, cutoff=0.7)
    return tuple(close)


def _rewrite_xpath_defname(
    xpath: str, def_type: str, old_def_name: str, new_def_name: str
) -> str | None:
    pattern = re.compile(
        rf"(\b{re.escape(def_type)}\s*\[\s*defName\s*=\s*(['\"]))"
        rf"{re.escape(old_def_name)}"
        rf"(\2\s*\])"
    )
    updated, count = pattern.subn(
        lambda match: f"{match.group(1)}{new_def_name}{match.group(3)}", xpath
    )
    if count == 0 or updated == xpath:
        return None
    return updated


def _build_sequence_element(
    failing_op: Operation,
    original_xpath: str,
    def_type: str,
    old_def_name: str,
    new_def_name: str,
) -> tuple[etree._Element, str] | None:
    fixed_el = copy.deepcopy(failing_op.element)
    fixed_el.tail = None

    if (
        isinstance(failing_op, OpMakeGunCECompatible)
        and fixed_el.find("xpath") is None
        and fixed_el.find("defName") is not None
    ):
        defname_el = fixed_el.find("defName")
        assert defname_el is not None
        defname_el.text = new_def_name
        fixed_xpath = _rewrite_xpath_defname(
            original_xpath, def_type, old_def_name, new_def_name
        ) or f'Defs/{def_type}[defName="{new_def_name}"]'
    else:
        xpath_el = fixed_el.find("xpath")
        if xpath_el is None:
            return None
        fixed_xpath = _rewrite_xpath_defname(
            original_xpath, def_type, old_def_name, new_def_name
        )
        if fixed_xpath is None:
            return None
        xpath_el.text = fixed_xpath

    fixed_el.tag = "li"
    seq_el = etree.Element("Operation", Class="PatchOperationSequence")
    ops_el = etree.SubElement(seq_el, "operations")
    ops_el.append(fixed_el)
    return seq_el, fixed_xpath


def _verify_sequence_fix(
    seq_el: etree._Element, failing_op: Operation, ctx: Context
) -> int | None:
    """Run synthesized PatchOperationSequence on a deep copy of ctx.tree; return matched count."""
    sandbox_ctx = Context(
        tree=copy.deepcopy(ctx.tree),
        active_ids=ctx.active_ids,
        active_names=ctx.active_names,
    )
    seq_op = parse_operation(copy.deepcopy(seq_el), failing_op.path, failing_op.rel_path)
    seq_outcome = seq_op.apply(sandbox_ctx)
    if not (seq_outcome.effective_ok and seq_outcome.worker_ok):
        return None
    if not isinstance(seq_op, OpSequence) or not seq_op.children:
        return None
    child_outcome = seq_op.children[0].outcome
    if (
        child_outcome is None
        or not child_outcome.effective_ok
        or not child_outcome.worker_ok
        or child_outcome.matched is None
        or child_outcome.matched <= 0
    ):
        return None
    return child_outcome.matched


def synthesize_rename_fixes(
    candidates: list[tuple[Finding, Operation]],
    ctx: Context,
    database: DefDatabase,
    *,
    min_similarity: float = RENAME_MIN_SIMILARITY,
    min_margin: float = RENAME_MIN_MARGIN,
) -> list[tuple[Finding, SynthesizedFix]]:
    """Synthesize and verify high-confidence bijective defName rename PatchOperationSequence fixes."""
    by_def_type: dict[str, list[tuple[Finding, Operation, str, str]]] = defaultdict(list)

    for finding, failing_op in candidates:
        if finding.kind != "no-match" or finding.diagnosis is None or not finding.xpath:
            continue
        if finding.suppressed_by:
            continue
        def_type, key, missing_def = _step_parts(finding.diagnosis.failing_step)
        if key != "defName" or not missing_def or not def_type or def_type == "*":
            continue
        existing = database.def_names(def_type)
        if not existing or missing_def in existing:
            continue
        mod_key = normalise_package_id(finding.mod)
        by_def_type[def_type].append((finding, failing_op, mod_key, missing_def))

    verified_fixes: list[tuple[Finding, SynthesizedFix]] = []

    for def_type, items in by_def_type.items():
        existing = database.def_names(def_type)
        existing_set = set(existing)

        claimants: dict[str, set[str]] = defaultdict(set)
        provisional: dict[tuple[str, str], tuple[str, float]] = {}

        unique_keys = sorted({(mod_key, missing_def) for _, _, mod_key, missing_def in items})
        for mod_key, missing_def in unique_keys:
            already_matched = ctx.matched_defs_by_mod.get(mod_key, frozenset()) & existing_set
            unmatched_pool = [name for name in existing if name not in already_matched]
            if not unmatched_pool:
                continue

            ranked = sorted(
                (
                    (difflib.SequenceMatcher(None, missing_def, candidate).ratio(), candidate)
                    for candidate in unmatched_pool
                ),
                key=lambda pair: (-pair[0], pair[1]),
            )
            best_score, best_name = ranked[0]
            if best_score < min_similarity:
                continue

            # Record claim before margin filtering so contested targets are never silently assigned.
            claimants[best_name].add(missing_def)

            if len(ranked) > 1 and (best_score - ranked[1][0]) < min_margin:
                continue

            if already_matched:
                best_matched_score = max(
                    difflib.SequenceMatcher(None, missing_def, matched_name).ratio()
                    for matched_name in already_matched
                )
                if best_matched_score >= best_score:
                    continue

            provisional[(mod_key, missing_def)] = (best_name, best_score)

        # Enforce bijectivity: a target defName may only map to a single distinct missing defName.
        bijective = {
            key: value
            for key, value in provisional.items()
            if len(claimants[value[0]]) == 1
        }

        for finding, failing_op, mod_key, missing_def in items:
            resolved = bijective.get((mod_key, missing_def))
            if resolved is None:
                continue
            target_def, similarity = resolved
            built = _build_sequence_element(
                failing_op, finding.xpath, def_type, missing_def, target_def
            )
            if built is None:
                continue
            seq_el, fixed_xpath = built
            matched = _verify_sequence_fix(seq_el, failing_op, ctx)
            if matched is None:
                continue

            render_el = copy.deepcopy(seq_el)
            etree.indent(render_el, space="  ")
            patch_xml = etree.tostring(render_el, encoding="unicode")
            fix = SynthesizedFix(
                mod=finding.mod,
                rel_path=finding.rel_path,
                line=finding.line,
                def_type=def_type,
                old_def_name=missing_def,
                new_def_name=target_def,
                similarity=round(similarity, 4),
                original_xpath=finding.xpath,
                fixed_xpath=fixed_xpath,
                matched=matched,
                verified=True,
                patch_xml=patch_xml,
            )
            verified_fixes.append((finding, fix))

    return verified_fixes


def write_synthesized_fixes(path: Path, fixes: list[SynthesizedFix]) -> int:
    """Write verified synthesized fixes to an XML (<Patch>) or JSON file."""
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.suffix.lower() == ".json":
            payload = {
                "schema_version": 1,
                "fixes": [fix.to_dict() for fix in fixes],
            }
            path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
        else:
            root = etree.Element("Patch")
            for fix in fixes:
                root.append(
                    etree.Comment(
                        f" {fix.mod} {fix.rel_path}:{fix.line} "
                        f"({fix.def_type}: {fix.old_def_name} -> {fix.new_def_name}) "
                    )
                )
                root.append(etree.fromstring(fix.patch_xml.encode("utf-8")))
            etree.indent(root, space="  ")
            xml_bytes = etree.tostring(
                root, encoding="utf-8", xml_declaration=True, pretty_print=True
            )
            path.write_bytes(xml_bytes)
    except OSError as exc:
        raise RimpatchError(f"could not write synthesized fixes {path}: {exc}") from exc
    return len(fixes)


__all__ = [
    "RENAME_MIN_MARGIN",
    "RENAME_MIN_SIMILARITY",
    "Diagnosis",
    "SynthesizedFix",
    "diagnose",
    "split_steps",
    "synthesize_rename_fixes",
    "write_synthesized_fixes",
]
