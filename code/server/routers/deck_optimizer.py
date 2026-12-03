"""Deck optimizer endpoints — REST API for on-demand deck optimization.

Engine-only router — no database or auth dependencies.

Register in api.py:
    from server.routers.deck_optimizer import router as deck_optimizer_router
    app.include_router(deck_optimizer_router)
"""

from __future__ import annotations

import asyncio
import json
import logging
import os
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any, Dict, List, Literal, Optional, Tuple

import numpy as np
from fastapi import APIRouter, HTTPException, Query
from fastapi.responses import JSONResponse, StreamingResponse
from pydantic import BaseModel, Field

router = APIRouter(prefix="/deck-optimizer", tags=["deck-optimizer"])
logger = logging.getLogger(__name__)

ARCHITECT_MODELS_DIR = os.environ.get("ARCHITECT_MODELS_DIR", "architect_runs")
PILOT_MODELS_DIR = os.environ.get("PILOT_MODELS_DIR", "models")
ARCHITECT_MAX_CONCURRENT_JOBS = int(os.environ.get("ARCHITECT_MAX_CONCURRENT_JOBS", "2"))
ARCHITECT_MAX_TIER1_GAMES = int(os.environ.get("ARCHITECT_MAX_TIER1_GAMES", "200"))
ARCHITECT_ENABLE_TIER2 = os.environ.get("ARCHITECT_ENABLE_TIER2", "1") != "0"
_STORE_CACHE_TTL_SEC = 600.0
_JOB_TTL_SEC = 1800.0


# ---------------------------------------------------------------------------
# Request / response schemas
# ---------------------------------------------------------------------------


class OptimizeRequest(BaseModel):
    archetype: str
    base_deck: List[str]
    architect_model: str  # directory name under ARCHITECT_MODELS_DIR
    max_swaps: int = 10
    extra_candidates: Optional[List[str]] = None


class SwapRecord(BaseModel):
    step: int
    removed: str
    added: str


class OptimizeResponse(BaseModel):
    optimized_deck: List[str]
    estimated_win_rate: float
    base_win_rate: float
    swaps_made: List[SwapRecord]
    n_swaps: int


class EvaluateRequest(BaseModel):
    deck: List[str]
    meta_config_name: str = "local_meta_dfw"
    pilot: str = "greedy"
    games: int = 50


class EvaluateResponse(BaseModel):
    win_rate: float
    games_played: int


class ModelInfo(BaseModel):
    name: str
    archetype: str
    final_win_rate: float
    episodes: int
    timestamp: str


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------


def _resolve_model_dir(model_name: str) -> Path:
    """Resolve and validate a model directory under ARCHITECT_MODELS_DIR.

    Uses ``Path.name`` sanitization to prevent path traversal.
    """
    safe_name = Path(model_name).name
    if not safe_name:
        raise HTTPException(status_code=400, detail="Invalid model name")
    model_dir = Path(ARCHITECT_MODELS_DIR) / safe_name
    if not model_dir.is_dir():
        raise HTTPException(
            status_code=404,
            detail=f"Architect model directory not found: {safe_name}",
        )
    return model_dir


def _load_pool(model_dir: Path):
    """Load CandidatePool from a model directory (lazy import)."""
    from digimon_gym.agents.architect_pool import CandidatePool

    pool_path = model_dir / "candidate_pool.json"
    if not pool_path.exists():
        raise HTTPException(
            status_code=404,
            detail=f"candidate_pool.json not found in {model_dir.name}",
        )
    with open(pool_path, "r", encoding="utf-8") as f:
        pool_data = json.load(f)
    return CandidatePool.from_json(pool_data)


def _load_agent(model_dir: Path):
    """Load ArchitectDQN from a model directory (lazy import)."""
    from digimon_gym.agents.architect_agent import ArchitectDQN

    agent_path = model_dir / "architect_dqn.pt"
    if not agent_path.exists():
        raise HTTPException(
            status_code=404,
            detail=f"architect_dqn.pt not found in {model_dir.name}",
        )
    return ArchitectDQN.load(str(agent_path), device="cpu")


def _load_metadata(model_dir: Path) -> dict:
    """Load metadata.json from a model directory."""
    meta_path = model_dir / "metadata.json"
    if not meta_path.exists():
        raise HTTPException(
            status_code=404,
            detail=f"metadata.json not found in {model_dir.name}",
        )
    with open(meta_path, "r", encoding="utf-8") as f:
        return json.load(f)


def _load_meta_config(model_dir: Path) -> dict:
    """Load meta_config.json from a model directory."""
    config_path = model_dir / "meta_config.json"
    if not config_path.exists():
        raise HTTPException(
            status_code=404,
            detail=f"meta_config.json not found in {model_dir.name}",
        )
    with open(config_path, "r", encoding="utf-8") as f:
        return json.load(f)


