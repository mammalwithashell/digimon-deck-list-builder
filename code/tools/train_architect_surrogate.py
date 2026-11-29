"""CLI entrypoint to train the Architect v2 Pairwise Matchup Surrogate Ensemble.

Enforces the Rule 34 training gate (``architect_admission.require_training_gate``)
and ingests matchup records from JSONL evaluation logs, SQLite HMR stores, and
``DeckEvalReport`` JSON files.

Usage:
    python code/tools/train_architect_surrogate.py \
        --jsonl runs/matchups.jsonl \
        --pilot-model models/v3_generalist.onnx \
        --epochs 40 \
        --out models/architect_surrogate.pt
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import List, Optional

REPO_ROOT = Path(__file__).resolve().parents[2]
CODE_ROOT = REPO_ROOT / "code"
if str(CODE_ROOT) not in sys.path:
    sys.path.insert(0, str(CODE_ROOT))

from digimon_gym.agents.architect_admission import (
    card_admissibility,
    is_admissible_deck,
    require_training_gate,
)
from digimon_gym.agents.architect_card_features import CardFeatureBank
from digimon_gym.agents.architect_surrogate import (
    ingest_matchup_records,
    train_surrogate,
)


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Train Architect v2 Pairwise Matchup Surrogate Ensemble"
    )
    p.add_argument("--jsonl", action="append", default=[], help="Matchup JSONL file(s)")
    p.add_argument("--sqlite", action="append", default=[], help="HMR SQLite matchup store(s)")
    p.add_argument("--eval-json", action="append", default=[], help="DeckEvalReport JSON file(s)")
    p.add_argument("--pilot-model", default=None, help="Optional v3 .onnx/.pt/.zip pilot for baked SharedCardEncoder")
    p.add_argument("--epochs", type=int, default=30)
    p.add_argument("--batch-size", type=int, default=64)
    p.add_argument("--lr", type=float, default=1e-3)
    p.add_argument("--ensemble-size", type=int, default=5)
    p.add_argument("--d-model", type=int, default=128)
    p.add_argument("--no-symmetry", action="store_true", help="Disable symmetry augmentation")
    p.add_argument("--seed", type=int, default=42)
    p.add_argument("--device", default="cpu")
    p.add_argument("--out", type=Path, required=True, help="Output checkpoint .pt path")
    return p


def main(argv: Optional[List[str]] = None) -> int:
    args = build_parser().parse_args(argv)

    # Rule 34: training CLIs enforce the two-layer training gate
    require_training_gate()
    _ = card_admissibility()

    records = ingest_matchup_records(
        jsonl_paths=args.jsonl,
        sqlite_paths=args.sqlite,
        eval_report_paths=args.eval_json,
    )
    # Filter to admissible decks under Rule 34
    admissible_records = [
        r for r in records if is_admissible_deck(r.my_deck) and is_admissible_deck(r.opp_deck)
    ]
    if not admissible_records:
        print(
            f"ERROR: No admissible matchup records found (loaded {len(records)} raw records).",
            file=sys.stderr,
        )
        return 1

    bank = CardFeatureBank(pilot_model_path=args.pilot_model)
    model, metrics = train_surrogate(
        admissible_records,
        feature_bank=bank,
        epochs=args.epochs,
        batch_size=args.batch_size,
        lr=args.lr,
        augment_symmetry=not args.no_symmetry,
        ensemble_size=args.ensemble_size,
        d_model=args.d_model,
        seed=args.seed,
        device=args.device,
    )
    model.save(args.out, metadata=metrics)
    metrics_path = args.out.with_suffix(".metrics.json")
    metrics_path.write_text(
        json.dumps({"provenance": bank.provenance(), "metrics": metrics}, indent=2) + "\n",
        encoding="utf-8",
    )
    print(
        f"[train-surrogate] Saved {args.out} | train={metrics['train_records']} "
        f"val={metrics['val_records']} val_mae={metrics['val_mae']} "
        f"val_rho={metrics['val_spearman_rho']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
