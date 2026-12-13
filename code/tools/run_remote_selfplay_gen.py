"""Parameterized remote MCTS self-play runner for Hetzner ccx43/ccx53 (v3.4).

Executed on the cloud CPU node by `v34_coevolution_driver.py` (or directly via SSH).
Supports deep-search `640–800` sims / `8` PIMC worlds across `32` cores with
`--full-search-strategic-phases` enabled so Mulligan and binary Breeding decisions
never get crushed by `reduced_simulations` or `full_search_fraction`.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path

_SAFE_NAME_RE = re.compile(r"^[A-Za-z0-9._-]+$")

_REPO_CODE = Path(__file__).resolve().parents[1]
if str(_REPO_CODE) not in sys.path:
    sys.path.insert(0, str(_REPO_CODE))

from tools.run_v3_hybrid_campaign import (  # noqa: E402
    V3CampaignConfig,
    _run_scheduled_selfplay,
    _sha256_file,
    build_cross_profile_opponent_manifest,
    load_deck_archetypes,
)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Run one remote v3.4 MCTS self-play generation and archive shards.")
    ap.add_argument("--work-dir", type=Path, required=True)
    ap.add_argument("--gen", type=int, required=True)
    ap.add_argument("--seed", type=int, required=True)
    ap.add_argument("--decks-json", type=Path, required=True)
    ap.add_argument("--heldout-decks-json", type=Path, required=True)
    ap.add_argument("--cli-bin", type=Path, required=True)
    ap.add_argument("--cards-json", type=Path, required=True)
    ap.add_argument("--model-onnx", type=Path, default=None, help="Explicit learner .onnx (defaults to <work-dir>/models/v34_gen<gen-1>.onnx).")
    ap.add_argument("--league-dir", type=Path, default=None, help="Directory of archetype-locked opponent .onnx models (defaults to <work-dir>/live_league).")
    ap.add_argument("--games", type=int, default=1000)
    ap.add_argument("--workers", type=int, default=32)
    ap.add_argument("--chunk-games", type=int, default=4)
    ap.add_argument("--sims", type=int, default=640)
    ap.add_argument("--worlds", type=int, default=8)
    ap.add_argument("--eval-batch-size", type=int, default=8)
    ap.add_argument("--reduced-sims", type=int, default=64)
    ap.add_argument("--cheap-sims", type=int, default=64)
    ap.add_argument("--full-search-fraction", type=float, default=0.25)
    ap.add_argument("--full-search-strategic-phases", action="store_true", default=True)
    ap.add_argument("--no-full-search-strategic-phases", dest="full_search_strategic_phases", action="store_false")
    ap.add_argument("--selfplay-prob", type=float, default=None, help="Override self-play probability (default: 0.45).")
    ap.add_argument("--legacy-share", type=float, default=None, help="Override league share among non-selfplay games (default: 0.40).")
    ap.add_argument("--generalist-league-weight", type=float, default=1.0, help="Relative raw weight for non-_spec generalist models in live_league/.")
    ap.add_argument("--model-prefix", default="v34_gen", help="Prefix for rolling history checkpoints in models/.")
    ap.add_argument("--out-subdir", default=None, help="Relative output subdir under work-dir (defaults to gen<gen>).")
    ap.add_argument("--tar-name", default=None, help="Output tarball name under work-dir (defaults to gen<gen>_shards.tar.gz).")
    ap.add_argument("--eval-server", default="", help="Optional DIGIMON_EVAL_SERVER=host:port for GPU-batched workers.")
    ap.add_argument("--no-tar", action="store_true", default=False, help="Skip tarball packaging (used by local fleet workers).")
    ap.add_argument("--learner-decks", nargs="*", default=None, help="Optional specialist archetype(s) for learner seat (sets OpponentManifest.learner_decks).")
    ap.add_argument("--no-v3-history", action="store_true", default=False, help="Skip rolling models/<prefix>*.onnx history opponents (use only --league-dir).")
    ap.add_argument("--profile", type=str, default=None, help="Observation profile (defaults to learner ONNX meta observation_profile or standard_v3).")
    ap.add_argument("--d-model", type=int, default=192)
    ap.add_argument("--ffn-dim", type=int, default=384)
    ap.add_argument("--n-heads", type=int, default=6)
    ap.add_argument("--n-attn-layers", type=int, default=3)
    ap.add_argument("--lstm-hidden-size", type=int, default=256)
    args = ap.parse_args(argv)

    if args.eval_server:
        import os

        os.environ["DIGIMON_EVAL_SERVER"] = args.eval_server

    work = args.work_dir
    gen = args.gen
    sub_name = args.out_subdir or f"gen{gen}"
    tar_name = args.tar_name or f"{sub_name}_shards.tar.gz"
    if not _SAFE_NAME_RE.match(sub_name) or sub_name in (".", ".."):
        raise ValueError(f"Unsafe --out-subdir value: {sub_name!r}")
    if not _SAFE_NAME_RE.match(tar_name) or tar_name in (".", ".."):
        raise ValueError(f"Unsafe --tar-name value: {tar_name!r}")
    tar_path = work / tar_name
    gen_dir = work / sub_name
    stats_path = gen_dir / "selfplay_stats.json"

    if tar_path.is_file():
        print(f"[{sub_name}:selfplay] Reusing existing {tar_path}", flush=True)
        return 0

    if not stats_path.is_file():
        models_dir = work / "models"
        gen_dir.mkdir(parents=True, exist_ok=True)
        prev_onnx = args.model_onnx or (models_dir / f"{args.model_prefix}{gen - 1}.onnx")
        if not prev_onnx.is_file():
            raise FileNotFoundError(f"Learner model missing: {prev_onnx}")

        available_archetypes = load_deck_archetypes(args.decks_json)
        sp_prob = args.selfplay_prob if args.selfplay_prob is not None else 0.45
        legacy_share = args.legacy_share if args.legacy_share is not None else 0.40
        opp_pool_path: Path | None = None

        if sp_prob < 1.0:
            opp_pool_path = gen_dir / "opponent_pool.json"
            if (gen_dir / "schedule.json").is_file() and opp_pool_path.is_file():
                loaded = json.loads(opp_pool_path.read_text(encoding="utf-8"))
                locked_n = sum(1 for o in loaded["opponents"] if o.get("decks"))
                print(
                    f"[{sub_name}:opponents] Resuming schedule with {len(loaded['opponents'])} opponent(s) ({locked_n} archetype-locked)",
                    flush=True,
                )
            else:
                league_dir = args.league_dir or (work / "live_league")
                league_models = sorted(
                    p
                    for p in league_dir.glob("*.onnx")
                    if p.is_file() and not p.name.endswith(".value.onnx") and Path(f"{p}.meta.json").is_file()
                )
                v3_hist = []
                if not args.no_v3_history:
                    hist_ckpts = [
                        (f"{args.model_prefix}{g}", models_dir / f"{args.model_prefix}{g}.onnx")
                        for g in range(0, gen)
                        if (models_dir / f"{args.model_prefix}{g}.onnx").is_file()
                    ]
                    v3_hist = [
                        (cid, cp, "search", 1.0)
                        for cid, cp in hist_ckpts[-5:]
                        if cp.resolve() != prev_onnx.resolve()
                    ]
                gen_w = max(0.01, float(args.generalist_league_weight))
                league_entries = [
                    (p.stem, p, "search", 1.0 if p.stem.endswith("_spec") else gen_w)
                    for p in league_models
                ]
                learner_decks = list(args.learner_decks) if args.learner_decks else None

                build_cross_profile_opponent_manifest(
                    out_path=opp_pool_path,
                    selfplay_probability=sp_prob,
                    v3_history=v3_hist,
                    frozen_v2_league=league_entries,
                    legacy_share=legacy_share,
                    learner_decks=learner_decks,
                    exclude_sha256=_sha256_file(prev_onnx),
                    available_archetypes=available_archetypes,
                )
                loaded = json.loads(opp_pool_path.read_text(encoding="utf-8"))
                locked_n = sum(1 for o in loaded["opponents"] if o.get("decks"))
                print(
                    f"[{sub_name}:opponents] {len(loaded['opponents'])} opponent(s) ({locked_n} archetype-locked), "
                    f"selfplay_prob={sp_prob:.2f}, legacy_share={legacy_share:.2f}",
                    flush=True,
                )
        else:
            print(f"[{sub_name}:opponents] pure self-play (100%)", flush=True)

        resolved_profile = args.profile
        if not resolved_profile:
            meta_p = Path(f"{prev_onnx}.meta.json")
            if meta_p.is_file():
                try:
                    m_obj = json.loads(meta_p.read_text(encoding="utf-8"))
                    if isinstance(m_obj.get("observation_profile"), str) and m_obj["observation_profile"].strip():
                        resolved_profile = m_obj["observation_profile"].strip()
                except Exception:
                    pass
        if not resolved_profile:
            resolved_profile = "standard_v3"

        cfg = V3CampaignConfig(
            work_dir=work,
            decks_json=args.decks_json,
            heldout_decks_json=args.heldout_decks_json,
            tensor_profile=resolved_profile,
            d_model=args.d_model,
            card_dim=48,
            n_heads=args.n_heads,
            n_attn_layers=args.n_attn_layers,
            ffn_dim=args.ffn_dim,
            lstm_hidden_size=args.lstm_hidden_size,
            games_per_gen=args.games,
            sims=args.sims,
            worlds=args.worlds,
            eval_batch_size=args.eval_batch_size,
            full_search_strategic_phases=args.full_search_strategic_phases,
            workers=args.workers,
            chunk_games=args.chunk_games,
            decision_cap=1200,
            cli_bin=args.cli_bin,
            cards_json=args.cards_json,
            seed=args.seed,
        )
        _, stats = _run_scheduled_selfplay(
            cfg,
            gen_dir=gen_dir,
            games=args.games,
            sims=args.sims,
            worlds=args.worlds,
            reduced_sims=args.reduced_sims,
            cheap_sims=args.cheap_sims,
            full_search_fraction=args.full_search_fraction,
            seed=args.seed + gen * 100_000,
            model_onnx=prev_onnx,
            uniform=False,
            opponent_pool=opp_pool_path,
            include_forced_selection_value=True,
        )
        stats_path.write_text(json.dumps(stats, indent=2), encoding="utf-8")
        print(
            f"[{sub_name}:selfplay] {stats['games']} games, {stats['rows']} rows, "
            f"trunc={stats['truncated_games']} in {stats['elapsed_seconds']}s "
            f"({stats['games_per_hour']:.1f} games/hr)",
            flush=True,
        )
    else:
        print(f"[{sub_name}:selfplay] Reusing completed shards in {gen_dir}", flush=True)

    if args.no_tar:
        return 0
    print(f"[{sub_name}:selfplay] Creating {tar_name}...", flush=True)
    tmp_tar = work / f".{tar_name}.{os.getpid()}.tmp"
    tar_env = os.environ.copy()
    tar_env["GZIP"] = "-1"
    try:
        subprocess.run(
            ["tar", "-czf", str(tmp_tar), f"{sub_name}/shards", f"{sub_name}/selfplay_stats.json"],
            cwd=str(work),
            env=tar_env,
            shell=False,
            check=True,
        )
        tmp_tar.replace(tar_path)
    finally:
        if tmp_tar.exists():
            tmp_tar.unlink(missing_ok=True)
    print(f"[{sub_name}:selfplay] Tarball ready: {tar_path}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