def _separate_egg_deck(deck_ids: List[str]) -> Tuple[List[str], List[str]]:
    """Split a flat deck list into (egg_deck, main_deck).

    Lazy-imports CardDatabase to avoid heavy module load at router import.
    """
    from digimon_engine import CardDatabase, CardKind

    db = CardDatabase()
    egg_deck: List[str] = []
    main_deck: List[str] = []
    for cid in deck_ids:
        entity = db.get_card(cid)
        if entity is not None and entity.card_kind == CardKind.DigiEgg:
            egg_deck.append(cid)
        else:
            main_deck.append(cid)
    return egg_deck, main_deck


def _build_state(
    pool,
    deck_counts: Dict[str, int],
    meta_weights: np.ndarray,
    step: int,
    max_swaps: int,
) -> np.ndarray:
    """Construct the observation vector matching DeckBuildingEnv._build_obs."""
    deck_vec = pool.deck_to_vector(deck_counts)
    step_frac = np.array([step / max_swaps], dtype=np.float32)
    return np.concatenate([deck_vec, meta_weights, step_frac])


def _build_meta_weights(meta_config: dict, archetype: str) -> np.ndarray:
    """Extract normalised meta weights from meta_config, excluding the
    agent's own archetype."""
    weights: List[float] = []
    for arch_name, arch_stats in meta_config.get("archetypes", {}).items():
        if arch_name == archetype:
            continue
        w = arch_stats.get("local_meta_share") or arch_stats.get(
            "global_meta_share", 0
        )
        if w > 0:
            weights.append(float(w))
    arr = np.array(weights, dtype=np.float32)
    total = arr.sum()
    if total > 0:
        arr /= total
    elif len(arr) > 0:
        arr[:] = 1.0 / len(arr)
    return arr


# ---------------------------------------------------------------------------
# Endpoints
# ---------------------------------------------------------------------------


@router.post("/optimize", response_model=OptimizeResponse)
def optimize_deck(request: OptimizeRequest):
    """Optimize a deck using a trained architect DQN model.

    Runs greedy inference (no simulation) — returns in milliseconds.
    The estimated win rate comes from training metadata, not live games.
    """
    model_dir = _resolve_model_dir(request.architect_model)

    pool = _load_pool(model_dir)
    agent = _load_agent(model_dir)
    metadata = _load_metadata(model_dir)
    meta_config = _load_meta_config(model_dir)

    # Separate egg deck from main deck
    egg_deck, main_ids = _separate_egg_deck(request.base_deck)

    # Convert to counts (main deck only)
    deck_counts = pool.deck_list_to_counts(main_ids)

    # Build meta weights vector (same shape as training)
    meta_weights = _build_meta_weights(meta_config, request.archetype)

    # Greedy inference loop
    max_swaps = request.max_swaps
    swaps_made: List[SwapRecord] = []

    for step in range(max_swaps):
        state = _build_state(pool, deck_counts, meta_weights, step, max_swaps)
        action_mask = pool.get_action_mask(deck_counts)

        action = agent.greedy_action(state, action_mask)

        # No-op means the agent elects to stop
        swap = pool.decode_action(action)
        if swap is None:
            break

        remove_card, add_card = swap
        deck_counts = pool.apply_swap(deck_counts, remove_card, add_card)
        swaps_made.append(
            SwapRecord(step=step, removed=remove_card, added=add_card)
        )

    optimized_deck = pool.counts_to_deck_list(deck_counts, egg_deck)

    # Win rates from training metadata (no live simulation)
    base_win_rate = metadata.get("base_win_rate", 0.0)
    estimated_win_rate = metadata.get("best_win_rate", 0.0)

    return OptimizeResponse(
        optimized_deck=optimized_deck,
        estimated_win_rate=estimated_win_rate,
        base_win_rate=base_win_rate,
        swaps_made=swaps_made,
        n_swaps=len(swaps_made),
    )


@router.get("/models", response_model=List[ModelInfo])
def list_models():
    """List available architect models from ARCHITECT_MODELS_DIR."""
    models_dir = Path(ARCHITECT_MODELS_DIR)
    if not models_dir.is_dir():
        return []

    results: List[ModelInfo] = []
    for entry in sorted(models_dir.iterdir()):
        if not entry.is_dir():
            continue
        meta_path = entry / "metadata.json"
        if not meta_path.exists():
            continue
        try:
            with open(meta_path, "r", encoding="utf-8") as f:
                meta = json.load(f)
            results.append(
                ModelInfo(
                    name=entry.name,
                    archetype=meta.get("archetype", "unknown"),
                    final_win_rate=float(meta.get("best_win_rate", 0.0)),
                    episodes=int(meta.get("episodes", 0)),
                    timestamp=meta.get("timestamp", ""),
                )
            )
        except (json.JSONDecodeError, KeyError, ValueError):
            logger.warning("Skipping malformed metadata in %s", entry.name)
            continue

    return results


