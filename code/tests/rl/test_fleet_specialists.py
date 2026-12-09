"""Unit tests for lockstep fleet specialist league helpers & opponent manifest exclusion."""
from __future__ import annotations

import json
from pathlib import Path

from tools.run_fleet_specialists import (
    DEFAULT_STRATIFIED_8,
    _stage_initial_league,
    build_pure_bt27_deck_pool,
    tag_specialist_meta,
)
from tools.run_v3_hybrid_campaign import build_cross_profile_opponent_manifest


def test_build_pure_bt27_deck_pool_canonicalizes_and_balances(tmp_path: Path) -> None:
    src = tmp_path / "src_decks.json"
    out = tmp_path / "pure_decks.json"
    entries = [
        {"name": "Virus Busters:bt27:sha256:aaa", "cards": ["BT27-001"]},
        {"name": "Virus Busters:bt27:sha256:bbb", "cards": ["BT27-002"]},
        {"name": "Virus Busters:sha256:old1", "cards": ["OLD-001"]},
        {"name": "Virus Busters:sha256:old2", "cards": ["OLD-002"]},
        {"name": "Royal Knights:sha256:rk1", "cards": ["RK-1"]},
        {"name": "Royal Knights:sha256:rk2", "cards": ["RK-2"]},
        {"name": "Royal Knights:sha256:rk3", "cards": ["RK-3"]},
        {"name": "Royal Knights:sha256:rk4", "cards": ["RK-4"]},
    ]
    src.write_text(json.dumps(entries), encoding="utf-8")

    archs = build_pure_bt27_deck_pool(src, out)
    assert archs == ["Royal Knights", "Virus Busters"]

    loaded = json.loads(out.read_text(encoding="utf-8"))
    assert len(loaded) == 8
    vb = [e for e in loaded if e["name"].startswith("Virus Busters:sha256:")]
    assert len(vb) == 4
    assert all(e["cards"][0].startswith("BT27-") for e in vb)


def test_specialist_manifest_omits_same_archetype_specialist_instead_of_unrestricting(tmp_path: Path) -> None:
    def _mk_model(name: str, spec_arch: str | None) -> Path:
        p = tmp_path / f"{name}.onnx"
        p.write_bytes(f"weights-{name}".encode("utf-8"))
        meta = {"observation_profile": "standard_v3", "value_semantics": "terminal_outcome"}
        if spec_arch:
            meta["specialist_archetype"] = spec_arch
        Path(f"{p}.meta.json").write_text(json.dumps(meta), encoding="utf-8")
        return p

    rk_spec = _mk_model("royal-knights_r1_spec", "Royal Knights")
    gm_spec = _mk_model("galacticmon_r1_spec", "Galacticmon")
    gen_base = _mk_model("v35_gen10_base", None)

    out_manifest = tmp_path / "opp_pool.json"
    build_cross_profile_opponent_manifest(
        out_path=out_manifest,
        selfplay_probability=0.0,
        v3_history=[],
        frozen_v2_league=[
            ("royal-knights_r1_spec", rk_spec, "search", 1.0),
            ("galacticmon_r1_spec", gm_spec, "search", 1.0),
            ("v35_gen10_base", gen_base, "search", 6.0),
        ],
        legacy_share=1.0,
        learner_decks=["Royal Knights"],
        available_archetypes=["Royal Knights", "Galacticmon", "TS Mervamon"],
    )

    payload = json.loads(out_manifest.read_text(encoding="utf-8"))
    assert payload["learner_decks"] == ["Royal Knights"]
    ids = {e["id"]: e for e in payload["opponents"]}
    # Same-archetype specialist MUST be omitted (never converted into an unrestricted generalist!)
    assert "royal-knights_r1_spec" not in ids
    assert ids["galacticmon_r1_spec"]["decks"] == ["Galacticmon"]
    assert "decks" not in ids["v35_gen10_base"]
    # Weights renormalize cleanly to 1.0
    assert abs(sum(e["weight"] for e in payload["opponents"]) - 1.0) < 1e-6


def test_tag_specialist_meta_and_default_stratified_8(tmp_path: Path) -> None:
    p = tmp_path / "chronicle_r1.onnx"
    p.write_bytes(b"dummy")
    Path(f"{p}.meta.json").write_text(json.dumps({"observation_profile": "standard_v3"}), encoding="utf-8")
    mp = tag_specialist_meta(p, "Chronicle")
    meta = json.loads(mp.read_text(encoding="utf-8"))
    assert meta["specialist_archetype"] == "Chronicle"
    assert meta["specialist_archetypes"] == ["Chronicle"]
    assert len(DEFAULT_STRATIFIED_8) == 8


