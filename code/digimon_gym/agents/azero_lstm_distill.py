"""Sequence distillation from AlphaZero self-play shards into MaskableRecurrentPPO.

Consumes ``selfplay-shards-v1`` directories (chronological non-forced game
trajectories with ``game_id.npy`` and ``mover.npy``), groups rows into per-seat
episodes ``(game_id, mover)``, holds out WHOLE games for validation, and trains
a ``MaskableRecurrentActorCriticPolicy`` checkpoint with:

    loss = weighted_CE(normalized pi, masked_log_softmax(logits)) + value_coef * MSE(value, z)

Saved checkpoints are standard SB3 ``MaskableRecurrentPPO`` ``.zip`` files plus
a validated ``.meta.json`` sidecar, ready for:
  1. Warm-starting KL-anchored recurrent PPO (``pilot_training.py --lstm --init-from ...``)
  2. Exporting to native Rust ONNX (``code/tools/export_onnx.py --type lstm``)
  3. Direct evaluation via ``code/tools/anchored_eval_cli.py``
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Optional

import gymnasium as gym
import numpy as np
import torch
import torch.nn.functional as F

from model_contract import current_contract, validate_checkpoint, validate_contract

SCHEMA = "selfplay-shards-v1"


@dataclass
class SeatSequence:
    """Chronological trajectory for one seat in one game."""

    game_id: int
    mover: int
    obs: np.ndarray            # (T, obs_dim) f32
    offsets: np.ndarray        # (T + 1,) i64 local offsets into actions/visits
    actions: np.ndarray        # (nnz,) i32
    visits: np.ndarray         # (nnz,) f32
    policy_weight: np.ndarray  # (T,) f32
    z: np.ndarray              # (T,) f32
    terminated: np.ndarray     # (T,) bool
    avoid_offsets: np.ndarray = field(default_factory=lambda: np.zeros(1, dtype=np.int64))
    avoid_actions: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.int32))
    forced_selection: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.uint8))
    chain_anchor_idx: np.ndarray = field(default_factory=lambda: np.full(0, -1, dtype=np.int64))
    root_q: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.float32))
    has_root_q: bool = False
    sec_margin: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.float32))
    turns_remaining: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.float32))
    opp_archetype_id: np.ndarray = field(default_factory=lambda: np.full(0, -1, dtype=np.int32))
    has_aux: bool = False
    is_extra: bool = False

    @property
    def length(self) -> int:
        return int(self.obs.shape[0])


@dataclass
class SequenceDataset:
    sequences: list[SeatSequence]
    obs_dim: int
    action_dim: int
    observation_profile: str
    manifests: list[dict]
    exclusions: list[dict]

    @property
    def total_rows(self) -> int:
        return sum(s.length for s in self.sequences)


def _truncate_seat_sequence(seq: SeatSequence, max_steps: int) -> SeatSequence:
    k = min(seq.length, int(max_steps))
    if k >= seq.length:
        return seq
    end_act = int(seq.offsets[k])
    end_av = int(seq.avoid_offsets[k]) if len(seq.avoid_offsets) > k else 0
    anc = seq.chain_anchor_idx[:k].copy() if len(seq.chain_anchor_idx) >= k else np.full(k, -1, dtype=np.int64)
    anc = np.where((anc >= 0) & (anc < k), anc, -1).astype(np.int64)
    return SeatSequence(
        game_id=seq.game_id,
        mover=seq.mover,
        obs=seq.obs[:k].copy(),
        offsets=seq.offsets[: k + 1].copy(),
        actions=seq.actions[:end_act].copy(),
        visits=seq.visits[:end_act].copy(),
        policy_weight=seq.policy_weight[:k].copy(),
        z=seq.z[:k].copy(),
        terminated=seq.terminated[:k].copy(),
        avoid_offsets=seq.avoid_offsets[: k + 1].copy() if len(seq.avoid_offsets) > k else np.zeros(k + 1, dtype=np.int64),
        avoid_actions=seq.avoid_actions[:end_av].copy() if end_av > 0 else np.zeros(0, dtype=np.int32),
        forced_selection=seq.forced_selection[:k].copy() if len(seq.forced_selection) >= k else np.zeros(k, dtype=np.uint8),
        chain_anchor_idx=anc,
        root_q=seq.root_q[:k].copy() if len(seq.root_q) >= k else np.zeros(k, dtype=np.float32),
        has_root_q=seq.has_root_q,
        sec_margin=seq.sec_margin[:k].copy() if len(seq.sec_margin) >= k else np.zeros(k, dtype=np.float32),
        turns_remaining=seq.turns_remaining[:k].copy() if len(seq.turns_remaining) >= k else np.zeros(k, dtype=np.float32),
        opp_archetype_id=seq.opp_archetype_id[:k].copy() if len(seq.opp_archetype_id) >= k else np.full(k, -1, dtype=np.int32),
        has_aux=seq.has_aux,
        is_extra=seq.is_extra,
    )


def _subsample_extra_sequences(
    extra_seqs: list[SeatSequence],
    max_rows: int,
    seed: int,
) -> list[SeatSequence]:
    total = sum(s.length for s in extra_seqs)
    if total <= max_rows:
        return list(extra_seqs)
    rng = np.random.default_rng(seed)
    by_game: dict[int, list[SeatSequence]] = {}
    for s in extra_seqs:
        by_game.setdefault(int(s.game_id), []).append(s)
    unique_gids = np.asarray(sorted(by_game.keys()), dtype=np.int64)
    perm_gids = rng.permutation(unique_gids)

    kept: list[SeatSequence] = []
    kept_rows = 0
    for gid in perm_gids.tolist():
        g_seqs = by_game[int(gid)]
        g_rows = sum(s.length for s in g_seqs)
        if kept_rows + g_rows <= max_rows:
            kept.extend(g_seqs)
            kept_rows += g_rows

    if not kept:
        for gid in perm_gids.tolist():
            for s in by_game[int(gid)]:
                if s.length <= max_rows and kept_rows + s.length <= max_rows:
                    kept.append(s)
                    kept_rows += s.length
            if kept:
                break

    if not kept and extra_seqs:
        first_seq = by_game[int(perm_gids[0])][0]
        kept.append(_truncate_seat_sequence(first_seq, max_rows))

    return kept


def _load_sequence_shards_single_pool(
    dirs: list[Path],
    *,
    include_forced_selection: bool = False,
    enforce_same_info: bool = True,
) -> SequenceDataset:
    sequences: list[SeatSequence] = []
    manifests: list[dict] = []
    exclusions: list[dict] = []
    obs_dim: Optional[int] = None
    action_dim: Optional[int] = None
    profile: Optional[str] = None
    game_base = 0

    for d in dirs:
        manifest_path = d / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        if manifest.get("evaluation_only"):
            raise ValueError(f"{manifest_path}: policy-only evaluation cannot provide training targets")
        if manifest.get("schema") != SCHEMA:
            raise ValueError(f"{manifest_path}: schema {manifest.get('schema')!r} != {SCHEMA!r}")

        quarantine_path = d / "training_exclusions.json"
        quarantine = None
        excluded_ids: set[int] = set()
        seen_ids: set[int] = set()
        excluded_rows = 0
        if quarantine_path.exists():
            quarantine = json.loads(quarantine_path.read_text(encoding="utf-8"))
            entries = quarantine.get("games")
            expected_sha = hashlib.sha256(manifest_path.read_bytes()).hexdigest()
            if (
                quarantine.get("schema") != "selfplay-training-exclusions-v1"
                or quarantine.get("manifest_sha256") != expected_sha
                or not isinstance(entries, list)
                or not entries
            ):
                raise ValueError(f"{quarantine_path}: invalid exclusion schema or manifest hash")
            for entry in entries:
                gid = entry.get("game_id") if isinstance(entry, dict) else None
                reason = entry.get("reason") if isinstance(entry, dict) else None
                if (
                    type(gid) is not int
                    or gid < 0
                    or not isinstance(reason, str)
                    or not reason.strip()
                    or gid in excluded_ids
                ):
                    raise ValueError(f"{quarantine_path}: invalid or duplicate game exclusion")
                excluded_ids.add(gid)

        contract = validate_contract(manifest.get("model_contract"), manifest["observation_profile"])
        if contract["observation_profile"] != manifest["observation_profile"]:
            raise ValueError(f"{manifest_path}: observation_profile differs from contract")
        if (
            contract["tensor_size"] != manifest["obs_dim"]
            or contract["action_space_size"] != manifest["action_dim"]
        ):
            raise ValueError(f"{manifest_path}: dimensions differ from model contract")
        if manifest.get("value_target") != "terminal_outcome":
            raise ValueError(f"{manifest_path}: value_target must be terminal_outcome")

        if obs_dim is None:
            obs_dim = int(manifest["obs_dim"])
            action_dim = int(manifest["action_dim"])
            profile = str(manifest["observation_profile"])
        else:
            if int(manifest["obs_dim"]) != obs_dim or int(manifest["action_dim"]) != action_dim:
                raise ValueError(f"{manifest_path}: dims disagree with earlier shard dirs")
            if manifest["observation_profile"] != profile:
                raise ValueError(
                    f"{manifest_path}: observation_profile {manifest['observation_profile']!r} != {profile!r}"
                )

        from digimon_gym.agents.belief_contract import information_contract, require_same_information

        if enforce_same_info:
            require_same_information(manifests + [manifest])
        else:
            information_contract(manifest)
        manifests.append(manifest)

        # Accumulate rows per (rebased_game_id, mover) across shards in manifest order,
        # tracking (shard_idx, raw_row_idx) -> (gid, mv, local_seq_step) for chain anchor rebasing.
        by_key: dict[
            tuple[int, int],
            list[tuple[np.ndarray, np.ndarray, np.ndarray, float, float, bool, np.ndarray, int, int, int]],
        ] = {}
        kept_pos_map: dict[tuple[int, int], tuple[int, int, int]] = {}
        max_game = -1

        for shard_idx, shard in enumerate(manifest["shards"]):
            s = d / shard["dir"]
            obs = np.load(s / "obs.npy")
            off = np.load(s / "policy_offsets.npy")
            act = np.load(s / "policy_actions.npy")
            vis = np.load(s / "policy_visits.npy")
            z = np.load(s / "z.npy")
            terminated = np.load(s / "terminated.npy")
            movers = np.load(s / "mover.npy")
            games = np.load(s / "game_id.npy")
            rows = obs.shape[0]
            if (
                rows != shard["rows"]
                or off.shape != (rows + 1,)
                or z.shape != (rows,)
                or terminated.shape != (rows,)
                or movers.shape != (rows,)
                or games.shape != (rows,)
            ):
                raise ValueError(f"{s}: row bookkeeping inconsistent")
            if (
                not np.isfinite(z).all()
                or np.any(z < -1.0)
                or np.any(z > 1.0)
                or not np.all(np.isin(terminated, [0, 1]))
            ):
                raise ValueError(f"{s}: invalid terminal targets")
            if off[0] != 0 or off[-1] != len(act) or len(act) != len(vis) or not np.all(np.diff(off) > 0):
                raise ValueError(f"{s}: invalid sparse policy offsets")
            if (
                obs.shape[1] != obs_dim
                or not np.isfinite(obs).all()
                or not np.isfinite(vis).all()
                or np.any(vis < 0)
                or np.any(act < 0)
                or np.any(act >= action_dim)
            ):
                raise ValueError(f"{s}: invalid observations or policy targets")
            weight_path = s / "policy_weight.npy"
            if weight_path.exists():
                weight = np.load(weight_path)
                if weight.shape != (rows,) or not np.isfinite(weight).all() or np.any(weight < 0):
                    raise ValueError(f"{s}: invalid policy_weight array")
            else:
                weight = np.ones(rows, dtype=np.float32)

            forced_path = s / "forced_selection.npy"
            if forced_path.exists():
                forced = np.load(forced_path)
                if forced.shape != (rows,) or not np.all(np.isin(forced, [0, 1])):
                    raise ValueError(f"{s}: invalid forced_selection array")
                forced = forced.astype(np.uint8, copy=False)
                weight = np.where(forced != 0, 0.0, weight).astype(np.float32, copy=False)
            else:
                forced = np.zeros(rows, dtype=np.uint8)

            anchor_path = s / "chain_anchor_idx.npy"
            if anchor_path.exists():
                anchor = np.load(anchor_path)
                if anchor.shape != (rows,) or not np.issubdtype(anchor.dtype, np.integer):
                    raise ValueError(f"{s}: invalid chain_anchor_idx array")
                anchor = anchor.astype(np.int64, copy=True)
                if np.any((anchor != -1) & ((anchor < 0) | (anchor >= rows))):
                    raise ValueError(f"{s}: chain_anchor_idx out of bounds")
            else:
                anchor = np.full(rows, -1, dtype=np.int64)

            av_off_path = s / "avoid_offsets.npy"
            av_act_path = s / "avoid_actions.npy"
            if av_off_path.exists() or av_act_path.exists():
                if not (av_off_path.exists() and av_act_path.exists()):
                    raise ValueError(f"{s}: avoid_offsets.npy and avoid_actions.npy must be provided together")
                av_off = np.load(av_off_path)
                av_act = np.load(av_act_path)
                if (
                    av_off.shape != (rows + 1,)
                    or av_off[0] != 0
                    or av_off[-1] != len(av_act)
                    or np.any(np.diff(av_off) < 0)
                    or (len(av_act) > 0 and (np.any(av_act < 0) or np.any(av_act >= action_dim)))
                ):
                    raise ValueError(f"{s}: invalid sparse avoid targets")
            else:
                av_off = np.zeros(rows + 1, dtype=np.int64)
                av_act = np.zeros(0, dtype=np.int32)

            # Optional v3 sidecars: root_q.npy, sec_margin.npy, turns_remaining.npy, opp_archetype_id.npy
            rq_path = s / "root_q.npy"
            if rq_path.exists():
                root_q_arr = np.load(rq_path).astype(np.float32, copy=False)
                has_rq = root_q_arr.shape == (rows,) and bool(np.isfinite(root_q_arr).all())
                if not has_rq:
                    root_q_arr = np.zeros(rows, dtype=np.float32)
            else:
                root_q_arr = np.zeros(rows, dtype=np.float32)
                has_rq = False

            sm_path = s / "sec_margin.npy"
            tr_path = s / "turns_remaining.npy"
            oa_path = s / "opp_archetype_id.npy"
            has_aux_shard = sm_path.exists() and tr_path.exists()
            if has_aux_shard:
                sec_m_arr = np.load(sm_path).astype(np.float32, copy=False)
                turns_r_arr = np.load(tr_path).astype(np.float32, copy=False)
                opp_a_arr = (
                    np.load(oa_path).astype(np.int32, copy=False)
                    if oa_path.exists()
                    else np.full(rows, -1, dtype=np.int32)
                )
                if sec_m_arr.shape != (rows,) or turns_r_arr.shape != (rows,) or opp_a_arr.shape != (rows,):
                    has_aux_shard = False
                    sec_m_arr = np.zeros(rows, dtype=np.float32)
                    turns_r_arr = np.zeros(rows, dtype=np.float32)
                    opp_a_arr = np.full(rows, -1, dtype=np.int32)
            else:
                sec_m_arr = np.zeros(rows, dtype=np.float32)
                turns_r_arr = np.zeros(rows, dtype=np.float32)
                opp_a_arr = np.full(rows, -1, dtype=np.int32)

            max_game = max(max_game, int(games.max(initial=-1)))
            if excluded_ids:
                seen_ids.update(int(g) for g in np.unique(games))

            for row_idx in range(rows):
                raw_gid = int(games[row_idx])
                if raw_gid in excluded_ids:
                    excluded_rows += 1
                    continue
                is_forced = int(forced[row_idx]) != 0
                if is_forced and not include_forced_selection:
                    continue
                gid = raw_gid + game_base
                mv = int(movers[row_idx])
                s_idx, e_idx = int(off[row_idx]), int(off[row_idx + 1])
                av_s, av_e = int(av_off[row_idx]), int(av_off[row_idx + 1])
                seq_list = by_key.setdefault((gid, mv), [])
                local_step_idx = len(seq_list)
                kept_pos_map[(shard_idx, row_idx)] = (gid, mv, local_step_idx)
                seq_list.append(
                    (
                        obs[row_idx].astype(np.float32, copy=True),
                        act[s_idx:e_idx].astype(np.int32, copy=True),
                        vis[s_idx:e_idx].astype(np.float32, copy=True),
                        float(weight[row_idx]),
                        float(z[row_idx]),
                        bool(terminated[row_idx]),
                        av_act[av_s:av_e].astype(np.int32, copy=True),
                        int(forced[row_idx]),
                        shard_idx,
                        int(anchor[row_idx]),
                        float(root_q_arr[row_idx]),
                        bool(has_rq),
                        float(sec_m_arr[row_idx]),
                        float(turns_r_arr[row_idx]),
                        int(opp_a_arr[row_idx]),
                        bool(has_aux_shard),
                    )
                )

        if excluded_ids - seen_ids:
            raise ValueError(
                f"{quarantine_path}: exclusion refers to absent game IDs {sorted(excluded_ids - seen_ids)}"
            )
        if quarantine is not None:
            exclusions.append(
                {
                    "directory": str(d),
                    "manifest_sha256": quarantine["manifest_sha256"],
                    "games": quarantine["games"],
                    "excluded_rows": excluded_rows,
                }
            )

        for (gid, mv) in list(by_key.keys()):
            steps = by_key.pop((gid, mv))
            obs_arr = np.stack([st[0] for st in steps], axis=0)
            act_parts = [st[1] for st in steps]
            vis_parts = [st[2] for st in steps]
            av_parts = [st[6] for st in steps]
            lengths = [len(a) for a in act_parts]
            av_lengths = [len(a) for a in av_parts]
            local_offsets = np.concatenate(([0], np.cumsum(lengths, dtype=np.int64)))
            local_av_offsets = np.concatenate(([0], np.cumsum(av_lengths, dtype=np.int64)))
            local_anchors = np.full(len(steps), -1, dtype=np.int64)
            for step_t, st in enumerate(steps):
                s_i, raw_anc = st[8], st[9]
                if raw_anc >= 0:
                    mapped = kept_pos_map.get((s_i, raw_anc))
                    if mapped is not None and mapped[0] == gid and mapped[1] == mv and mapped[2] >= step_t:
                        local_anchors[step_t] = int(mapped[2])

            sequences.append(
                SeatSequence(
                    game_id=gid,
                    mover=mv,
                    obs=obs_arr,
                    offsets=local_offsets,
                    actions=np.concatenate(act_parts).astype(np.int32),
                    visits=np.concatenate(vis_parts).astype(np.float32),
                    policy_weight=np.asarray([st[3] for st in steps], dtype=np.float32),
                    z=np.asarray([st[4] for st in steps], dtype=np.float32),
                    terminated=np.asarray([st[5] for st in steps], dtype=bool),
                    avoid_offsets=local_av_offsets,
                    avoid_actions=(
                        np.concatenate(av_parts).astype(np.int32)
                        if any(av_lengths)
                        else np.zeros(0, dtype=np.int32)
                    ),
                    forced_selection=np.asarray([st[7] for st in steps], dtype=np.uint8),
                    chain_anchor_idx=local_anchors,
                    root_q=np.asarray([st[10] for st in steps], dtype=np.float32),
                    has_root_q=any(bool(st[11]) for st in steps),
                    sec_margin=np.asarray([st[12] for st in steps], dtype=np.float32),
                    turns_remaining=np.asarray([st[13] for st in steps], dtype=np.float32),
                    opp_archetype_id=np.asarray([st[14] for st in steps], dtype=np.int32),
                    has_aux=any(bool(st[15]) for st in steps),
                )
            )
            del steps
        game_base += max_game + 1

    if obs_dim is None or action_dim is None or profile is None:
        raise ValueError("no shard directories given")
    return SequenceDataset(
        sequences=sequences,
        obs_dim=obs_dim,
        action_dim=action_dim,
        observation_profile=profile,
        manifests=manifests,
        exclusions=exclusions,
    )


def load_sequence_shards(
    dirs: list[Path],
    *,
    include_forced_selection: bool = False,
    extra_shards: Optional[list[Path]] = None,
    max_extra_shard_share: float = 0.10,
    seed: int = 0,
) -> SequenceDataset:
    """Load validated selfplay-shards-v1 directories as chronological per-seat sequences."""
    if not (0.0 < max_extra_shard_share < 1.0):
        raise ValueError(f"max_extra_shard_share must lie in (0, 1), got {max_extra_shard_share}")
    primary_ds = _load_sequence_shards_single_pool(
        list(dirs),
        include_forced_selection=include_forced_selection,
        enforce_same_info=True,
    )
    extra_list = [Path(p) for p in (extra_shards or [])]
    if not extra_list:
        return primary_ds
    extra_ds = _load_sequence_shards_single_pool(
        extra_list,
        include_forced_selection=include_forced_selection,
        enforce_same_info=False,
    )
    if extra_ds.obs_dim != primary_ds.obs_dim or extra_ds.action_dim != primary_ds.action_dim:
        raise ValueError("extra_shards dimensions disagree with primary shards")
    if extra_ds.observation_profile != primary_ds.observation_profile:
        raise ValueError(
            f"extra_shards observation_profile {extra_ds.observation_profile!r} "
            f"!= primary {primary_ds.observation_profile!r}"
        )
    kept_extra = list(extra_ds.sequences)
    n_primary = primary_ds.total_rows
    if n_primary > 0 and extra_ds.total_rows > 0:
        max_rows = max(1, int(n_primary * max_extra_shard_share / (1.0 - max_extra_shard_share)))
        if extra_ds.total_rows > max_rows:
            kept_extra = _subsample_extra_sequences(kept_extra, max_rows=max_rows, seed=seed)
    game_shift = (max((s.game_id for s in primary_ds.sequences), default=-1) + 1)
    rebased_extra = [
        copy.replace(s, game_id=int(s.game_id) + game_shift) if hasattr(copy, "replace")
        else SeatSequence(
            game_id=int(s.game_id) + game_shift,
            mover=s.mover,
            obs=s.obs,
            offsets=s.offsets,
            actions=s.actions,
            visits=s.visits,
            policy_weight=s.policy_weight,
            z=s.z,
            terminated=s.terminated,
            avoid_offsets=s.avoid_offsets,
            avoid_actions=s.avoid_actions,
            forced_selection=s.forced_selection,
            chain_anchor_idx=s.chain_anchor_idx,
        )
        for s in kept_extra
    ]
    return SequenceDataset(
        sequences=list(primary_ds.sequences) + rebased_extra,
        obs_dim=primary_ds.obs_dim,
        action_dim=primary_ds.action_dim,
        observation_profile=primary_ds.observation_profile,
        manifests=list(primary_ds.manifests),
        exclusions=list(primary_ds.exclusions) + list(extra_ds.exclusions),
    )


def _avoid_margin_loss_sequences(
    logits: torch.Tensor,
    pi_t: torch.Tensor,
    seqs: list[SeatSequence],
    avoid_margin: float,
) -> torch.Tensor:
    """Contrastive hinge loss `relu(margin - (logit_target - logit_avoid))` on sequence steps with avoid actions."""
    t_indices: list[int] = []
    b_indices: list[int] = []
    tgt_actions: list[int] = []
    av_actions: list[int] = []
    edge_weights: list[float] = []

    pi_cpu = pi_t.detach().cpu().numpy()
    for b, seq in enumerate(seqs):
        if len(seq.avoid_actions) == 0:
            continue
        for t in range(seq.length):
            if t + 1 >= len(seq.avoid_offsets):
                break
            av_s, av_e = int(seq.avoid_offsets[t]), int(seq.avoid_offsets[t + 1])
            if av_e <= av_s:
                continue
            w = float(seq.policy_weight[t])
            if w <= 0.0:
                continue
            tgt_a = int(np.argmax(pi_cpu[t, b]))
            av_slice = [int(a) for a in seq.avoid_actions[av_s:av_e] if int(a) != tgt_a]
            if not av_slice:
                continue
            per_w = w / len(av_slice)
            for av_a in av_slice:
                t_indices.append(t)
                b_indices.append(b)
                tgt_actions.append(tgt_a)
                av_actions.append(av_a)
                edge_weights.append(per_w)

    if not t_indices:
        return logits.sum() * 0.0

    dev = logits.device
    t_t = torch.as_tensor(t_indices, dtype=torch.long, device=dev)
    b_t = torch.as_tensor(b_indices, dtype=torch.long, device=dev)
    tgt_t = torch.as_tensor(tgt_actions, dtype=torch.long, device=dev)
    av_t = torch.as_tensor(av_actions, dtype=torch.long, device=dev)
    ew_t = torch.as_tensor(edge_weights, dtype=logits.dtype, device=dev)
    logit_target = logits[t_t, b_t, tgt_t]
    logit_avoid = logits[t_t, b_t, av_t]
    hinge = torch.relu(float(avoid_margin) - (logit_target - logit_avoid))
    w_sum = ew_t.sum()
    return (hinge * ew_t).sum() / w_sum if float(w_sum) > 0.0 else logits.sum() * 0.0


def _normalize_policy_target(
    vis: np.ndarray,
    *,
    policy_target_power: float = 1.0,
    policy_prune_min_share: float = 0.0,
    policy_label_smoothing: float = 0.0,
) -> np.ndarray:
    """Convert raw MCTS visit counts into a normalized policy target distribution.

    When `policy_prune_min_share > 0`, KataGo-style pruning zeroes legal actions whose
    raw visit share falls strictly below `policy_prune_min_share` while always preserving
    the argmax action. When `policy_target_power != 1.0`, remaining shares are raised to
    `policy_target_power` before renormalizing (e.g. `1.5–2.0` concentrates probability
    mass onto MCTS's winning line rather than PUCT exploration tails). When
    `policy_label_smoothing > 0`, mixes `eps` uniform mass over legal actions so
    multi-generation distillation never collapses rare-branch priors to 0.
    """
    total = float(vis.sum())
    if total <= 0.0:
        return np.full(len(vis), 1.0 / len(vis), dtype=np.float32)
    probs = (vis / total).astype(np.float32, copy=True)
    if policy_prune_min_share > 0.0 and len(probs) > 1:
        top_idx = int(np.argmax(probs))
        probs[probs < policy_prune_min_share] = 0.0
        if probs[top_idx] <= 0.0:
            probs[top_idx] = 1.0
    if policy_target_power != 1.0:
        probs = np.power(probs, float(policy_target_power), dtype=np.float32)
    s = float(probs.sum())
    if s > 0.0:
        probs /= s
    else:
        probs[:] = 1.0 / len(probs)
    if policy_label_smoothing > 0.0 and len(probs) > 1:
        eps = float(policy_label_smoothing)
        probs = ((1.0 - eps) * probs + eps / float(len(probs))).astype(np.float32)
    return probs


def _collate_batch(
    seqs: list[SeatSequence],
    action_dim: int,
    device: torch.device,
    *,
    policy_target_power: float = 1.0,
    policy_prune_min_share: float = 0.0,
    policy_label_smoothing: float = 0.0,
) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor]:
    """Collate B variable-length seat trajectories into time-major tensors (T_max, B, ...)."""
    batch_size = len(seqs)
    max_t = max(s.length for s in seqs)
    obs_dim = seqs[0].obs.shape[1]

    obs = np.zeros((max_t, batch_size, obs_dim), dtype=np.float32)
    pi = np.zeros((max_t, batch_size, action_dim), dtype=np.float32)
    legal = np.zeros((max_t, batch_size, action_dim), dtype=bool)
    legal[:, :, 0] = True  # safe dummy legal slot on padded tail positions
    seq_mask = np.zeros((max_t, batch_size), dtype=bool)
    pol_weight = np.zeros((max_t, batch_size), dtype=np.float32)
    z = np.zeros((max_t, batch_size), dtype=np.float32)
    term = np.zeros((max_t, batch_size), dtype=bool)

    for b, seq in enumerate(seqs):
        t_len = seq.length
        obs[:t_len, b] = seq.obs
        seq_mask[:t_len, b] = True
        pol_weight[:t_len, b] = seq.policy_weight
        z[:t_len, b] = seq.z
        term[:t_len, b] = seq.terminated
        legal[:t_len, b, 0] = False
        for t in range(t_len):
            s_idx, e_idx = seq.offsets[t], seq.offsets[t + 1]
            acts = seq.actions[s_idx:e_idx]
            vis = seq.visits[s_idx:e_idx]
            legal[t, b, acts] = True
            pi[t, b, acts] = _normalize_policy_target(
                vis,
                policy_target_power=policy_target_power,
                policy_prune_min_share=policy_prune_min_share,
                policy_label_smoothing=policy_label_smoothing,
            )

    return (
        torch.as_tensor(obs, device=device),
        torch.as_tensor(pi, device=device),
        torch.as_tensor(legal, device=device),
        torch.as_tensor(seq_mask, device=device),
        torch.as_tensor(pol_weight, device=device),
        torch.as_tensor(z, device=device),
        torch.as_tensor(term, device=device),
    )


def _forward_sequences_with_aux(
    policy, obs_tb: torch.Tensor, seq_mask: Optional[torch.Tensor] = None
) -> tuple[torch.Tensor, torch.Tensor, Optional[dict[str, torch.Tensor]]]:
    """Run sequence forward for either EntityAttentionRecurrentPolicy or MaskableMlpLstmPolicy."""
    if hasattr(policy, "forward_sequence_with_aux"):
        return policy.forward_sequence_with_aux(obs_tb, seq_mask=seq_mask)

    t_max, batch_size, obs_dim = obs_tb.shape
    flat_obs = obs_tb.reshape(t_max * batch_size, obs_dim)
    feats = policy.extract_features(flat_obs)
    if policy.share_features_extractor:
        pi_feats = vf_feats = feats.reshape(t_max, batch_size, -1)
    else:
        pi_feats = feats[0].reshape(t_max, batch_size, -1)
        vf_feats = feats[1].reshape(t_max, batch_size, -1)

    dev = obs_tb.device
    h0_pi = torch.zeros(
        (policy.lstm_actor.num_layers, batch_size, policy.lstm_actor.hidden_size),
        dtype=torch.float32,
        device=dev,
    )
    c0_pi = torch.zeros_like(h0_pi)
    lstm_pi, _ = policy.lstm_actor(pi_feats, (h0_pi, c0_pi))

    if policy.lstm_critic is not None:
        h0_vf = torch.zeros(
            (policy.lstm_critic.num_layers, batch_size, policy.lstm_critic.hidden_size),
            dtype=torch.float32,
            device=dev,
        )
        c0_vf = torch.zeros_like(h0_vf)
        lstm_vf, _ = policy.lstm_critic(vf_feats, (h0_vf, c0_vf))
    elif policy.shared_lstm:
        lstm_vf = lstm_pi.detach()
    else:
        lstm_vf = policy.critic(vf_feats)

    flat_pi = policy.mlp_extractor.forward_actor(lstm_pi.reshape(t_max * batch_size, -1))
    flat_vf = policy.mlp_extractor.forward_critic(lstm_vf.reshape(t_max * batch_size, -1))
    logits = policy.action_net(flat_pi).reshape(t_max, batch_size, -1)
    values = policy.value_net(flat_vf).reshape(t_max, batch_size)
    return logits, values, None


def _forward_sequences(
    policy, obs_tb: torch.Tensor, seq_mask: Optional[torch.Tensor] = None
) -> tuple[torch.Tensor, torch.Tensor]:
    """Run shared/split feature extractor + actor/critic LSTMs over (T, B, obs_dim)."""
    logits, values, _ = _forward_sequences_with_aux(policy, obs_tb, seq_mask=seq_mask)
    return logits, values


def _collate_v3_sidecars(
    seqs: list[SeatSequence], max_t: int, device: torch.device
) -> tuple[torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor, torch.Tensor]:
    bsz = len(seqs)
    root_q = np.zeros((max_t, bsz), dtype=np.float32)
    has_rq = np.zeros((max_t, bsz), dtype=bool)
    sec_m = np.zeros((max_t, bsz), dtype=np.float32)
    turns_r = np.zeros((max_t, bsz), dtype=np.float32)
    opp_a = np.full((max_t, bsz), -1, dtype=np.int64)
    has_aux = np.zeros((max_t, bsz), dtype=bool)
    for b, seq in enumerate(seqs):
        t_len = seq.length
        if seq.has_root_q and len(seq.root_q) >= t_len:
            root_q[:t_len, b] = seq.root_q[:t_len]
            has_rq[:t_len, b] = True
        if seq.has_aux and len(seq.sec_margin) >= t_len and len(seq.turns_remaining) >= t_len:
            sec_m[:t_len, b] = seq.sec_margin[:t_len]
            turns_r[:t_len, b] = seq.turns_remaining[:t_len]
            if len(seq.opp_archetype_id) >= t_len:
                opp_a[:t_len, b] = seq.opp_archetype_id[:t_len]
            has_aux[:t_len, b] = True
    return (
        torch.as_tensor(root_q, device=device),
        torch.as_tensor(has_rq, device=device),
        torch.as_tensor(sec_m, device=device),
        torch.as_tensor(turns_r, device=device),
        torch.as_tensor(opp_a, device=device),
        torch.as_tensor(has_aux, device=device),
    )


def _evaluate_sequences(
    policy,
    seqs: list[SeatSequence],
    action_dim: int,
    seq_batch_size: int,
    constant_z: float,
    value_coef: float,
    *,
    policy_target_power: float = 1.0,
    policy_prune_min_share: float = 0.0,
    policy_label_smoothing: float = 0.0,
) -> dict:
    was_training = policy.training
    policy.set_training_mode(False)
    dev = policy.device
    ce_sum = weight_sum = 0.0
    sq_err: list[float] = []
    base_err: list[float] = []

    eval_seqs = sorted(seqs, key=lambda s: s.length)
    use_bf16 = dev.type == "cuda" and torch.cuda.is_bf16_supported()
    with torch.no_grad():
        for start in range(0, len(eval_seqs), seq_batch_size):
            batch = eval_seqs[start : start + seq_batch_size]
            obs_t, pi_t, legal_t, seq_mask_t, weight_t, z_t, term_t = _collate_batch(
                batch,
                action_dim,
                dev,
                policy_target_power=policy_target_power,
                policy_prune_min_share=policy_prune_min_share,
                policy_label_smoothing=policy_label_smoothing,
            )
            with torch.amp.autocast("cuda", dtype=torch.bfloat16, enabled=use_bf16):
                logits, values = _forward_sequences(policy, obs_t, seq_mask=seq_mask_t)
            logits = logits.float()
            values = values.float()
            values_clamped = values.clamp(-1.0, 1.0)
            masked_logits = logits.masked_fill(~legal_t, torch.finfo(logits.dtype).min)
            logp = torch.log_softmax(masked_logits, dim=-1)
            step_ce = -(pi_t * logp.masked_fill(~legal_t, 0.0)).sum(dim=-1)
            eff_w = weight_t * seq_mask_t.float()
            ce_sum += float((step_ce * eff_w).sum().item())
            weight_sum += float(eff_w.sum().item())

            val_mask = seq_mask_t & term_t
            if val_mask.any():
                preds = values_clamped[val_mask].cpu().numpy()
                targets = z_t[val_mask].cpu().numpy()
                sq_err.extend(((preds - targets) ** 2).tolist())
                base_err.extend(((constant_z - targets) ** 2).tolist())

    policy.set_training_mode(was_training)
    policy_ce = ce_sum / weight_sum if weight_sum > 0.0 else None
    value_mse = float(np.mean(sq_err)) if sq_err else None
    constant_mse = float(np.mean(base_err)) if base_err else None
    return {
        "policy_ce": policy_ce,
        "value_mse": value_mse,
        "constant_mse": constant_mse,
        "value_rows": len(sq_err),
        "value_beats_constant": (
            None if (value_mse is None or constant_mse is None) else value_mse < constant_mse
        ),
        "loss": (policy_ce or 0.0) + value_coef * (value_mse or 0.0),
    }


def _precompute_anchor_kl_cache(
    anchor_policy,
    fit_seqs: list[SeatSequence],
    action_dim: int,
    seq_batch_size: int,
    device: torch.device,
) -> dict[int, tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, int]]:
    """Run the frozen anchor policy ONCE over non-extra fit sequences and cache
    sparse legal `(t, action, p, logp, n_kl_rows)` tuples in CSR-like flat arrays.

    Mathematically identical to evaluating `anchor_policy` every epoch while
    eliminating `(epochs - 1) / epochs` of redundant anchor forward passes and
    allowing `anchor_policy` to be freed before gradient updates begin.
    """
    non_extra = [s for s in fit_seqs if not s.is_extra]
    cache: dict[int, tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, int]] = {}
    if not non_extra:
        return cache

    ordered = sorted(non_extra, key=lambda s: s.length)
    was_training = anchor_policy.training
    anchor_policy.set_training_mode(False)
    use_bf16 = device.type == "cuda" and torch.cuda.is_bf16_supported()
    with torch.no_grad():
        for start in range(0, len(ordered), seq_batch_size):
            batch = ordered[start : start + seq_batch_size]
            obs_t, _, legal_t, seq_mask_t, _, _, _ = _collate_batch(batch, action_dim, device)
            with torch.amp.autocast("cuda", dtype=torch.bfloat16, enabled=use_bf16):
                anchor_logits, _ = _forward_sequences(anchor_policy, obs_t, seq_mask=seq_mask_t)
            anchor_logits = anchor_logits.float()
            anchor_masked = anchor_logits.masked_fill(
                ~legal_t, torch.finfo(anchor_logits.dtype).min
            )
            anchor_logp = torch.log_softmax(anchor_masked, dim=-1)
            anchor_p = torch.softmax(anchor_masked, dim=-1)
            for b, seq in enumerate(batch):
                counts = np.diff(seq.offsets[: seq.length + 1])
                valid_row_mask = counts > 1
                n_kl_rows = int(valid_row_mask.sum())
                if n_kl_rows == 0:
                    empty_i = np.zeros(0, dtype=np.int32)
                    empty_f = np.zeros(0, dtype=np.float32)
                    cache[id(seq)] = (empty_i, empty_i, empty_f, empty_f, 0)
                    continue
                row_t = np.repeat(np.arange(seq.length, dtype=np.int32), counts)
                edge_keep = np.repeat(valid_row_mask, counts)
                edge_t = row_t[edge_keep]
                edge_a = seq.actions[: len(row_t)][edge_keep].astype(np.int32, copy=False)
                t_dev = torch.as_tensor(edge_t, dtype=torch.long, device=device)
                a_dev = torch.as_tensor(edge_a, dtype=torch.long, device=device)
                p_edges = anchor_p[t_dev, b, a_dev].detach().cpu().numpy().astype(np.float32, copy=False)
                lp_edges = anchor_logp[t_dev, b, a_dev].detach().cpu().numpy().astype(np.float32, copy=False)
                cache[id(seq)] = (edge_t, edge_a, p_edges, lp_edges, n_kl_rows)
    anchor_policy.set_training_mode(was_training)
    return cache


def _cached_anchor_kl_loss(
    logp: torch.Tensor,
    batch: list[SeatSequence],
    anchor_cache: dict[int, tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, int]],
    device: torch.device,
) -> torch.Tensor:
    """Compute exact masked forward KL over non-extra rows with >1 legal action."""
    t_parts: list[np.ndarray] = []
    b_parts: list[np.ndarray] = []
    a_parts: list[np.ndarray] = []
    p_parts: list[np.ndarray] = []
    lp_parts: list[np.ndarray] = []
    total_rows = 0
    for b, seq in enumerate(batch):
        if seq.is_extra:
            continue
        entry = anchor_cache.get(id(seq))
        if entry is None or entry[4] == 0:
            continue
        et, ea, ep, elp, nrows = entry
        t_parts.append(et)
        b_parts.append(np.full(len(et), b, dtype=np.int32))
        a_parts.append(ea)
        p_parts.append(ep)
        lp_parts.append(elp)
        total_rows += nrows
    if total_rows == 0 or not t_parts:
        return logp.new_zeros(())
    t_t = torch.as_tensor(np.concatenate(t_parts), dtype=torch.long, device=device)
    b_t = torch.as_tensor(np.concatenate(b_parts), dtype=torch.long, device=device)
    a_t = torch.as_tensor(np.concatenate(a_parts), dtype=torch.long, device=device)
    p_t = torch.as_tensor(np.concatenate(p_parts), dtype=torch.float32, device=device)
    lp_t = torch.as_tensor(np.concatenate(lp_parts), dtype=torch.float32, device=device)
    cur_lp = logp[t_t, b_t, a_t]
    safe_diff = torch.where(p_t > 0.0, lp_t - cur_lp, torch.zeros_like(p_t))
    term = p_t * safe_diff
    return term.sum() / float(total_rows)


def _consistency_loss_sequences(
    values: torch.Tensor,
    seqs: list[SeatSequence],
) -> torch.Tensor:
    """Continuation-consistent critic loss across local PendingSelection chain anchors within each SeatSequence."""
    mid_t: list[int] = []
    anc_t: list[int] = []
    b_idx: list[int] = []
    for b, seq in enumerate(seqs):
        if len(seq.chain_anchor_idx) == 0:
            continue
        valid = np.flatnonzero((seq.chain_anchor_idx >= 0) & (seq.chain_anchor_idx < seq.length))
        for t in valid.tolist():
            mid_t.append(int(t))
            anc_t.append(int(seq.chain_anchor_idx[t]))
            b_idx.append(b)
    if not mid_t:
        return values.sum() * 0.0
    dev = values.device
    mt = torch.as_tensor(mid_t, dtype=torch.long, device=dev)
    at = torch.as_tensor(anc_t, dtype=torch.long, device=dev)
    bt = torch.as_tensor(b_idx, dtype=torch.long, device=dev)
    v_mid = values[mt, bt]
    v_anc = values[at, bt].detach()
    return torch.mean((v_mid - v_anc) ** 2)


def _write_lstm_meta_sidecar(
    out_zip: Path,
    contract: dict,
    *,
    lstm_hidden_size: int,
    net_arch: list[int],
    features_dim: int,
    embedding_dim: int,
    information: dict,
    skip_forced_steps: bool = True,
    policy_kind: str = "mlp_lstm",
    entity_config: Optional[dict] = None,
) -> Path:
    from digimon_engine import REGISTRY_CAPACITY
    from digimon_gym.agents.pilot_training import current_action_space_structure

    meta = {
        **contract,
        "algorithm": "lstm",
        "policy_kind": str(policy_kind),
        "action_space_structure": current_action_space_structure(),
        "card_registry_capacity": int(REGISTRY_CAPACITY),
        "embedding_dim": int(embedding_dim),
        "features_dim": int(features_dim),
        "lstm_hidden_size": int(lstm_hidden_size),
        "net_arch": list(net_arch),
        "value_semantics": "terminal_outcome",
        "skip_forced_steps": bool(skip_forced_steps),
        "information": information,
    }
    if entity_config:
        meta["entity_config"] = dict(entity_config)
    meta_path = out_zip.with_suffix(".meta.json")
    meta_path.write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return meta_path


def distill_lstm(
    shard_dirs: list[Path],
    out: Path,
    *,
    init_from: Optional[Path] = None,
    init_extractor_from: Optional[Path] = None,
    policy_kind: str = "mlp_lstm",
    d_model: int = 128,
    card_dim: int = 48,
    n_heads: int = 4,
    n_attn_layers: int = 1,
    ffn_dim: int = 256,
    lstm_hidden_size: int = 256,
    net_arch: Optional[list[int]] = None,
    features_dim: int = 256,
    embedding_dim: int = 8,
    epochs: int = 6,
    seq_batch_size: int = 16,
    lr: float = 3e-4,
    cosine_lr: bool = False,
    value_coef: float = 1.0,
    q_mix: float = 0.0,
    aux_margin_coef: float = 0.15,
    aux_turns_coef: float = 0.05,
    aux_belief_coef: float = 0.10,
    consistency_coef: float = 0.25,
    max_grad_norm: float = 1.0,
    holdout_fraction: float = 0.15,
    weight_decay: float = 0.0,
    value_label_smoothing: float = 0.0,
    policy_target_power: float = 1.0,
    policy_prune_min_share: float = 0.0,
    policy_label_smoothing: float = 0.0,
    avoid_margin_coef: Optional[float] = None,
    avoid_margin: float = 1.0,
    kl_anchor_coef: float = 0.0,
    kl_anchor_from: Optional[Path] = None,
    calibrate_critic_only: bool = False,
    include_forced_selection: bool = False,
    extra_shards: Optional[list[Path]] = None,
    max_extra_shard_share: float = 0.10,
    device: str = "cpu",
    seed: int = 0,
    export_onnx: Optional[Path] = None,
) -> dict:
    """Distill chronological self-play shard trajectories into a MaskableRecurrentPPO checkpoint."""
    from digimon_gym.agents.azero_trainer import split_games
    from digimon_gym.agents.belief_contract import require_same_information
    from digimon_gym.agents.features_extractor import CardEmbeddingExtractor
    from digimon_gym.agents.maskable_recurrent import (
        MaskableMlpLstmPolicy,
        MaskableRecurrentPPO,
    )
    from sb3_contrib import MaskablePPO

    if consistency_coef < 0.0:
        raise ValueError(f"consistency_coef must be >= 0.0, got {consistency_coef}")
    if kl_anchor_coef < 0.0:
        raise ValueError(f"kl_anchor_coef must be >= 0.0, got {kl_anchor_coef}")
    if not (0.0 <= q_mix <= 1.0):
        raise ValueError(f"q_mix must lie in [0, 1], got {q_mix}")
    if policy_kind not in ("mlp_lstm", "entity"):
        raise ValueError(f"unsupported policy_kind {policy_kind!r}; expected 'mlp_lstm' or 'entity'")
    if calibrate_critic_only and init_from is None:
        raise ValueError("calibrate_critic_only requires init_from")
    if not (0.0 < max_extra_shard_share < 1.0):
        raise ValueError(f"max_extra_shard_share must lie in (0, 1), got {max_extra_shard_share}")

    torch.manual_seed(seed)
    np.random.seed(seed)
    primary_ds = _load_sequence_shards_single_pool(
        list(shard_dirs),
        include_forced_selection=include_forced_selection,
        enforce_same_info=True,
    )
    extra_list = [Path(p) for p in (extra_shards or [])]
    extra_rows_loaded = 0
    extra_rows_used = 0
    if extra_list:
        raw_extra_ds = _load_sequence_shards_single_pool(
            extra_list,
            include_forced_selection=include_forced_selection,
            enforce_same_info=False,
        )
        if raw_extra_ds.obs_dim != primary_ds.obs_dim or raw_extra_ds.action_dim != primary_ds.action_dim:
            raise ValueError("extra_shards dimensions disagree with primary shards")
        if raw_extra_ds.observation_profile != primary_ds.observation_profile:
            raise ValueError(
                f"extra_shards observation_profile {raw_extra_ds.observation_profile!r} "
                f"!= primary {primary_ds.observation_profile!r}"
            )
        extra_rows_loaded = raw_extra_ds.total_rows
        kept_extra = list(raw_extra_ds.sequences)
        if primary_ds.total_rows > 0 and extra_rows_loaded > 0:
            max_rows = max(
                1,
                int(primary_ds.total_rows * max_extra_shard_share / (1.0 - max_extra_shard_share)),
            )
            if extra_rows_loaded > max_rows:
                kept_extra = _subsample_extra_sequences(kept_extra, max_rows=max_rows, seed=seed)
        extra_rows_used = sum(s.length for s in kept_extra)
        game_shift = max((s.game_id for s in primary_ds.sequences), default=-1) + 1
        rebased_extra = [
            SeatSequence(
                game_id=int(s.game_id) + game_shift,
                mover=s.mover,
                obs=s.obs,
                offsets=s.offsets,
                actions=s.actions,
                visits=s.visits,
                policy_weight=s.policy_weight,
                z=s.z,
                terminated=s.terminated,
                avoid_offsets=s.avoid_offsets,
                avoid_actions=s.avoid_actions,
                forced_selection=s.forced_selection,
                chain_anchor_idx=s.chain_anchor_idx,
                is_extra=True,
            )
            for s in kept_extra
        ]
        ds = SequenceDataset(
            sequences=list(primary_ds.sequences) + rebased_extra,
            obs_dim=primary_ds.obs_dim,
            action_dim=primary_ds.action_dim,
            observation_profile=primary_ds.observation_profile,
            manifests=list(primary_ds.manifests),
            exclusions=list(primary_ds.exclusions) + list(raw_extra_ds.exclusions),
        )
    else:
        ds = primary_ds

    if not ds.sequences:
        raise ValueError("No trajectory sequences found in shards")

    arch = list(net_arch) if net_arch is not None else [256, 256]
    contract = current_contract(ds.observation_profile)
    information = require_same_information(ds.manifests)

    class _SpacesEnv(gym.Env):
        observation_space = gym.spaces.Box(
            -10.0, 20001.0, (contract["tensor_size"],), np.float32
        )
        action_space = gym.spaces.Discrete(contract["action_space_size"])

        def reset(self, *, seed=None, options=None):
            return np.zeros((contract["tensor_size"],), dtype=np.float32), {}

        def step(self, action):
            return np.zeros((contract["tensor_size"],), dtype=np.float32), 0.0, True, False, {}

    if init_from is not None and init_extractor_from is not None:
        raise ValueError("init_from and init_extractor_from are mutually exclusive")

    if init_from is not None:
        model = MaskableRecurrentPPO.load(
            str(init_from),
            device=device,
            custom_objects={
                "learning_rate": lr,
                "lr_schedule": lambda _: lr,
                "clip_range": lambda _: 0.2,
            },
        )
        validate_checkpoint(model, ds.observation_profile)
    else:
        if policy_kind == "entity":
            from digimon_gym.agents.entity_policy import EntityAttentionRecurrentPolicy

            model = MaskableRecurrentPPO(
                EntityAttentionRecurrentPolicy,
                _SpacesEnv(),
                n_steps=64,
                batch_size=64,
                learning_rate=lr,
                seed=seed,
                device=device,
                policy_kwargs=dict(
                    lstm_hidden_size=lstm_hidden_size,
                    tensor_profile_id=ds.observation_profile,
                    d_model=d_model,
                    card_dim=card_dim,
                    n_heads=n_heads,
                    n_attn_layers=n_attn_layers,
                    ffn_dim=ffn_dim,
                ),
            )
        else:
            model = MaskableRecurrentPPO(
                MaskableMlpLstmPolicy,
                _SpacesEnv(),
                n_steps=64,
                batch_size=64,
                learning_rate=lr,
                seed=seed,
                device=device,
                policy_kwargs=dict(
                    lstm_hidden_size=lstm_hidden_size,
                    n_lstm_layers=1,
                    enable_critic_lstm=True,
                    net_arch=dict(pi=arch, vf=arch),
                    features_extractor_class=CardEmbeddingExtractor,
                    features_extractor_kwargs=dict(
                        features_dim=features_dim,
                        embedding_dim=embedding_dim,
                        tensor_profile_id=ds.observation_profile,
                    ),
                ),
            )
        model.digimon_contract = contract
        if init_extractor_from is not None:
            try:
                src = MaskablePPO.load(str(init_extractor_from), device="cpu")
            except Exception:
                src = MaskableRecurrentPPO.load(str(init_extractor_from), device="cpu")
            validate_checkpoint(src, ds.observation_profile)
            src_sd = src.policy.state_dict()
            dst_sd = model.policy.state_dict()
            transferred = {
                k: v
                for k, v in src_sd.items()
                if "features_extractor" in k and k in dst_sd and dst_sd[k].shape == v.shape
            }
            if not transferred:
                raise ValueError(
                    f"init_extractor_from={init_extractor_from}: no matching features_extractor weights"
                )
            dst_sd.update(transferred)
            model.policy.load_state_dict(dst_sd)
            del src

    policy = model.policy

    # Optional frozen anchor / teacher policy for masked forward KL regularization
    # on non-extra rows (supports both same-arch warm-start anchoring and
    # cross-architecture teacher -> smaller-student distillation).
    anchor_policy = None
    anchor_source_path = kl_anchor_from if kl_anchor_from is not None else init_from
    if kl_anchor_coef > 0.0:
        if anchor_source_path is None:
            raise ValueError("kl_anchor_coef > 0 requires init_from or kl_anchor_from")
        if kl_anchor_from is None and init_from is not None:
            anchor_policy = copy.deepcopy(policy)
        else:
            anchor_model = MaskableRecurrentPPO.load(str(anchor_source_path), device=device)
            validate_checkpoint(anchor_model, ds.observation_profile)
            anchor_policy = anchor_model.policy
            del anchor_model
        anchor_policy.to(policy.device)
        anchor_policy.set_training_mode(False)
        for param in anchor_policy.parameters():
            param.requires_grad_(False)

    # Keep held-out validation strictly on primary (non-extra) self-play games
    # so teaching puzzles (z=+1.0) never leak into heldout_seqs or skew epoch selection.
    primary_indices = [i for i, s in enumerate(ds.sequences) if not s.is_extra]
    extra_indices = [i for i, s in enumerate(ds.sequences) if s.is_extra]
    prim_game_ids = np.asarray([ds.sequences[i].game_id for i in primary_indices], dtype=np.int64)
    if holdout_fraction > 0.0 and len(np.unique(prim_game_ids)) >= 2:
        prim_heldout = split_games(prim_game_ids, holdout_fraction, seed + 7919)
    else:
        prim_heldout = np.zeros(len(primary_indices), dtype=bool)

    fit_seqs = [ds.sequences[i] for i, is_h in zip(primary_indices, prim_heldout) if not is_h] + [
        ds.sequences[i] for i in extra_indices
    ]
    heldout_seqs = [ds.sequences[i] for i, is_h in zip(primary_indices, prim_heldout) if is_h]
    if not fit_seqs:
        raise ValueError("No sequences in fit split")

    # Precompute frozen anchor legal-action distributions once before epochs so we
    # never re-run the full Transformer forward pass on every fine-tuning epoch.
    anchor_cache: Optional[dict[int, tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, int]]] = None
    has_kl_anchor = anchor_policy is not None and kl_anchor_coef > 0.0 and not calibrate_critic_only
    if has_kl_anchor:
        anchor_cache = _precompute_anchor_kl_cache(
            anchor_policy, fit_seqs, ds.action_dim, seq_batch_size, policy.device
        )
        anchor_policy = None

    fit_term_z = np.concatenate([s.z[s.terminated] for s in fit_seqs if s.terminated.any()])
    if len(fit_term_z) == 0:
        raise ValueError("No completed-game value targets in fit split")
    constant_z = float(fit_term_z.mean())
    fit_pol_rows = sum(int((s.policy_weight > 0).sum()) for s in fit_seqs)
    if fit_pol_rows == 0:
        raise ValueError("No policy-target rows (policy_weight > 0) in fit split")

    if policy_target_power <= 0.0:
        raise ValueError(f"policy_target_power must be > 0.0, got {policy_target_power}")
    if not (0.0 <= policy_prune_min_share < 1.0):
        raise ValueError(f"policy_prune_min_share must lie in [0, 1), got {policy_prune_min_share}")
    if not (0.0 <= policy_label_smoothing < 1.0):
        raise ValueError(f"policy_label_smoothing must lie in [0, 1), got {policy_label_smoothing}")
    initial_heldout = (
        _evaluate_sequences(
            policy,
            heldout_seqs,
            ds.action_dim,
            seq_batch_size,
            constant_z,
            value_coef,
            policy_target_power=policy_target_power,
            policy_prune_min_share=policy_prune_min_share,
            policy_label_smoothing=policy_label_smoothing,
        )
        if heldout_seqs
        else None
    )

    if weight_decay < 0.0:
        raise ValueError(f"weight_decay must be >= 0.0, got {weight_decay}")
    if not (0.0 <= value_label_smoothing < 1.0):
        raise ValueError(f"value_label_smoothing must lie in [0, 1), got {value_label_smoothing}")
    if avoid_margin_coef is not None and avoid_margin_coef < 0.0:
        raise ValueError(f"avoid_margin_coef must be >= 0.0, got {avoid_margin_coef}")
    if avoid_margin < 0.0:
        raise ValueError(f"avoid_margin must be >= 0.0, got {avoid_margin}")
    has_avoid = any(len(s.avoid_actions) > 0 for s in ds.sequences)
    eff_avoid_coef = (0.2 if has_avoid else 0.0) if avoid_margin_coef is None else float(avoid_margin_coef)

    if calibrate_critic_only:
        # Freeze everything except the critic value head (PR #817 PPO value-optimism guard).
        critic_prefixes = ("entity_value_head.", "value_net.", "mlp_extractor.value_net.")
        trainable_params = []
        for name, param in policy.named_parameters():
            keep = any(name.startswith(pref) for pref in critic_prefixes)
            param.requires_grad_(keep)
            if keep:
                trainable_params.append(param)
        if not trainable_params:
            raise ValueError("calibrate_critic_only found no critic parameters to optimize")
    else:
        trainable_params = [p for p in policy.parameters() if p.requires_grad]

    if weight_decay > 0.0:
        optimizer = torch.optim.AdamW(trainable_params, lr=lr, weight_decay=weight_decay)
    else:
        optimizer = torch.optim.Adam(trainable_params, lr=lr)

    batches_per_epoch = max(1, (len(fit_seqs) + seq_batch_size - 1) // seq_batch_size)
    total_steps = max(1, epochs * batches_per_epoch)
    warmup_steps = max(1, int(0.1 * total_steps))
    global_step = 0

    def _set_step_lr(step_idx: int) -> None:
        if not cosine_lr:
            return
        if step_idx < warmup_steps:
            scale = float(step_idx + 1) / float(warmup_steps)
        else:
            prog = float(step_idx - warmup_steps) / float(max(1, total_steps - warmup_steps))
            scale = 0.1 + 0.9 * 0.5 * (1.0 + float(np.cos(np.pi * min(1.0, prog))))
        for pg in optimizer.param_groups:
            pg["lr"] = lr * scale

    rng = np.random.default_rng(seed)
    dev = policy.device
    best = {"epoch": None, "loss": float("inf"), "state": None}
    history: list[dict] = []

    for epoch in range(epochs):
        policy.set_training_mode(True)
        # Coarse length-bucketed batching: keeps short puzzle trajectories and
        # long self-play games from inflating batch T_max while randomizing
        # within buckets and shuffling batch order every epoch.
        bucket_width = max(seq_batch_size * 4, 128)
        shuffled = rng.permutation(len(fit_seqs))
        batch_slices: list[list[int]] = []
        for b_start in range(0, len(shuffled), bucket_width):
            chunk = shuffled[b_start : b_start + bucket_width].tolist()
            chunk.sort(key=lambda idx: fit_seqs[idx].length)
            for s_i in range(0, len(chunk), seq_batch_size):
                batch_slices.append(chunk[s_i : s_i + seq_batch_size])
        batch_order = rng.permutation(len(batch_slices))
        pol_sum = val_sum = av_sum = cc_sum = kl_sum = aux_sum = 0.0
        batches = 0
        for bi in batch_order.tolist():
            _set_step_lr(global_step)
            global_step += 1
            batch = [fit_seqs[idx] for idx in batch_slices[bi]]
            obs_t, pi_t, legal_t, seq_mask_t, weight_t, z_t, term_t = _collate_batch(
                batch,
                ds.action_dim,
                dev,
                policy_target_power=policy_target_power,
                policy_prune_min_share=policy_prune_min_share,
                policy_label_smoothing=policy_label_smoothing,
            )
            rq_t, has_rq_t, sec_m_t, turns_r_t, opp_a_t, has_aux_t = _collate_v3_sidecars(
                batch, obs_t.shape[0], dev
            )
            if value_label_smoothing > 0.0:
                z_t = z_t * (1.0 - value_label_smoothing)
            if q_mix > 0.0:
                blend_mask = has_rq_t & (weight_t > 0.0)
                v_target_t = torch.where(blend_mask, (1.0 - q_mix) * z_t + q_mix * rq_t, z_t)
            else:
                v_target_t = z_t

            use_bf16 = dev.type == "cuda" and torch.cuda.is_bf16_supported()
            with torch.amp.autocast("cuda", dtype=torch.bfloat16, enabled=use_bf16):
                logits, values, aux_out = _forward_sequences_with_aux(policy, obs_t, seq_mask=seq_mask_t)
            logits = logits.float()
            values = values.float()
            if aux_out is not None:
                aux_out = {k: v.float() for k, v in aux_out.items()}
            masked_logits = logits.masked_fill(~legal_t, torch.finfo(logits.dtype).min)
            logp = torch.log_softmax(masked_logits, dim=-1)
            step_ce = -(pi_t * logp.masked_fill(~legal_t, 0.0)).sum(dim=-1)
            eff_w = weight_t * seq_mask_t.float()
            w_total = eff_w.sum()
            policy_loss = (
                (step_ce * eff_w).sum() / w_total if float(w_total) > 0.0 else step_ce.sum() * 0.0
            )
            val_mask = seq_mask_t & term_t
            value_loss = (
                F.mse_loss(values[val_mask], v_target_t[val_mask])
                if val_mask.any()
                else values.sum() * 0.0
            )

            if calibrate_critic_only:
                loss = value_loss
                consistency_loss = (
                    _consistency_loss_sequences(values, batch)
                    if consistency_coef > 0.0
                    else values.sum() * 0.0
                )
                if consistency_coef > 0.0:
                    loss = loss + float(consistency_coef) * consistency_loss
                avoid_loss = logits.sum() * 0.0
                kl_loss = logits.sum() * 0.0
                aux_loss = values.sum() * 0.0
            else:
                loss = policy_loss + value_coef * value_loss

                if consistency_coef > 0.0:
                    consistency_loss = _consistency_loss_sequences(values, batch)
                    loss = loss + float(consistency_coef) * consistency_loss
                else:
                    consistency_loss = values.sum() * 0.0

                if eff_avoid_coef > 0.0:
                    avoid_loss = _avoid_margin_loss_sequences(logits, pi_t, batch, avoid_margin)
                    loss = loss + eff_avoid_coef * avoid_loss
                else:
                    avoid_loss = logits.sum() * 0.0

                if anchor_cache is not None and kl_anchor_coef > 0.0:
                    kl_loss = _cached_anchor_kl_loss(logp, batch, anchor_cache, dev)
                    loss = loss + float(kl_anchor_coef) * kl_loss
                else:
                    kl_loss = logits.sum() * 0.0

                # Training-only auxiliary heads (omitted from ONNX export)
                aux_loss = values.sum() * 0.0
                if aux_out is not None:
                    aux_m = seq_mask_t & term_t & has_aux_t
                    if aux_m.any():
                        if aux_margin_coef > 0.0 and "sec_margin" in aux_out:
                            aux_loss = aux_loss + float(aux_margin_coef) * F.mse_loss(
                                aux_out["sec_margin"][aux_m], sec_m_t[aux_m]
                            )
                        if aux_turns_coef > 0.0 and "turns_remaining" in aux_out:
                            aux_loss = aux_loss + float(aux_turns_coef) * F.mse_loss(
                                aux_out["turns_remaining"][aux_m], turns_r_t[aux_m]
                            )
                    if aux_belief_coef > 0.0 and "opp_archetype_logits" in aux_out:
                        n_cls = int(aux_out["opp_archetype_logits"].shape[-1])
                        bel_m = seq_mask_t & has_aux_t & (opp_a_t >= 0) & (opp_a_t < n_cls)
                        if bel_m.any():
                            aux_loss = aux_loss + float(aux_belief_coef) * F.cross_entropy(
                                aux_out["opp_archetype_logits"][bel_m], opp_a_t[bel_m]
                            )
                    loss = loss + aux_loss

            optimizer.zero_grad()
            loss.backward()
            if max_grad_norm > 0.0:
                torch.nn.utils.clip_grad_norm_(trainable_params, max_grad_norm)
            optimizer.step()

            pol_sum += float(policy_loss.detach().item())
            val_sum += float(value_loss.detach().item())
            av_sum += float(avoid_loss.detach().item())
            cc_sum += float(consistency_loss.detach().item())
            kl_sum += float(kl_loss.detach().item())
            aux_sum += float(aux_loss.detach().item())
            batches += 1

        epoch_stats: dict = {
            "epoch": epoch,
            "policy_loss": pol_sum / max(batches, 1),
            "value_loss": val_sum / max(batches, 1),
            "consistency_loss": cc_sum / max(batches, 1),
        }
        if eff_avoid_coef > 0.0 and not calibrate_critic_only:
            epoch_stats["avoid_loss"] = av_sum / max(batches, 1)
        if has_kl_anchor:
            epoch_stats["kl_anchor_loss"] = kl_sum / max(batches, 1)
        if aux_sum > 0.0:
            epoch_stats["aux_loss"] = aux_sum / max(batches, 1)
        if heldout_seqs:
            heldout_stats = _evaluate_sequences(
                policy,
                heldout_seqs,
                ds.action_dim,
                seq_batch_size,
                constant_z,
                value_coef,
                policy_target_power=policy_target_power,
                policy_prune_min_share=policy_prune_min_share,
                policy_label_smoothing=policy_label_smoothing,
            )
            epoch_stats["heldout"] = heldout_stats
            sel_metric = heldout_stats["value_mse"] if calibrate_critic_only else heldout_stats["loss"]
            if sel_metric < best["loss"]:
                best = {
                    "epoch": epoch,
                    "loss": sel_metric,
                    "state": copy.deepcopy(policy.state_dict()),
                }
        history.append(epoch_stats)
        print(
            f"  [lstm_distill] epoch {epoch}: policy_loss={epoch_stats['policy_loss']:.4f} "
            f"value_loss={epoch_stats['value_loss']:.4f} "
            f"consistency_loss={epoch_stats['consistency_loss']:.4f}"
            + (f" avoid_loss={epoch_stats['avoid_loss']:.4f}" if "avoid_loss" in epoch_stats else "")
            + (f" kl_anchor={epoch_stats['kl_anchor_loss']:.4f}" if "kl_anchor_loss" in epoch_stats else "")
            + (
                f" | heldout loss={epoch_stats['heldout']['loss']:.4f} "
                f"(ce={epoch_stats['heldout']['policy_ce']:.4f}, "
                f"mse={epoch_stats['heldout']['value_mse']:.4f} vs const {epoch_stats['heldout']['constant_mse']:.4f})"
                if "heldout" in epoch_stats
                else ""
            ),
            flush=True,
        )

    selection = None
    if best["state"] is not None:
        policy.load_state_dict(best["state"])
        selection = {
            "metric": "heldout policy_ce + value_coef * value_mse",
            "best_epoch": best["epoch"],
            "epochs_run": epochs,
            "initial": initial_heldout,
            "selected": history[best["epoch"]]["heldout"],
        }
        print(f"  [lstm_distill] restored best held-out epoch {best['epoch']} of {epochs}", flush=True)

    if calibrate_critic_only:
        for param in policy.parameters():
            param.requires_grad_(True)

    skip_forced = not bool(include_forced_selection)
    policy.set_training_mode(False)
    model.digimon_contract = contract
    model.digimon_value_semantics = "terminal_outcome"
    model.digimon_information = information
    model.digimon_skip_forced_steps = skip_forced

    out = Path(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    model.save(str(out))
    actual_hidden = int(policy.lstm_actor.hidden_size)
    actual_features = int(policy.features_extractor.features_dim)
    actual_embed = int(getattr(policy.features_extractor, "embedding", None).embedding_dim) if hasattr(policy.features_extractor, "embedding") else embedding_dim
    is_entity = hasattr(policy, "entity_trunk")
    entity_cfg = (
        {
            "d_model": int(policy.d_model),
            "card_dim": int(policy.card_dim),
            "n_heads": int(policy.n_heads),
            "n_attn_layers": int(policy.n_attn_layers),
            "ffn_dim": int(policy.ffn_dim),
            "pointer_dim": int(policy.pointer_dim),
        }
        if is_entity
        else None
    )
    meta_path = _write_lstm_meta_sidecar(
        out,
        contract,
        lstm_hidden_size=actual_hidden,
        net_arch=arch,
        features_dim=actual_features,
        embedding_dim=actual_embed,
        information=information,
        skip_forced_steps=skip_forced,
        policy_kind="entity" if is_entity else "mlp_lstm",
        entity_config=entity_cfg,
    )

    if export_onnx is not None:
        repo_root = Path(__file__).resolve().parents[3]
        cmd = [
            sys.executable,
            str(repo_root / "code" / "tools" / "export_onnx.py"),
            "--type",
            "lstm",
            "--input",
            str(out),
            "--output",
            str(export_onnx),
            "--tensor-profile",
            ds.observation_profile,
        ]
        res = subprocess.run(cmd, capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"export_onnx failed:\n{res.stdout}\n{res.stderr}")

    return {
        "schema": "lstm-distill-summary-v1",
        "sequences": len(ds.sequences),
        "fit_sequences": len(fit_seqs),
        "heldout_sequences": len(heldout_seqs),
        "total_rows": ds.total_rows,
        "extra_rows_loaded": int(extra_rows_loaded),
        "extra_rows_used": int(extra_rows_used),
        "include_forced_selection": bool(include_forced_selection),
        "consistency_coef": float(consistency_coef),
        "kl_anchor_coef": float(kl_anchor_coef),
        "kl_anchor_from": str(anchor_source_path) if (has_kl_anchor and anchor_source_path is not None) else None,
        "lstm_hidden_size": actual_hidden,
        "excluded_games": sum(len(q["games"]) for q in ds.exclusions),
        "weight_decay": float(weight_decay),
        "value_label_smoothing": float(value_label_smoothing),
        "policy_label_smoothing": float(policy_label_smoothing),
        "epochs": history,
        "selection": selection,
        "out": str(out),
        "meta_sidecar": str(meta_path),
        "export_onnx": str(export_onnx) if export_onnx else None,
        "model_contract": validate_checkpoint(model, ds.observation_profile),
    }


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    p.add_argument("--shards", type=Path, nargs="+", required=True)
    p.add_argument(
        "--extra-shards",
        type=Path,
        nargs="*",
        default=[],
        help="auxiliary puzzle/curriculum shard directories (capped by --max-extra-shard-share)",
    )
    p.add_argument(
        "--max-extra-shard-share",
        type=float,
        default=0.10,
        help="maximum row share in (0, 1) permitted for --extra-shards relative to total rows",
    )
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--init-from", type=Path, default=None)
    p.add_argument("--init-extractor-from", type=Path, default=None)
    p.add_argument("--policy-kind", choices=["mlp_lstm", "entity"], default="mlp_lstm")
    p.add_argument("--d-model", type=int, default=128)
    p.add_argument("--card-dim", type=int, default=48)
    p.add_argument("--n-heads", type=int, default=4)
    p.add_argument("--n-attn-layers", type=int, default=1)
    p.add_argument("--ffn-dim", type=int, default=256)
    p.add_argument("--lstm-hidden-size", type=int, default=256)
    p.add_argument("--net-arch", type=str, default="256,256")
    p.add_argument("--features-dim", type=int, default=256)
    p.add_argument("--embedding-dim", type=int, default=8)
    p.add_argument("--epochs", type=int, default=6)
    p.add_argument("--seq-batch-size", type=int, default=16)
    p.add_argument("--lr", type=float, default=3e-4)
    p.add_argument("--cosine-lr", action="store_true", default=False)
    p.add_argument("--value-coef", type=float, default=1.0)
    p.add_argument("--q-mix", type=float, default=0.0,
                   help="blend weight in [0, 1] mixing root_q.npy with terminal z on searched rows")
    p.add_argument("--aux-margin-coef", type=float, default=0.15)
    p.add_argument("--aux-turns-coef", type=float, default=0.05)
    p.add_argument("--aux-belief-coef", type=float, default=0.10)
    p.add_argument("--calibrate-critic-only", action="store_true", default=False,
                   help="freeze actor/trunk and refit only the critic value head on search shards")
    p.add_argument(
        "--consistency-coef",
        type=float,
        default=0.25,
        help="continuation-consistent critic loss coefficient on PendingSelection chains (0.0 disables)",
    )
    p.add_argument(
        "--include-forced-selection",
        action="store_true",
        default=False,
        help="include forced_selection == 1 steps in SeatSequences instead of filtering them out",
    )
    p.add_argument("--max-grad-norm", type=float, default=1.0)
    p.add_argument("--holdout-fraction", type=float, default=0.15)
    p.add_argument("--weight-decay", type=float, default=0.0)
    p.add_argument("--value-label-smoothing", type=float, default=0.0)
    p.add_argument("--policy-target-power", type=float, default=1.0,
                   help="exponent applied to normalized MCTS visit shares (>1 sharpens 0-sim policy onto winning lines)")
    p.add_argument("--policy-prune-min-share", type=float, default=0.0,
                   help="KataGo-style pruning threshold: zero actions below this visit share (preserving argmax) before renormalizing")
    p.add_argument("--policy-label-smoothing", type=float, default=0.0,
                   help="uniform smoothing epsilon mixed over legal actions after pruning/power (prevents 1e-8 prior collapse)")
    p.add_argument("--avoid-margin-coef", type=float, default=None,
                   help="contrastive hinge weight on avoid_actions.npy (default: 0.2 when present, else 0.0)")
    p.add_argument("--avoid-margin", type=float, default=1.0,
                   help="logit margin for relu(margin - (logit_target - logit_avoid))")
    p.add_argument("--kl-anchor-coef", type=float, default=0.0,
                   help="masked forward KL weight against --kl-anchor-from (or --init-from) on non-extra rows")
    p.add_argument("--kl-anchor-from", type=Path, default=None,
                   help="frozen teacher/anchor MaskableRecurrentPPO .zip for KL regularization (defaults to --init-from)")
    p.add_argument("--device", default="cpu")
    p.add_argument("--seed", type=int, default=0)
    p.add_argument("--export-onnx", type=Path, default=None)
    p.add_argument("--summary-out", type=Path, default=None)
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    arch = [int(x) for x in args.net_arch.split(",") if x.strip()]
    summary = distill_lstm(
        shard_dirs=list(args.shards),
        out=args.out,
        init_from=args.init_from,
        init_extractor_from=args.init_extractor_from,
        policy_kind=args.policy_kind,
        d_model=args.d_model,
        card_dim=args.card_dim,
        n_heads=args.n_heads,
        n_attn_layers=args.n_attn_layers,
        ffn_dim=args.ffn_dim,
        lstm_hidden_size=args.lstm_hidden_size,
        net_arch=arch,
        features_dim=args.features_dim,
        embedding_dim=args.embedding_dim,
        epochs=args.epochs,
        seq_batch_size=args.seq_batch_size,
        lr=args.lr,
        cosine_lr=args.cosine_lr,
        value_coef=args.value_coef,
        q_mix=args.q_mix,
        aux_margin_coef=args.aux_margin_coef,
        aux_turns_coef=args.aux_turns_coef,
        aux_belief_coef=args.aux_belief_coef,
        calibrate_critic_only=args.calibrate_critic_only,
        consistency_coef=args.consistency_coef,
        max_grad_norm=args.max_grad_norm,
        holdout_fraction=args.holdout_fraction,
        weight_decay=args.weight_decay,
        value_label_smoothing=args.value_label_smoothing,
        policy_target_power=args.policy_target_power,
        policy_prune_min_share=args.policy_prune_min_share,
        policy_label_smoothing=args.policy_label_smoothing,
        avoid_margin_coef=args.avoid_margin_coef,
        avoid_margin=args.avoid_margin,
        kl_anchor_coef=args.kl_anchor_coef,
        kl_anchor_from=args.kl_anchor_from,
        include_forced_selection=args.include_forced_selection,
        extra_shards=list(args.extra_shards),
        max_extra_shard_share=args.max_extra_shard_share,
        device=args.device,
        seed=args.seed,
        export_onnx=args.export_onnx,
    )
    if args.summary_out is not None:
        args.summary_out.parent.mkdir(parents=True, exist_ok=True)
        args.summary_out.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