@router.post("/evaluate", response_model=EvaluateResponse)
def evaluate_deck(request: EvaluateRequest):
    """Evaluate a deck's win rate against a meta configuration via simulation.

    This endpoint runs actual games and may take several seconds depending
    on the number of games requested.
    """
    from digimon_gym.agents.architect_optimizer import MetaOptimizer
    from digimon_gym.agents.architect_simulator import DeckSimulator

    # Load meta config from file
    safe_name = Path(request.meta_config_name).name
    if not safe_name:
        raise HTTPException(status_code=400, detail="Invalid meta config name")

    # Search for meta config in known locations
    config_path: Optional[Path] = None
    search_paths = [
        Path(ARCHITECT_MODELS_DIR) / f"{safe_name}.json",
        Path("meta_configs") / f"{safe_name}.json",
        Path(safe_name),
    ]
    for candidate in search_paths:
        if candidate.exists():
            config_path = candidate
            break

    if config_path is None:
        raise HTTPException(
            status_code=404,
            detail=f"Meta config not found: {safe_name}",
        )

    with open(config_path, "r", encoding="utf-8") as f:
        meta_config = json.load(f)

    # Build opponents using MetaOptimizer's logic
    # We create a temporary optimizer just to use build_opponents()
    temp_optimizer = MetaOptimizer(
        archetype_name="__eval__",
        base_deck=request.deck,
        meta_config=meta_config,
        pilot_policy_path=request.pilot,
    )
    opponents = temp_optimizer.build_opponents()

    if not opponents:
        raise HTTPException(
            status_code=422,
            detail="No valid opponents could be built from meta config. "
            "Check that deck_library.json has simulatable decklists "
            "for the archetypes referenced in the meta config.",
        )

    # Create simulator and evaluate
    simulator = DeckSimulator(
        pilot_policy_path=request.pilot,
        opponent_policy="greedy",
        games_per_eval=request.games,
        max_turns=200,
        n_workers=1,
        cache_enabled=False,
    )

    win_rate = simulator.evaluate_deck(request.deck, opponents)

    # Total games actually played (games_per_eval distributed across opponents)
    total_games = sum(
        max(2, round(request.games * (w / sum(ww for _, ww in opponents))))
        for _, w in opponents
    )

    return EvaluateResponse(
        win_rate=win_rate,
        games_played=total_games,
    )


# ---------------------------------------------------------------------------
# Architect v2 Phase 4a schemas & endpoints (sync meta/curve + async eval jobs)
# ---------------------------------------------------------------------------


class RosterConfirmEntryDto(BaseModel):
    player_name: str
    archetype: str
    attendance_prob: float = Field(1.0, ge=0.0, le=1.0)
    deck_override: Optional[List[str]] = None


class RosterOverrideDto(BaseModel):
    exclude_players: List[str] = Field(default_factory=list)
    confirm_players: List[RosterConfirmEntryDto] = Field(default_factory=list)
    archetype_weight_overrides: Dict[str, float] = Field(default_factory=dict)
    walkin_prior: Optional[float] = Field(None, ge=0.0, le=1.0)


class MetaBuildRequest(BaseModel):
    source: Literal["digilab", "deck_library", "custom"] = "digilab"
    store_id: Optional[int] = None
    store_name: Optional[str] = None
    scene_id: Optional[int] = None
    since_date: Optional[str] = None
    event_type: Optional[str] = None
    half_life_days: float = Field(21.0, gt=0.0)
    threat_weight: float = Field(0.30, ge=0.0, le=0.5)
    walkin_prior: float = Field(0.20, ge=0.0, le=1.0)
    min_plays: int = Field(1, ge=0)
    exclude_archetypes: List[str] = Field(default_factory=list)
    roster_override: Optional[RosterOverrideDto] = None
    custom_opponents: Optional[List[Dict[str, Any]]] = None
    max_lists_per_archetype: int = Field(5, ge=1, le=20)


class CurveRequest(BaseModel):
    main_deck: List[str]
    egg_deck: List[str] = Field(default_factory=list)
    preview_swaps: List[Tuple[str, str]] = Field(default_factory=list)


class CurveSwapPreviewDto(BaseModel):
    removed: str
    added: str
    curve_after: Dict[str, Any]
    delta_summary: Dict[str, float]


class CurveResponse(BaseModel):
    curve: Dict[str, Any]
    vector: List[float]
    swap_previews: List[CurveSwapPreviewDto] = Field(default_factory=list)


class EvaluateJobRequest(BaseModel):
    main_deck: List[str]
    egg_deck: List[str] = Field(default_factory=list)
    field_snapshot: Dict[str, Any]
    pilot_id: str = "greedy"
    opponent_policy: str = "greedy"
    games: int = Field(50, ge=2, le=1000)
    seed: int = 42
    collect_card_telemetry: bool = True
    adaptive_allocation: bool = False


class CurveGuardrailsDto(BaseModel):
    min_lv3_count: Optional[int] = None
    max_brick_mull: Optional[float] = None
    min_egg_matched_lv3_mull: Optional[float] = None
    min_lv3_lv4_t2: Optional[float] = None
    max_worst_searcher_whiff: Optional[float] = None


class CardConstraintDto(BaseModel):
    min_count: int = 0
    max_count: Optional[int] = None
    locked: bool = False
    locked_count: Optional[int] = None


