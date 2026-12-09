"""Light per-card admissibility for the mechanics training gate (Plan 2 Tasks 2, 8b).

A card may appear in a training decklist when it is:

1. **registered** -- an `assignments` key of the committed `data/card_registry.json`
   (ruling R5-revised: the artifact is a pure function of the repo, never of the
   installed `digimon_engine` wheel, which can lag the branch);
2. **lowering-covered** (Task 8b, owner decision 2026-10-21) -- every construct
   its YAML references (verbs, predicates, timings, keywords: exactly the set
   `tools.lowering_coverage` attributes to the card from the impact index) is
   `tested` BEHAVIOURALLY by the mechanics tests. A construct that is untested,
   or tested only at parse level (`parsed_only`), fails it. Reason
   `untested_lowering`; the row names the failing constructs in
   `untested_constructs`. A card with no DSL YAML (a raw_rust / hand-written
   escape-hatch card, or one not implemented at all) has no constructs to
   check: it is `untested_lowering` unless it has its own behavioural test
   module (below) -- the only evidence available for it;
3. **card-tested where it matters** (the hybrid rule) -- a DSL card whose
   `clause_count` is >= `CARD_TEST_CLAUSE_THRESHOLD` (4) OR that uses any
   construct of the protection family (`tools.lowering_coverage`'s
   `protection_constructs`) also needs its own behavioural test module: a
   declared `code/digimon-engine/tests/cards_behavioral/<set>/<card_id>.rs`
   (set = id prefix, file stem = id, lowercased, `-` -> `_`; declared from
   `cards_behavioral/main.rs` and `<set>/mod.rs`), or an existing ledger
   `test_path`. Reason `untested_card`; rows carry `needs_card_test` /
   `has_card_test`;
4. free of a **failed ledger verdict** -- its status in
   `qa/qa-reports/validated_cards_dsl.json` or `validated_cards.json` is not in
   `FAILED_VERDICT_STATUSES` -- the ledger gate `NOT_READY_LEDGER_STATUSES`
   (`PARTIAL`, `BLOCKED`, `AUDITED-DRIFT`, `AUDITED-MISSING-TESTS`) plus the
   explicit failures `FAILED`, `FAIL`, `QA-FAIL` (ruling R4-revised). This
   module owns those sets; the gauntlet imports them;
5. free of an **untriaged divergence** -- no exam row of either family
   (`clauses`, or `interactions`: `qa:` rulings and `probe:` risk probes) is
   blocking under `row_blocks`, the single home of that rule.

When several rules fail, `reason()` names the first in `REASONS` order
(unregistered > untested_lowering > untested_card > failed_verdict >
diverged_no_quirk) and `reasons()` lists them all.

The work queue for rule 2 is the committed report `qa/impact/lowering_coverage.json`
(`PYTHONPATH=code python -m tools.lowering_coverage [--check]`); this module calls
the same `build()` in-process, so the two cannot disagree on attribution.

Fingerprint staleness (ruling R1', 2026-10-21): a row whose `text_sha256` no
longer matches the printed text is `unmeasured` when it was `confirmed`, and a
`confirmed` / `unmeasured` / `unreachable` / `unavailable` row never blocks, so
staleness cannot change a decision. It never voids a `diverged` row: a recorded
divergence stays a finding until it is triaged `dcgo_quirk` or `stale` with a
citation. That is why `load()` accepts `official` for interface parity but does
not read it.

Training images ship no `qa/` and no `tests/` (ruling R5), so this module is also
the generator and checker of the committed artifact `data/card_admissibility.json`,
which covers every registered card id; `CardAdmissibility.from_artifact()` reads
it back at run time (stdlib only) and never scans tests or YAML:

    PYTHONPATH=code python -m digimon_gym.agents.card_admissibility [--check] [--out PATH]

`--check` rebuilds from the current inputs and fails when the committed file
differs in anything but `generated_at`. Run `--check` (and any write of the
committed artifact) without input overrides: the input flags are refused unless
`--out` points elsewhere. The generator needs no engine binding; it imports
`tools.lowering_coverage` (PyYAML) lazily, so the run-time reader stays stdlib-only.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Iterable, Mapping, Optional

from data_paths import CARD_ADMISSIBILITY, CARD_REGISTRY, QA_REPORTS_DIR, REPO_ROOT

ARTIFACT_VERSION = 2

# Priority order: the first failing reason is `reason()`.
UNREGISTERED = "unregistered"
UNTESTED_LOWERING = "untested_lowering"
UNTESTED_CARD = "untested_card"
FAILED_VERDICT = "failed_verdict"
DIVERGED_NO_QUIRK = "diverged_no_quirk"
REASONS = (UNREGISTERED, UNTESTED_LOWERING, UNTESTED_CARD, FAILED_VERDICT, DIVERGED_NO_QUIRK)

# The hybrid rule: a DSL card with at least this many clauses (or any protection
# construct) also needs its own behavioural test module.
CARD_TEST_CLAUSE_THRESHOLD = 4

# The ledger gate: a PARTIAL / BLOCKED card has an unimplemented printed clause,
# an AUDITED-DRIFT / AUDITED-MISSING-TESTS card failed its audit. Owned here;
# `gauntlet._NOT_READY_DSL_STATUSES` is this set.
NOT_READY_LEDGER_STATUSES = frozenset({"PARTIAL", "BLOCKED", "AUDITED-DRIFT", "AUDITED-MISSING-TESTS"})
# Explicit failures: `FAILED`, and the hand-written ledger's `FAIL` / `QA-FAIL`
# (ruling R4-revised, 2026-10-21).
EXPLICIT_FAILED_STATUSES = frozenset({"FAILED", "FAIL", "QA-FAIL"})
# A ledger status in this set, in EITHER ledger, is a failed verdict.
FAILED_VERDICT_STATUSES = NOT_READY_LEDGER_STATUSES | EXPLICIT_FAILED_STATUSES

# A diverged row with this reason compared every step it could and found no
# divergence; the scenario just ran out of DCGO steps.
TRUNCATED_PREFIX = "TRUNCATED, no divergence found"
# Triage classes that clear a diverged row -- each only with a citation.
CLEARING_TRIAGES = frozenset({"dcgo_quirk", "stale"})

EXAM_FAMILIES = ("clauses", "interactions")
BEHAVIORAL_TESTS = REPO_ROOT / "code" / "digimon-engine" / "tests" / "cards_behavioral"
IMPACT_INDEX = REPO_ROOT / "qa" / "impact" / "dsl_impact_index.json"
_REGENERATE = "PYTHONPATH=code python -m digimon_gym.agents.card_admissibility"
_MOD_DECL = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", re.M)


def _has_text(value: Any) -> bool:
    return bool(str(value or "").strip())


def row_blocks(row: Mapping[str, Any]) -> bool:
    """Whether one exam verdict row (clause or interaction) blocks its cards.

    Only a `diverged` row can block. In precedence order:

    1. triage `ours_wrong` blocks -- an explicit human finding outranks the
       automated truncation reason below;
    2. a reason starting `TRUNCATED, no divergence found` clears it;
    3. triage `dcgo_quirk` or `stale` with a non-empty citation clears it;
    4. anything else (no triage, an uncited or unknown triage) blocks.

    The text fingerprint plays no part (ruling R1').
    """
    if row.get("verdict") != "diverged":
        return False
    if row.get("triage") == "ours_wrong":
        return True
    if str(row.get("reason") or "").startswith(TRUNCATED_PREFIX):
        return False
    if row.get("triage") in CLEARING_TRIAGES and _has_text(row.get("citation")):
        return False
    return True


def _row_card_ids(
    family: str, row_id: str, row: Mapping[str, Any], file_card_id: Optional[str]
) -> list[str]:
    """The cards an exam row speaks for: a clause row its `card_id`, an
    interaction row every id in `card_ids` (a shared ruling counts for every
    card that prints it). Falls back to the verdict file's card, then to the
    clause id prefix (`<card>#<label>#<n>`)."""
    if family == "interactions":
        ids = [str(c) for c in row.get("card_ids") or [] if c]
    else:
        ids = [str(row["card_id"])] if row.get("card_id") else []
    if not ids and file_card_id:
        ids = [file_card_id]
    if not ids and family == "clauses" and "#" in row_id:
        ids = [row_id.split("#", 1)[0]]
    return ids


def _failed_ids(ledger: Mapping[str, Any]) -> set[str]:
    return {
        str(cid)
        for cid, entry in (ledger.get("cards") or {}).items()
        if str((entry or {}).get("status") or "").strip().upper() in FAILED_VERDICT_STATUSES
    }


# ─── Own card test: behavioural test modules (generation time only) ───


def behavioral_test_key(card_id: str) -> str:
    """`BT20-007` -> `bt20/bt20_007.rs`, `ST1-07` -> `st1/st1_07.rs`, `P-092` -> `p/p_092.rs`."""
    set_dir = card_id.split("-", 1)[0].lower()
    return f"{set_dir}/{card_id.lower().replace('-', '_')}.rs"


def card_text_test_key(card_id: str) -> str:
    """`BT27-032` -> `card_text/bt27_032.rs` (printed-text behavioral suite under `cards_behavioral/card_text/`)."""
    return f"card_text/{card_id.lower().replace('-', '_')}.rs"


def _declared_mods(rs_file: Path) -> set[str]:
    try:
        return set(_MOD_DECL.findall(rs_file.read_text(encoding="utf-8")))
    except FileNotFoundError:
        return set()


def behavioral_test_modules(directory: Path = BEHAVIORAL_TESTS) -> set[str]:
    """Every `<set>/<stem>.rs` (or `card_text/<stem>.rs`) test module the `cards_behavioral`
    binary compiles: the submodule dir is declared in `main.rs`, the module in `<dir>/mod.rs`,
    and the file exists."""
    directory = Path(directory)
    if not (directory / "main.rs").is_file():
        raise FileNotFoundError(f"behavioural test root {directory / 'main.rs'} is missing")
    found = set()
    for set_dir in sorted(_declared_mods(directory / "main.rs")):
        for stem in _declared_mods(directory / set_dir / "mod.rs"):
            if (directory / set_dir / f"{stem}.rs").is_file():
                found.add(f"{set_dir}/{stem}.rs")
    return found


def _ledger_test_path_ids(ledger: Mapping[str, Any], repo_root: Path) -> set[str]:
    """Cards whose ledger row records a `test_path` naming an existing file."""
    out = set()
    for cid, entry in (ledger.get("cards") or {}).items():
        path = str((entry or {}).get("test_path") or "").strip()
        if path and (Path(repo_root) / path.replace("\\", "/")).is_file():
            out.add(str(cid))
    return out


def discover_tested_ids(
    card_ids: Iterable[str],
    *,
    modules: set[str],
    ledgers: Iterable[Mapping[str, Any]],
    repo_root: Path = REPO_ROOT,
) -> set[str]:
    """The ids among `card_ids` with their own behavioural test (per-set or `card_text` module, or ledger `test_path`)."""
    via_ledger: set[str] = set()
    for ledger in ledgers:
        via_ledger |= _ledger_test_path_ids(ledger, repo_root)
    return {
        cid
        for cid in card_ids
        if behavioral_test_key(cid) in modules or card_text_test_key(cid) in modules or cid in via_ledger
    }


# ─── Lowering coverage (generation time only) ─────────────────────────


def build_lowering(has_card_test: set[str]) -> dict:
    """`tools.lowering_coverage.build()` -- the one attribution code path.
    Imported lazily: it needs PyYAML and the repo's tests/YAML, which the
    run-time reader never does."""
    from tools import lowering_coverage

    return lowering_coverage.build(has_card_test=set(has_card_test))


def missing_constructs(row: Mapping[str, Any]) -> list[str]:
    """A lowering row's constructs that fail rule 2: untested, or parse-level only."""
    return sorted(set(row.get("untested_constructs") or []) | set(row.get("parsed_only_constructs") or []))


def needs_own_test(row: Mapping[str, Any]) -> bool:
    """The hybrid rule over a lowering row: many clauses, or any protection construct."""
    return int(row.get("clause_count") or 0) >= CARD_TEST_CLAUSE_THRESHOLD or bool(row.get("protection_constructs"))


def lowering_sha256(lowering: Mapping[str, Any]) -> str:
    """sha256 over what the decision reads from a lowering build: each construct's
    test status and each card's failing constructs / hybrid inputs."""
    constructs = {
        k: [bool(v.get("tested")), bool(v.get("tested_behaviourally")), bool(v.get("parsed_only"))]
        for k, v in (lowering.get("constructs") or {}).items()
    }
    cards = {
        cid: [missing_constructs(r), int(r.get("clause_count") or 0), sorted(r.get("protection_constructs") or [])]
        for cid, r in (lowering.get("cards") or {}).items()
    }
    blob = json.dumps({"constructs": constructs, "cards": cards}, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(blob.encode("utf-8")).hexdigest()


@dataclass(frozen=True)
class DataPaths:
    """Inputs and output of the generator (`from_repo`, `main`)."""

    registry: Path = CARD_REGISTRY
    behavioral_tests: Path = BEHAVIORAL_TESTS
    dsl_ledger: Path = QA_REPORTS_DIR / "validated_cards_dsl.json"
    rust_ledger: Path = QA_REPORTS_DIR / "validated_cards.json"
    exam_verdicts: Path = QA_REPORTS_DIR / "exam-verdicts"
    out: Path = CARD_ADMISSIBILITY
    repo_root: Path = REPO_ROOT  # ledger `test_path`s are relative to it


def load_registry_ids(path: Path = CARD_REGISTRY) -> set[str]:
    """The registered card ids: `assignments` keys of `data/card_registry.json`."""
    return {str(cid) for cid in _read_json(path)["assignments"]}


def _read_json(path: Path) -> Any:
    return json.loads(Path(path).read_text(encoding="utf-8"))


def _read_exam_verdicts(directory: Path) -> list[dict]:
    directory = Path(directory)
    if not directory.is_dir():
        raise FileNotFoundError(f"exam-verdict store {directory} is missing")
    out = []
    for path in sorted(directory.glob("*.json")):
        data = _read_json(path)
        out.append({**data, "card_id": path.stem})
    return out


def file_sha256(path: Path) -> str:
    """sha256 of a file's bytes (CRLF -> LF so autocrlf checkouts agree)."""
    return hashlib.sha256(Path(path).read_bytes().replace(b"\r\n", b"\n")).hexdigest()


def store_sha256(directory: Path) -> str:
    """sha256 over every `*.json` in the exam-verdict store, by name then bytes."""
    h = hashlib.sha256()
    for path in sorted(Path(directory).glob("*.json")):
        h.update(path.name.encode("utf-8") + b"\0")
        h.update(path.read_bytes().replace(b"\r\n", b"\n") + b"\0")
    return h.hexdigest()


def source_hashes(paths: DataPaths, lowering: Mapping[str, Any]) -> dict[str, str]:
    modules = "\n".join(sorted(behavioral_test_modules(paths.behavioral_tests)))
    return {
        "card_registry_sha256": file_sha256(paths.registry),
        "behavioral_test_modules_sha256": hashlib.sha256(modules.encode("utf-8")).hexdigest(),
        "lowering_coverage_sha256": lowering_sha256(lowering),
        "validated_cards_dsl_sha256": file_sha256(paths.dsl_ledger),
        "validated_cards_sha256": file_sha256(paths.rust_ledger),
        "exam_verdicts_sha256": store_sha256(paths.exam_verdicts),
    }


@dataclass(frozen=True)
class CardAdmissibility:
    """Per-card admit/reject decisions. Build with `load`, `from_repo`, or
    `from_artifact`; ask with `admissible`, `reason`, `reasons`."""

    registered: frozenset[str]
    lowering_covered: frozenset[str]
    failed_verdict: frozenset[str] = frozenset()
    diverged_no_quirk: frozenset[str] = frozenset()
    needs_card_test: frozenset[str] = frozenset()
    has_card_test: frozenset[str] = frozenset()
    dsl: frozenset[str] = frozenset()
    untested_constructs: Mapping[str, tuple[str, ...]] = field(default_factory=dict, compare=False, hash=False)

    @classmethod
    def load(
        cls,
        *,
        registry_ids: Iterable[str],
        lowering_cards: Mapping[str, Mapping[str, Any]],
        card_test_ids: Iterable[str],
        verdicts_dsl: Mapping[str, Any],
        verdicts_rust: Mapping[str, Any],
        official: Optional[Mapping[str, Any]] = None,
        exam_verdicts: Iterable[Mapping[str, Any]] = (),
    ) -> "CardAdmissibility":
        """Decide from in-memory inputs. `lowering_cards` is the `cards` map of a
        `tools.lowering_coverage.build()` payload (one row per DSL card);
        `card_test_ids` are the cards with their own behavioural test module.
        `official` is accepted for interface parity and never read."""
        del official
        has_test = frozenset(str(c) for c in card_test_ids)
        dsl = frozenset(str(c) for c in lowering_cards)
        missing = {str(cid): tuple(missing_constructs(row)) for cid, row in lowering_cards.items()}
        covered = {cid for cid, m in missing.items() if not m} | (set(has_test) - dsl)
        needs = {str(cid) for cid, row in lowering_cards.items() if needs_own_test(row)}
        diverged: set[str] = set()
        for exam in exam_verdicts:
            file_card = exam.get("card_id")
            for family in EXAM_FAMILIES:
                for row_id, row in (exam.get(family) or {}).items():
                    if row_blocks(row):
                        diverged.update(_row_card_ids(family, str(row_id), row, file_card))
        return cls(
            registered=frozenset(str(c) for c in registry_ids),
            lowering_covered=frozenset(covered),
            failed_verdict=frozenset(_failed_ids(verdicts_dsl) | _failed_ids(verdicts_rust)),
            diverged_no_quirk=frozenset(diverged),
            needs_card_test=frozenset(needs),
            has_card_test=has_test,
            dsl=dsl,
            untested_constructs={cid: m for cid, m in missing.items() if m},
        )

    @classmethod
    def from_repo(cls, paths: DataPaths = DataPaths()) -> "CardAdmissibility":
        """Decide from the repo's sources (registry json, behavioural tests,
        lowering coverage, `qa/`)."""
        return cls._from_repo(paths)[0]

    @classmethod
    def _from_repo(cls, paths: DataPaths) -> tuple["CardAdmissibility", dict]:
        registry = load_registry_ids(paths.registry)
        dsl = _read_json(paths.dsl_ledger)
        rust = _read_json(paths.rust_ledger)
        modules = behavioral_test_modules(paths.behavioral_tests)
        exams = _read_exam_verdicts(paths.exam_verdicts)
        card_tests = discover_tested_ids(registry, modules=modules, ledgers=(dsl, rust), repo_root=paths.repo_root)
        lowering = build_lowering(card_tests)
        adm = cls.load(
            registry_ids=registry,
            lowering_cards=lowering.get("cards") or {},
            card_test_ids=card_tests,
            verdicts_dsl=dsl,
            verdicts_rust=rust,
            exam_verdicts=exams,
        )
        return adm, lowering

    @classmethod
    def from_artifact_dict(cls, data: Mapping[str, Any]) -> "CardAdmissibility":
        """Rebuild from the committed artifact's payload. Every entry must carry
        `reasons` (known reasons, priority order) agreeing with its `admissible`,
        `reason`, `needs_card_test` / `has_card_test` and `untested_constructs`;
        anything else raises `ValueError` naming the card. An id the artifact
        does not list is unregistered."""
        if data.get("version") != ARTIFACT_VERSION:
            raise ValueError(
                f"card admissibility artifact version {data.get('version')!r} != {ARTIFACT_VERSION}; "
                f"regenerate it with `{_REGENERATE}`"
            )
        reasons: dict[str, list[str]] = {}
        needs: set[str] = set()
        has: set[str] = set()
        dsl: set[str] = set()
        constructs: dict[str, tuple[str, ...]] = {}
        for cid, entry in data["cards"].items():
            cid = str(cid)
            found = entry.get("reasons")
            missing = entry.get("untested_constructs")
            ok = (
                isinstance(found, list)
                and all(r in REASONS for r in found)
                and len(set(found)) == len(found)
                and found == sorted(found, key=REASONS.index)
                and entry.get("admissible") is (not found)
                and entry.get("reason") == (found[0] if found else None)
                and isinstance(entry.get("needs_card_test"), bool)
                and isinstance(entry.get("has_card_test"), bool)
                and isinstance(entry.get("dsl"), bool)
                and isinstance(missing, list)
                and (UNTESTED_CARD in found) == (entry["needs_card_test"] and not entry["has_card_test"])
                and (not missing or UNTESTED_LOWERING in found)
            )
            if not ok:
                raise ValueError(
                    f"card admissibility artifact entry {cid} is inconsistent: {entry!r}; "
                    f"regenerate it with `{_REGENERATE}`"
                )
            reasons[cid] = list(found)
            if entry["needs_card_test"]:
                needs.add(cid)
            if entry["has_card_test"]:
                has.add(cid)
            if entry["dsl"]:
                dsl.add(cid)
            if missing:
                constructs[cid] = tuple(missing)

        def having(reason: str) -> frozenset[str]:
            return frozenset(c for c, rs in reasons.items() if reason in rs)

        return cls(
            registered=frozenset(c for c, rs in reasons.items() if UNREGISTERED not in rs),
            lowering_covered=frozenset(c for c, rs in reasons.items() if UNTESTED_LOWERING not in rs),
            failed_verdict=having(FAILED_VERDICT),
            diverged_no_quirk=having(DIVERGED_NO_QUIRK),
            needs_card_test=frozenset(needs),
            has_card_test=frozenset(has),
            dsl=frozenset(dsl),
            untested_constructs=constructs,
        )

    @classmethod
    def from_artifact(cls, path: Path = CARD_ADMISSIBILITY) -> "CardAdmissibility":
        """Read `data/card_admissibility.json` -- the run-time path; no `qa/`."""
        return cls.from_artifact_dict(_read_json(path))

    def reasons(self, card_id: str) -> list[str]:
        """Every failing rule for `card_id`, in priority order (empty = admissible)."""
        out = []
        if card_id not in self.registered:
            out.append(UNREGISTERED)
        if card_id not in self.lowering_covered:
            out.append(UNTESTED_LOWERING)
        if card_id in self.needs_card_test and card_id not in self.has_card_test:
            out.append(UNTESTED_CARD)
        if card_id in self.failed_verdict:
            out.append(FAILED_VERDICT)
        if card_id in self.diverged_no_quirk:
            out.append(DIVERGED_NO_QUIRK)
        return out

    def reason(self, card_id: str) -> Optional[str]:
        """The highest-priority failing rule, or None when admissible."""
        found = self.reasons(card_id)
        return found[0] if found else None

    def admissible(self, card_id: str) -> bool:
        return not self.reasons(card_id)

    def constructs_missing(self, card_id: str) -> list[str]:
        """The constructs behind `untested_lowering` (empty for a non-DSL card)."""
        return list(self.untested_constructs.get(card_id, ()))

    def build_artifact(self, *, sources: Mapping[str, str], generated_at: str) -> dict:
        """The `data/card_admissibility.json` payload over every registered id."""
        cards = {}
        counts = {"registered": len(self.registered), "admissible": 0}
        counts.update({r: 0 for r in REASONS})
        for cid in sorted(self.registered):
            found = self.reasons(cid)
            cards[cid] = {
                "admissible": not found,
                "reason": found[0] if found else None,
                "reasons": found,
                "untested_constructs": self.constructs_missing(cid),
                "needs_card_test": cid in self.needs_card_test,
                "has_card_test": cid in self.has_card_test,
                "dsl": cid in self.dsl,
            }
            counts[found[0] if found else "admissible"] += 1
        return {
            "version": ARTIFACT_VERSION,
            "generated_at": generated_at,
            "sources": dict(sources),
            "counts": counts,
            "cards": cards,
        }


def serialise(payload: Mapping[str, Any]) -> str:
    return json.dumps(payload, sort_keys=True, indent=2, ensure_ascii=False) + "\n"


def _comparable(payload: Mapping[str, Any]) -> dict:
    return {k: v for k, v in payload.items() if k != "generated_at"}


def summary_line(payload: Mapping[str, Any]) -> str:
    c = payload["counts"]
    return (
        f"{c['registered']} registered cards: {c['admissible']} admissible / "
        + " / ".join(f"{c[r]} {r}" for r in REASONS)
    )


def main(argv: Optional[list[str]] = None) -> int:
    defaults = DataPaths()
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, default=defaults.out)
    ap.add_argument("--registry", type=Path, default=defaults.registry)
    ap.add_argument("--behavioral-tests", type=Path, default=defaults.behavioral_tests)
    ap.add_argument("--dsl-ledger", type=Path, default=defaults.dsl_ledger)
    ap.add_argument("--rust-ledger", type=Path, default=defaults.rust_ledger)
    ap.add_argument("--exam-verdicts", type=Path, default=defaults.exam_verdicts)
    ap.add_argument(
        "--check",
        action="store_true",
        help="exit 1 if the committed artifact differs (ignoring generated_at) from a fresh build",
    )
    args = ap.parse_args(argv)
    overridden = [
        flag
        for flag, value, default in (
            ("--registry", args.registry, defaults.registry),
            ("--behavioral-tests", args.behavioral_tests, defaults.behavioral_tests),
            ("--dsl-ledger", args.dsl_ledger, defaults.dsl_ledger),
            ("--rust-ledger", args.rust_ledger, defaults.rust_ledger),
            ("--exam-verdicts", args.exam_verdicts, defaults.exam_verdicts),
        )
        if Path(value).resolve() != Path(default).resolve()
    ]
    if overridden and Path(args.out).resolve() == Path(defaults.out).resolve():
        print(
            f"error: {', '.join(overridden)} would build the committed artifact "
            f"{defaults.out} from non-repo inputs; pass --out elsewhere",
            file=sys.stderr,
        )
        return 2
    paths = DataPaths(
        registry=args.registry,
        behavioral_tests=args.behavioral_tests,
        dsl_ledger=args.dsl_ledger,
        rust_ledger=args.rust_ledger,
        exam_verdicts=args.exam_verdicts,
        out=args.out,
    )

    try:
        adm, lowering = CardAdmissibility._from_repo(paths)
        sources = source_hashes(paths, lowering)
    except FileNotFoundError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    now = datetime.now(timezone.utc).isoformat(timespec="seconds")
    payload = adm.build_artifact(sources=sources, generated_at=now)

    existing: Optional[dict] = None
    corrupt = False
    if args.out.exists():
        try:
            existing = json.loads(args.out.read_text(encoding="utf-8"))
        except ValueError:
            corrupt = True
    unchanged = existing is not None and _comparable(existing) == _comparable(payload)

    if args.check:
        if not args.out.exists():
            print(f"error: {args.out} is missing; run `{_REGENERATE}` to create it", file=sys.stderr)
            return 1
        if corrupt:
            print(f"error: {args.out} is not valid JSON; run `{_REGENERATE}`", file=sys.stderr)
            return 1
        if not unchanged:
            recorded = (existing or {}).get("sources")
            why = (
                "recorded source hashes differ from the current inputs"
                if recorded != payload["sources"]
                else "contents differ from a fresh build"
            )
            print(f"error: {args.out} is stale ({why}); run `{_REGENERATE}`", file=sys.stderr)
            return 1
        print(f"card admissibility check: ok. {summary_line(payload)}")
        return 0

    if unchanged:
        payload["generated_at"] = existing.get("generated_at", now)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with open(args.out, "w", encoding="utf-8", newline="\n") as f:
        f.write(serialise(payload))
    print(f"wrote {args.out}")
    print(summary_line(payload))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