def test_stage_initial_league_gpu_only_drops_cpu_only_onnx(tmp_path: Path) -> None:
    base_onnx = tmp_path / "base.onnx"
    base_onnx.write_bytes(b"base")
    Path(f"{base_onnx}.meta.json").write_text("{}", encoding="utf-8")
    base_zip = tmp_path / "base.zip"
    base_zip.write_bytes(b"zip")

    seed_league = tmp_path / "seed_league"
    seed_league.mkdir()
    zip_dir = tmp_path / "zips"
    zip_dir.mkdir()

    # Model WITH companion .zip (kept in gpu_only mode)
    (seed_league / "ts-mervamon_r3_spec.onnx").write_bytes(b"m1")
    (seed_league / "ts-mervamon_r3_spec.onnx.meta.json").write_text("{}", encoding="utf-8")
    (zip_dir / "ts-mervamon_r3_spec.zip").write_bytes(b"z1")

    # Legacy model WITHOUT .zip (dropped in gpu_only mode)
    (seed_league / "legacy_old_spec.onnx").write_bytes(b"m2")
    (seed_league / "legacy_old_spec.onnx.meta.json").write_text("{}", encoding="utf-8")

    dst_l = tmp_path / "dst_league"
    dst_z = tmp_path / "dst_zips"
    l_files, l_zips = _stage_initial_league(
        base_onnx=base_onnx,
        base_zip=base_zip,
        seed_league_dir=seed_league,
        league_zip_dirs=[zip_dir],
        dst_league_dir=dst_l,
        dst_league_zips_dir=dst_z,
        gpu_only_league=True,
    )
    onnx_names = {p.name for p in l_files if p.name.endswith(".onnx")}
    assert onnx_names == {"v35_gen10_base.onnx", "ts-mervamon_r3_spec.onnx"}
    assert {p.name for p in l_zips} == {"v35_gen10_base.zip", "ts-mervamon_r3_spec.zip"}


def test_rectangular_8x27_matrix_planning_and_specialist_discovery(tmp_path: Path) -> None:
    from tools.run_matchup_matrix import (
        SliceResult,
        build_matrix_outputs,
        discover_specialist_map,
        plan_missing_slices,
    )

    archs = [f"Arch{i:02d}" for i in range(27)]
    rows = archs[:8]
    slices = plan_missing_slices(
        archs,
        games_per_pair=20,
        games_per_slice=4,
        base_seed=1000,
        completed_keys=set(),
        row_archetypes=rows,
    )
    # 8*7/2 (28 spec-vs-spec) + 8*19 (152 spec-vs-field) = 180 pairs * 5 slices = 900 slices (3,600 games)
    assert len(slices) == 180 * 5
    assert sum(s.games for s in slices) == 3600

    ldir = tmp_path / "league"
    ldir.mkdir()
    m = ldir / "arch00_r3_spec.onnx"
    m.write_bytes(b"x")
    Path(f"{m}.meta.json").write_text(json.dumps({"specialist_archetype": "Arch00"}), encoding="utf-8")
    smap = discover_specialist_map(ldir)
    assert list(smap.keys()) == ["Arch00"]

    sample_res = [
        SliceResult(0, "Arch00", "Arch01", 0, 4, 1, 3, 1, 0, 0, "local", 1.0),
        SliceResult(1, "Arch00", "Arch08", 0, 4, 2, 4, 0, 0, 0, "local", 1.0),
    ]
    jp, pp, mp = build_matrix_outputs(
        archs=archs[:10],
        results=sample_res,
        out_dir=tmp_path / "out",
        model_label="v3.5 Wave1 Specs",
        sims=640,
        worlds=6,
        reduced_sims=64,
        games_per_pair=4,
        row_archetypes=archs[:2],
        specialist_archetypes=["Arch00", "Arch01"],
    )
    assert jp.is_file() and pp.is_file() and mp.is_file()
    md = mp.read_text(encoding="utf-8")
    assert "2×10" in md and "[SPEC]" in md