class ProposeRequest(BaseModel):
    archetype: str = "Custom"
    main_deck: List[str]
    egg_deck: List[str] = Field(default_factory=list)
    field_snapshot: Dict[str, Any]
    pilot_id: str = "greedy"
    surrogate_model: Optional[str] = "latest"
    policy_model: Optional[str] = "latest"
    mode: Literal["hybrid", "surrogate", "policy"] = "hybrid"
    max_swaps: int = Field(6, ge=1, le=12)
    top_k: int = Field(6, ge=1, le=12)
    extra_candidates: List[str] = Field(default_factory=list)
    card_constraints: Dict[str, CardConstraintDto] = Field(default_factory=dict)
    curve_guardrails: Optional[CurveGuardrailsDto] = None
    use_restricted_list: bool = True
    baseline_diagnostics: Optional[Dict[str, Any]] = None


class ProposedSwapPlanDto(BaseModel):
    plan_id: str
    source: str
    swaps: List[Dict[str, Any]]
    resulting_main_deck: List[str]
    predicted_wr: float
    predicted_wr_delta: float
    predicted_uncertainty: float
    curve_after: Dict[str, Any]
    top_matchup_deltas: List[Dict[str, Any]] = Field(default_factory=list)
    rationale_tags: List[str] = Field(default_factory=list)


class ProposeResponse(BaseModel):
    baseline_predicted_wr: float
    baseline_curve: Dict[str, Any]
    plans: List[ProposedSwapPlanDto]
    elapsed_ms: float


class VerifyJobRequest(BaseModel):
    variants: Dict[str, List[str]]  # {"base": [...], "plan_1": [...]}
    egg_deck: List[str] = Field(default_factory=list)
    field_snapshot: Dict[str, Any]
    pilot_id: str = "greedy"
    opponent_policy: str = "greedy"
    tier1_games: int = Field(40, ge=4, le=400)
    run_tier2: bool = False
    tier2_max_pairs: int = Field(20, ge=4, le=80)
    seed: int = 42


class JobStatusResponse(BaseModel):
    job_id: str
    kind: str
    status: Literal["queued", "running", "completed", "failed", "cancelled"]
    games_completed: int = 0
    games_total: int = 0
    current_archetype: Optional[str] = None
    created_at: float
    updated_at: float
    error: Optional[str] = None
    result: Optional[Dict[str, Any]] = None


# TTL cache for DigiLab store list
_store_cache_lock = threading.Lock()
_store_cache_ts: float = 0.0
_store_cache_rows: List[Dict[str, Any]] = []


class _ArchitectJob:
    def __init__(self, job_id: str, kind: str, games_total: int):
        now = time.time()
        self.job_id = job_id
        self.kind = kind
        self.status: Literal["queued", "running", "completed", "failed", "cancelled"] = "queued"
        self.games_completed = 0
        self.games_total = games_total
        self.current_archetype: Optional[str] = None
        self.created_at = now
        self.updated_at = now
        self.error: Optional[str] = None
        self.result: Optional[Dict[str, Any]] = None
        self.cancel_event = threading.Event()

    def to_response(self) -> JobStatusResponse:
        return JobStatusResponse(
            job_id=self.job_id,
            kind=self.kind,
            status=self.status,
            games_completed=self.games_completed,
            games_total=self.games_total,
            current_archetype=self.current_archetype,
            created_at=self.created_at,
            updated_at=self.updated_at,
            error=self.error,
            result=self.result,
        )


class ArchitectJobManager:
    """Bounded in-process background job manager for Tier-1 & Tier-2 verification runs."""

    def __init__(self, max_workers: int = ARCHITECT_MAX_CONCURRENT_JOBS):
        self._lock = threading.Lock()
        self._jobs: Dict[str, _ArchitectJob] = {}
        self._executor = ThreadPoolExecutor(max_workers=max(1, max_workers))

    def _prune_expired(self) -> None:
        cutoff = time.time() - _JOB_TTL_SEC
        expired = [
            jid
            for jid, job in self._jobs.items()
            if job.status in ("completed", "failed", "cancelled") and job.updated_at < cutoff
        ]
        for jid in expired:
            self._jobs.pop(jid, None)

    def submit_evaluate(self, req: EvaluateJobRequest) -> JobStatusResponse:
        from digimon_gym.agents.architect_field import MetaFieldSnapshot
        from digimon_gym.agents.architect_simulator import DeckSimulator

        snapshot = MetaFieldSnapshot.from_dict(req.field_snapshot)
        if not snapshot.opponents:
            raise HTTPException(
                status_code=422,
                detail="field_snapshot has no playable opponent slots",
            )

        capped_games = min(req.games, ARCHITECT_MAX_TIER1_GAMES)
        job_id = uuid.uuid4().hex[:16]
        job = _ArchitectJob(job_id=job_id, kind="evaluate", games_total=capped_games)

        with self._lock:
            self._prune_expired()
            self._jobs[job_id] = job

        full_deck = list(req.egg_deck) + list(req.main_deck)

        def _worker() -> None:
            with self._lock:
                if job.cancel_event.is_set():
                    job.status = "cancelled"
                    job.updated_at = time.time()
                    return
                job.status = "running"
                job.updated_at = time.time()

            def _on_progress(done: int, total: int, arch: str) -> None:
                with self._lock:
                    job.games_completed = done
                    job.games_total = total
                    job.current_archetype = arch
                    job.updated_at = time.time()

            try:
                sim = DeckSimulator(
                    pilot_policy_path=req.pilot_id,
                    opponent_policy=req.opponent_policy,
                    games_per_eval=capped_games,
                    max_turns=200,
                    n_workers=1,
                    cache_enabled=False,
                    seed=req.seed,
                )
                report = sim.evaluate_deck_detailed(
                    full_deck,
                    snapshot,
                    collect_card_telemetry=req.collect_card_telemetry,
                    adaptive_allocation=req.adaptive_allocation,
                    progress_callback=_on_progress,
                    cancel_event=job.cancel_event,
                )
                with self._lock:
                    if job.cancel_event.is_set():
                        job.status = "cancelled"
                    else:
                        job.status = "completed"
                        job.result = report.to_dict()
                    job.updated_at = time.time()
            except Exception as exc:
                logger.exception("Architect evaluation job %s failed", job_id)
                with self._lock:
                    job.status = "failed"
                    job.error = str(exc)
                    job.updated_at = time.time()

        self._executor.submit(_worker)
        return job.to_response()

    def submit_verify(self, req: VerifyJobRequest) -> JobStatusResponse:
        from digimon_gym.agents.architect_field import MetaFieldSnapshot
        from digimon_gym.agents.architect_search import MultiFidelityVerifier
        from digimon_gym.agents.architect_simulator import DeckSimulator

        if req.run_tier2 and not ARCHITECT_ENABLE_TIER2:
            raise HTTPException(
                status_code=403,
                detail="Tier-2 verification is disabled on this server (ARCHITECT_ENABLE_TIER2=0).",
            )

        snapshot = MetaFieldSnapshot.from_dict(req.field_snapshot)
        if not snapshot.opponents or not req.variants:
            raise HTTPException(
                status_code=422,
                detail="Both variants and field_snapshot opponents are required",
            )

        capped_t1 = min(req.tier1_games, ARCHITECT_MAX_TIER1_GAMES)
        est_total = capped_t1 * len(req.variants)
        job_id = uuid.uuid4().hex[:16]
        job = _ArchitectJob(job_id=job_id, kind="verify", games_total=est_total)

        with self._lock:
            self._prune_expired()
            self._jobs[job_id] = job

        full_variants = {
            name: list(req.egg_deck) + list(cards) for name, cards in req.variants.items()
        }

        def _worker() -> None:
            with self._lock:
                if job.cancel_event.is_set():
                    job.status = "cancelled"
                    job.updated_at = time.time()
                    return
                job.status = "running"
                job.updated_at = time.time()

            def _on_progress(done: int, total: int, label: str) -> None:
                with self._lock:
                    job.games_completed = done
                    job.games_total = max(total, 1)
                    job.current_archetype = label
                    job.updated_at = time.time()

            try:
                sim = DeckSimulator(
                    pilot_policy_path=req.pilot_id,
                    opponent_policy=req.opponent_policy,
                    games_per_eval=capped_t1,
                    max_turns=200,
                    n_workers=1,
                    cache_enabled=False,
                    seed=req.seed,
                )
                verifier = MultiFidelityVerifier(simulator=sim, field_snapshot=snapshot)
                t1_reports, t1_ranking = verifier.verify_tier1(
                    full_variants,
                    collect_card_telemetry=True,
                    progress_callback=_on_progress,
                    cancel_event=job.cancel_event,
                )

                if req.run_tier2 and not job.cancel_event.is_set():
                    def _t2_batch(deck: List[str], fsnap: MetaFieldSnapshot, n_games: int, b_seed: int):
                        t2_sim = DeckSimulator(
                            pilot_policy_path=req.pilot_id,
                            opponent_policy=req.opponent_policy,
                            games_per_eval=max(4, n_games),
                            max_turns=200,
                            n_workers=1,
                            cache_enabled=False,
                            seed=b_seed,
                        )
                        rep = t2_sim.evaluate_deck_detailed(
                            deck, fsnap, collect_card_telemetry=False, cancel_event=job.cancel_event
                        )
                        w = sum(m.wins for m in rep.matchups.values())
                        l = sum(m.losses for m in rep.matchups.values())
                        return w, l

                    ver = verifier.verify_tier2_sprt(
                        full_variants,
                        t1_reports,
                        tier2_batch_eval_fn=_t2_batch,
                        batch_pairs=min(10, req.tier2_max_pairs),
                        max_pairs=req.tier2_max_pairs,
                        seed=req.seed + 7777,
                        progress_callback=_on_progress,
                        cancel_event=job.cancel_event,
                    )
                    payload = ver.to_dict()
                else:
                    payload = {
                        "tier1_reports": {k: v.to_dict() for k, v in t1_reports.items()},
                        "tier1_ranking": t1_ranking,
                        "tier2_fidelity_report": None,
                        "sprt_decisions": {},
                        "needs_targeted_distill": False,
                        "disagreed_variants": [],
                        "best_variant": t1_ranking[0] if t1_ranking else "base",
                    }

                with self._lock:
                    if job.cancel_event.is_set():
                        job.status = "cancelled"
                    else:
                        job.status = "completed"
                        job.result = payload
                    job.updated_at = time.time()
            except Exception as exc:
                logger.exception("Architect verify job %s failed", job_id)
                with self._lock:
                    job.status = "failed"
                    job.error = str(exc)
                    job.updated_at = time.time()

        self._executor.submit(_worker)
        return job.to_response()

    def get(self, job_id: str) -> Optional[JobStatusResponse]:
        with self._lock:
            self._prune_expired()
            job = self._jobs.get(job_id)
            return job.to_response() if job is not None else None

    def cancel(self, job_id: str) -> Optional[JobStatusResponse]:
        with self._lock:
            job = self._jobs.get(job_id)
            if job is None:
                return None
            job.cancel_event.set()
            if job.status in ("queued", "running"):
                job.status = "cancelled"
                job.updated_at = time.time()
            return job.to_response()