def test_matrix_stratified_opponents_and_champion_gate(tmp_path: Path, monkeypatch) -> None:
    from tools import run_fleet_specialists as rfs

    # Build a synthetic 20-opponent matrix spanning 0%..100% WR
    opps = [f"Opp{i:02d}" for i in range(20)]
    wrs = [0.0, 0.05, 0.15, 0.25, 0.30, 0.35, 0.40, 0.45, 0.48, 0.50, 0.50, 0.52, 0.55, 0.60, 0.65, 0.70, 0.80, 0.85, 0.95, 1.0]
    row = {oa: {"w": int(round(w * 20)), "l": 20 - int(round(w * 20)), "d": 0} for oa, w in zip(opps, wrs)}
    mat_path = tmp_path / "matrix.json"
    mat_path.write_text(json.dumps({"matrix": {"Jesmon": row}}), encoding="utf-8")

    strata = rfs.select_matrix_stratified_opponents("Jesmon", opps, mat_path, hard_k=5, swing_k=6, best_k=5)
    assert len(strata["hard"]) == 5
    assert len(strata["swing"]) == 6
    assert len(strata["best"]) == 5
    # Non-overlapping strata, preferring [0.15, 0.45] over 0.00/0.05 and [0.55, 0.85] over 0.95/1.00
    assert set(strata["hard"]).isdisjoint(strata["swing"])
    assert set(strata["hard"]).isdisjoint(strata["best"])
    assert set(strata["swing"]).isdisjoint(strata["best"])
    assert "Opp00" not in strata["hard"] and "Opp02" in strata["hard"]
    assert "Opp19" not in strata["best"] and "Opp17" in strata["best"]
    assert "Opp09" in strata["swing"] and "Opp10" in strata["swing"]

    # Champion map ignores generalists and .value.onnx
    ldir = tmp_path / "live_league"
    ldir.mkdir()
    s1 = ldir / "opp02_r2_spec.onnx"
    s1.write_bytes(b"s1")
    Path(f"{s1}.meta.json").write_text(json.dumps({"specialist_archetypes": ["Opp02"]}), encoding="utf-8")
    g1 = ldir / "v35_gen10_base.onnx"
    g1.write_bytes(b"g1")
    Path(f"{g1}.meta.json").write_text(json.dumps({}), encoding="utf-8")
    cmap = rfs.discover_league_champion_map(ldir)
    assert list(cmap.keys()) == ["Opp02"]

    # Stratified gate with mirror_pairs=0 uses single unweighted total scalar (field_diff > 0)
    decks = [{"name": "Jesmon:sha256:0", "cards": ["BT1-001"] * 50}] + [
        {"name": f"{oa}:sha256:0", "cards": ["BT1-002"] * 50} for oa in opps
    ]
    decks_path = tmp_path / "decks.json"
    decks_path.write_text(json.dumps(decks), encoding="utf-8")
    seen_opps: set[str] = set()

    def _fake_safe(task: dict) -> dict[str, int]:
        out: dict[str, int] = {}
        assert task["mirror_games"] == []
        for fg in task["field_games"]:
            st = fg["stratum"]
            seen_opps.add(Path(fg["opp_onnx"]).name)
            # Cand wins hard (+), draws swing, slightly loses best (-1), overall positive -> promote=True
            if st == "hard":
                out["cand_field_w"] = out.get("cand_field_w", 0) + 1
                out["inc_field_l"] = out.get("inc_field_l", 0) + 1
                out["base_field_l"] = out.get("base_field_l", 0) + 1
                out["cand_stratum_hard_w"] = out.get("cand_stratum_hard_w", 0) + 1
                out["inc_stratum_hard_l"] = out.get("inc_stratum_hard_l", 0) + 1
                out["base_stratum_hard_l"] = out.get("base_stratum_hard_l", 0) + 1
            elif st == "swing":
                out["cand_field_w"] = out.get("cand_field_w", 0) + 1
                out["inc_field_w"] = out.get("inc_field_w", 0) + 1
                out["base_field_w"] = out.get("base_field_w", 0) + 1
                out["cand_stratum_swing_w"] = out.get("cand_stratum_swing_w", 0) + 1
                out["inc_stratum_swing_w"] = out.get("inc_stratum_swing_w", 0) + 1
                out["base_stratum_swing_w"] = out.get("base_stratum_swing_w", 0) + 1
            else:
                out["cand_field_l"] = out.get("cand_field_l", 0) + 1
                out["inc_field_w"] = out.get("inc_field_w", 0) + 1
                out["base_field_w"] = out.get("base_field_w", 0) + 1
                out["cand_stratum_best_l"] = out.get("cand_stratum_best_l", 0) + 1
                out["inc_stratum_best_w"] = out.get("inc_stratum_best_w", 0) + 1
                out["base_stratum_best_w"] = out.get("base_stratum_best_w", 0) + 1
        return out

    monkeypatch.setattr(rfs, "_run_gate_task_safe", _fake_safe)
    promote, rep = rfs.evaluate_specialist_crn_gate(
        archetype="Jesmon",
        cand_onnx=tmp_path / "cand.onnx",
        inc_onnx=g1,
        base_onnx=g1,
        decks_json=decks_path,
        field_games=120,
        mirror_pairs=0,
        seed=999,
        workers=2,
        matrix_json=mat_path,
        opp_league_dir=ldir,
    )
    # 40 hard wins vs 32 best losses => +8 net wins => promotes without stratum veto!
    assert promote is True
    assert rep["gate_mode"] == "matrix_stratified"
    assert rep["mirror_games"] == 0
    assert "opp02_r2_spec.onnx" in seen_opps and "v35_gen10_base.onnx" in seen_opps
    assert rep["strata"]["hard"]["delta_vs_inc_pp"] == 100.0
    assert rep["strata"]["best"]["delta_vs_inc_pp"] == -100.0