_job_manager = ArchitectJobManager()


@router.get("/stores")
def list_digilab_stores(
    q: Optional[str] = Query(default=None, description="Optional case-insensitive substring filter"),
    min_tournaments: int = Query(default=1, ge=0),
):
    """List or search DigiLab stores (10-min TTL cache). Returns 503 if DigiLab is offline."""
    global _store_cache_ts, _store_cache_rows
    now = time.time()

    with _store_cache_lock:
        cached_valid = bool(_store_cache_rows) and (now - _store_cache_ts) < _STORE_CACHE_TTL_SEC
        rows = list(_store_cache_rows) if cached_valid else []

    if not rows:
        try:
            from server.digilab_client import list_stores

            raw_stores = list_stores(min_tournaments=0)
            rows = [
                {
                    "store_id": s.store_id,
                    "name": s.name,
                    "city": s.city,
                    "state": s.state,
                    "scene_id": s.scene_id,
                    "tournament_count": s.tournament_count,
                }
                for s in raw_stores
            ]
            with _store_cache_lock:
                _store_cache_rows = list(rows)
                _store_cache_ts = now
        except Exception as exc:
            return JSONResponse(
                status_code=503,
                content={
                    "digilab_available": False,
                    "stores": [],
                    "detail": f"DigiLab unavailable: {exc}",
                },
            )

    filtered = [r for r in rows if r["tournament_count"] >= min_tournaments]
    if q:
        needle = q.strip().lower()
        filtered = [
            r
            for r in filtered
            if needle in r["name"].lower()
            or needle in r["city"].lower()
            or needle in r["state"].lower()
        ]
    return {"digilab_available": True, "stores": filtered[:100]}


@router.post("/meta/build")
def build_meta_field(request: MetaBuildRequest):
    """Build a deterministic MetaFieldSnapshot from DigiLab, deck_library, or custom lists."""
    from digimon_gym.agents.architect_field import (
        FieldBuilderConfig,
        RosterOverride,
        build_field_from_custom,
        build_field_from_library,
        build_store_field,
    )

    cfg = FieldBuilderConfig(
        half_life_days=request.half_life_days,
        threat_weight=request.threat_weight,
        walkin_prior=request.walkin_prior,
        min_plays=request.min_plays,
        max_lists_per_archetype=request.max_lists_per_archetype,
    )
    override = (
        RosterOverride.from_dict(request.roster_override.model_dump())
        if request.roster_override is not None
        else None
    )

    if request.source == "custom":
        if not request.custom_opponents:
            raise HTTPException(status_code=422, detail="custom_opponents is required when source='custom'")
        snapshot = build_field_from_custom(request.custom_opponents, config=cfg)
    elif request.source == "deck_library":
        snapshot = build_field_from_library(
            exclude_archetypes=request.exclude_archetypes,
            roster_override=override,
            config=cfg,
        )
    else:
        try:
            snapshot = build_store_field(
                store_name=request.store_name,
                store_id=request.store_id,
                scene_id=request.scene_id,
                since_date=request.since_date,
                event_type=request.event_type,
                exclude_archetypes=request.exclude_archetypes,
                roster_override=override,
                config=cfg,
            )
        except ValueError as exc:
            raise HTTPException(status_code=422, detail=str(exc)) from exc
        except Exception as exc:
            return JSONResponse(
                status_code=503,
                content={
                    "digilab_available": False,
                    "detail": f"DigiLab meta build failed: {exc}",
                },
            )

    if not snapshot.opponents:
        raise HTTPException(
            status_code=422,
            detail="No playable opponent slots could be built from the requested meta source.",
        )

    return snapshot.to_dict()


@router.post("/curve", response_model=CurveResponse)
def compute_deck_curve(request: CurveRequest):
    """Compute instant exact analytical hypergeometric curve metrics & optional swap deltas."""
    from collections import Counter

    from digimon_gym.agents.architect_curve import (
        compute_curve_metrics,
        compute_swap_delta_curve,
    )

    main_counts = Counter(request.main_deck)
    egg_counts = Counter(request.egg_deck)
    metrics = compute_curve_metrics(main_counts, egg_counts)

    previews: List[CurveSwapPreviewDto] = []
    for remove_id, add_id in request.preview_swaps[:20]:
        after, _delta_vec = compute_swap_delta_curve(
            main_counts, egg_counts, remove_id, add_id, baseline_metrics=metrics
        )
        previews.append(
            CurveSwapPreviewDto(
                removed=remove_id,
                added=add_id,
                curve_after=after.to_dict(),
                delta_summary={
                    "p_lv3_mull": round(after.p_lv3_mull - metrics.p_lv3_mull, 4),
                    "p_egg_matched_lv3_mull": round(
                        after.p_egg_matched_lv3_mull - metrics.p_egg_matched_lv3_mull, 4
                    ),
                    "p_brick_mull": round(after.p_brick_mull - metrics.p_brick_mull, 4),
                    "p_lv3_and_legal_lv4_t2": round(
                        after.p_lv3_and_legal_lv4_t2 - metrics.p_lv3_and_legal_lv4_t2, 4
                    ),
                    "worst_searcher_whiff_rate": round(
                        after.worst_searcher_whiff_rate - metrics.worst_searcher_whiff_rate, 4
                    ),
                },
            )
        )

    return CurveResponse(
        curve=metrics.to_dict(),
        vector=[round(float(x), 6) for x in metrics.to_vector().tolist()],
        swap_previews=previews,
    )


def _find_latest_checkpoint(pattern: str) -> Optional[Path]:
    for root in (Path(ARCHITECT_MODELS_DIR), Path(PILOT_MODELS_DIR)):
        if root.is_dir():
            matches = sorted(root.rglob(pattern), key=lambda p: p.stat().st_mtime, reverse=True)
            if matches:
                return matches[0]
    return None


@router.get("/pilots")
def list_available_pilots():
    """List built-in and local ONNX/SB3 pilot checkpoints plus Architect v2 models."""
    pilots: List[Dict[str, Any]] = [
        {
            "id": "greedy",
            "label": "Greedy Heuristic (Built-in)",
            "kind": "builtin",
            "observation_profile": None,
            "critic_calibrated": None,
        },
        {
            "id": "random",
            "label": "Random Baseline (Built-in)",
            "kind": "builtin",
            "observation_profile": None,
            "critic_calibrated": None,
        },
    ]

    models_dir = Path(PILOT_MODELS_DIR)
    if models_dir.is_dir():
        for p in sorted(models_dir.rglob("*.onnx")):
            meta: Dict[str, Any] = {}
            sidecar = Path(f"{p}.meta.json")
            if sidecar.is_file():
                try:
                    meta = json.loads(sidecar.read_text(encoding="utf-8"))
                except Exception:
                    meta = {}
            pilots.append(
                {
                    "id": str(p),
                    "label": p.stem,
                    "kind": "onnx",
                    "observation_profile": meta.get("observation_profile"),
                    "value_head": meta.get("value_head"),
                    "critic_calibrated": meta.get("critic_calibrated"),
                }
            )

    surrogates: List[str] = []
    policies: List[str] = []
    for root in (Path(ARCHITECT_MODELS_DIR), Path(PILOT_MODELS_DIR)):
        if root.is_dir():
            for p in sorted(root.rglob("*surrogate*.pt")):
                surrogates.append(str(p))
            for p in sorted(root.rglob("*attention_v2*.pt")):
                policies.append(str(p))

    return {
        "pilots": pilots,
        "surrogates": surrogates,
        "policies": policies,
        "tier2_enabled": ARCHITECT_ENABLE_TIER2,
    }


@router.post("/propose", response_model=ProposeResponse)
def propose_deck_swaps(request: ProposeRequest):
    """Run Hybrid Surrogate + Attention Policy proposal engine (< 500 ms on CPU)."""
    from digimon_gym.agents.architect_card_features import CardFeatureBank
    from digimon_gym.agents.architect_curve import CurveGuardrails
    from digimon_gym.agents.architect_field import MetaFieldSnapshot
    from digimon_gym.agents.architect_policy import MetaAttentionSwapPolicy
    from digimon_gym.agents.architect_pool import CandidatePool, CardConstraint
    from digimon_gym.agents.architect_proposer import HybridProposer
    from digimon_gym.agents.architect_simulator import DeckEvalReport
    from digimon_gym.agents.architect_surrogate import PairwiseMatchupSurrogate

    if not request.main_deck:
        raise HTTPException(status_code=422, detail="main_deck must not be empty")

    snapshot = MetaFieldSnapshot.from_dict(request.field_snapshot)
    if not snapshot.opponents:
        raise HTTPException(status_code=422, detail="field_snapshot has no opponent slots")

    constraints: Dict[str, CardConstraint] = {}
    for cid, dto in request.card_constraints.items():
        constraints[cid] = CardConstraint(
            min_count=dto.min_count,
            max_count=dto.max_count,
            locked=dto.locked,
            locked_count=dto.locked_count,
        )

    full_base = list(request.egg_deck) + list(request.main_deck)
    extra = list(request.extra_candidates)
    # Seed candidate pool with cards from opponent deck pools if archetype not in library
    pool = CandidatePool(
        base_deck=full_base,
        archetype_name=request.archetype,
        extra_cards=extra if extra else None,
        card_constraints=constraints if constraints else None,
        use_restricted_list=request.use_restricted_list,
    )

    surrogate_obj = None
    if request.surrogate_model and request.surrogate_model != "none":
        s_path = (
            _find_latest_checkpoint("*surrogate*.pt")
            if request.surrogate_model == "latest"
            else Path(request.surrogate_model)
        )
        if s_path is not None and s_path.is_file():
            try:
                surrogate_obj = PairwiseMatchupSurrogate.load(s_path)
            except Exception:
                logger.warning("Failed to load surrogate %s; using zero-shot scorer", s_path)

    policy_obj = None
    if request.policy_model and request.policy_model != "none":
        p_path = (
            _find_latest_checkpoint("*attention_v2*.pt")
            if request.policy_model == "latest"
            else Path(request.policy_model)
        )
        if p_path is not None and p_path.is_file():
            try:
                policy_obj = MetaAttentionSwapPolicy.load(p_path)
            except Exception:
                logger.warning("Failed to load policy %s; continuing with surrogate beam", p_path)

    guardrails = None
    if request.curve_guardrails is not None:
        g = request.curve_guardrails
        guardrails = CurveGuardrails(
            min_lv3_count=g.min_lv3_count,
            max_brick_mull=g.max_brick_mull,
            min_egg_matched_lv3_mull=g.min_egg_matched_lv3_mull,
            min_lv3_lv4_t2=g.min_lv3_lv4_t2,
            max_worst_searcher_whiff=g.max_worst_searcher_whiff,
        )

    baseline_diag = (
        DeckEvalReport.from_dict(request.baseline_diagnostics)
        if request.baseline_diagnostics is not None
        else None
    )

    pilot_enc = request.pilot_id if request.pilot_id.endswith((".onnx", ".pt", ".zip")) else None
    bank = CardFeatureBank(pilot_model_path=pilot_enc)
    proposer = HybridProposer(
        pool=pool,
        feature_bank=bank,
        field_snapshot=snapshot,
        surrogate=surrogate_obj,
        policy=policy_obj,
        pilot_id=request.pilot_id,
        baseline_diagnostics=baseline_diag,
        guardrails=guardrails,
    )
    res = proposer.propose(
        request.main_deck,
        request.egg_deck,
        mode=request.mode,
        max_swaps=request.max_swaps,
        top_k=request.top_k,
    )
    return ProposeResponse(
        baseline_predicted_wr=res.baseline_predicted_wr,
        baseline_curve=res.baseline_curve.to_dict(),
        plans=[ProposedSwapPlanDto(**p.to_dict()) for p in res.plans],
        elapsed_ms=res.elapsed_ms,
    )


@router.post("/jobs/evaluate", response_model=JobStatusResponse)
def start_evaluate_job(request: EvaluateJobRequest):
    """Launch an async Tier-1 DeckSimulator evaluation returning structured diagnostics."""
    return _job_manager.submit_evaluate(request)


@router.post("/jobs/verify", response_model=JobStatusResponse)
def start_verify_job(request: VerifyJobRequest):
    """Launch an async multi-variant Tier-1 + optional Tier-2 Adaptive SPRT verification job."""
    return _job_manager.submit_verify(request)


@router.get("/jobs/{job_id}", response_model=JobStatusResponse)
def get_job_status(job_id: str):
    """Poll status, progress, and completed result of an Architect job."""
    status = _job_manager.get(job_id)
    if status is None:
        raise HTTPException(status_code=404, detail=f"Architect job not found: {job_id}")
    return status


@router.delete("/jobs/{job_id}", response_model=JobStatusResponse)
def cancel_job(job_id: str):
    """Cancel a queued or running Architect job."""
    status = _job_manager.cancel(job_id)
    if status is None:
        raise HTTPException(status_code=404, detail=f"Architect job not found: {job_id}")
    return status


@router.get("/jobs/{job_id}/events")
async def stream_job_events(job_id: str):
    """Server-Sent Events progress stream for an Architect job."""
    if _job_manager.get(job_id) is None:
        raise HTTPException(status_code=404, detail=f"Architect job not found: {job_id}")

    async def _gen():
        last_key = None
        while True:
            st = _job_manager.get(job_id)
            if st is None:
                yield f"event: error\ndata: {json.dumps({'detail': 'Job expired'})}\n\n"
                break
            key = (st.status, st.games_completed, st.current_archetype)
            if key != last_key:
                last_key = key
                ev_name = "completed" if st.status == "completed" else (
                    "error" if st.status in ("failed", "cancelled") else "progress"
                )
                yield f"event: {ev_name}\ndata: {st.model_dump_json()}\n\n"
            if st.status in ("completed", "failed", "cancelled"):
                break
            await asyncio.sleep(0.25)

    return StreamingResponse(_gen(), media_type="text/event-stream")

