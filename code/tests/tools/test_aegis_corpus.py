"""Offline tests for Aegis archive decoding, partial-list archetype classification, and admissibility gating."""

import gzip
import json

from tools.aegis_corpus import (
    PartialArchetypeClassifier,
    audit_replay_admissibility,
    decode_aegis_replay_bytes,
    extract_replay_card_evidence,
)


def _sample_patch_archive() -> bytes:
    payload = {
        "format": "aegis-replay",
        "version": 2,
        "id": "match-ex13-1",
        "mode": "ranked",
        "formatType": "standard",
        "format": "standard",
        "frameCount": 2,
        "winnerSeat": 0,
        "deckIcons": ["EX13-075", "BT27-103"],
        "decks": [
            None,  # partial / unshared opponent decklist on seat 0 (testing observed-only classification)
            {"mainDeck": ["BT27-103"] * 4 + ["BT1-010"] * 46, "eggDeck": ["BT1-001"] * 4},
        ],
        "frames": [
            {
                "atMs": 0,
                "events": [{"kind": "matchStarted", "firstSeat": 0}],
                "state": {
                    "phase": "Breeding",
                    "turnCount": 1,
                    "turnSeat": 0,
                    "memory": 0,
                    "players": [
                        {
                            "seat": 0,
                            "hand": [
                                {"instanceId": "h0", "cardId": "EX13-075"},
                                {"instanceId": "h1", "cardId": "ST12-15"},
                            ],
                            "battleArea": [],
                            "breeding": None,
                            "trash": [],
                            "delayZone": [],
                            "securityView": [],
                        },
                        {
                            "seat": 1,
                            "hand": [],
                            "battleArea": [],
                            "breeding": None,
                            "trash": [],
                            "delayZone": [],
                            "securityView": [],
                        },
                    ],
                },
            },
            {
                "atMs": 1000,
                "events": [
                    {"kind": "cardPlayed", "seat": 0, "cardId": "EX13-075", "instanceId": "h0"},
                    {"kind": "securityRevealed", "seat": 1, "revealedCardId": "BT27-068"},
                ],
                "patch": {
                    "o": {
                        "phase": {"r": "Main"},
                        "players": {
                            "a": {
                                "0": {
                                    "o": {
                                        "battleArea": {
                                            "r": [
                                                {
                                                    "permanentId": "perm-1",
                                                    "topCard": {"instanceId": "h0", "cardId": "EX13-075"},
                                                    "stack": [{"instanceId": "egg0", "cardId": "BT27-001", "cardKind": "DigiEgg"}],
                                                    "linked": [],
                                                }
                                            ]
                                        }
                                    }
                                }
                            },
                            "n": 2,
                        },
                    }
                },
            },
        ],
    }
    return gzip.compress(json.dumps(payload).encode("utf-8"))


def test_decode_and_extract_evidence_from_partial_patch_archive():
    obj = decode_aegis_replay_bytes(_sample_patch_archive())
    ev = extract_replay_card_evidence(obj, replay_id="match-ex13-1")

    assert ev.winner_seat == 0
    assert ev.seat_full_decks[0] is None
    assert len(ev.seat_full_decks[1] or []) == 50
    assert "EX13-075" in ev.seat_observed_cards[0]
    assert "ST12-15" in ev.seat_observed_cards[0]
    assert "BT27-001" in ev.seat_observed_eggs[0]
    assert "BT27-068" in ev.seat_observed_cards[1]
    assert ev.set_prefixes(["EX13", "BT27"]) == {"EX13", "BT27"}


def test_classifier_supports_json_string_list_decklists():
    deck_lib = {
        "archetypes": {
            "3 Great Angels": {
                "decklists": [
                    {
                        "decklist": json.dumps(["BT20-037", "EX6-030", "EX6-067", "BT14-084"]),
                    }
                ]
            }
        }
    }
    clf = PartialArchetypeClassifier(deck_lib)
    pred = clf.classify(["EX6-030", "EX6-067"], deck_icon="BT20-037")
    assert pred.archetype == "3 Great Angels"
    assert pred.matched_cards == 3


def test_partial_archetype_classifier_identifies_from_sparse_cards_and_icon():
    deck_lib = {
        "archetypes": {
            "Jesmon": {
                "decklists": [
                    {
                        "decklist_json": {
                            "digimon": [
                                {"set": "EX13", "number": "075", "count": 4},
                                {"set": "ST12", "number": "10", "count": 4},
                            ],
                            "tamer": [],
                            "option": [{"set": "ST12", "number": "15", "count": 4}, {"set": "BT1", "number": "090", "count": 2}],
                            "egg": [],
                        }
                    }
                ]
            },
            "Chronicle": {
                "decklists": [
                    {
                        "decklist_json": {
                            "digimon": [
                                {"set": "BT27", "number": "103", "count": 4},
                                {"set": "BT27", "number": "068", "count": 4},
                            ],
                            "tamer": [],
                            "option": [{"set": "BT1", "number": "090", "count": 2}],
                            "egg": [],
                        }
                    }
                ]
            },
        }
    }
    clf = PartialArchetypeClassifier(deck_lib)
    pred0 = clf.classify(["EX13-075", "ST12-15", "BT1-090"], deck_icon="EX13-075")
    pred1 = clf.classify(["BT27-068"], deck_icon="BT27-103")
    assert pred0.archetype == "Jesmon"
    assert pred0.confidence > 0.3
    assert pred1.archetype == "Chronicle"


def test_admissibility_distinguishes_observed_vs_unplayed_full_deck_cards():
    obj = decode_aegis_replay_bytes(_sample_patch_archive())
    ev = extract_replay_card_evidence(obj, replay_id="match-ex13-1")
    playable = {"EX13-075", "ST12-15", "BT27-001", "BT27-068", "BT1-010", "BT1-001"}
    adm = {
        cid: {"admissible": True}
        for cid in playable
    }
    adm["BT27-103"] = {"admissible": False}  # Blocked card present in deckIcons / seat1 unplayed deck

    audit = audit_replay_admissibility(ev, playable, adm)
    assert audit.observed_playable is True
    assert audit.observed_admissible is True
    assert audit.full_playable is False
    assert "BT27-103" in audit.full_unimplemented
    assert "BT27-103" in audit.full_blocked


def test_classify_corpus_writes_card_and_set_indexes(tmp_path, monkeypatch):
    from tools import aegis_corpus

    raw_dir = tmp_path / "raw"
    raw_dir.mkdir(parents=True, exist_ok=True)
    (raw_dir / "match-ex13-1.aegis-replay").write_bytes(_sample_patch_archive())

    deck_lib = {
        "archetypes": {
            "Jesmon": {
                "decklists": [
                    {
                        "decklist_json": {
                            "digimon": [{"set": "EX13", "number": "075", "count": 4}],
                            "tamer": [],
                            "option": [{"set": "ST12", "number": "15", "count": 4}],
                            "egg": [],
                        }
                    }
                ]
            }
        }
    }
    dl_path = tmp_path / "deck_library.json"
    dl_path.write_text(json.dumps(deck_lib), encoding="utf-8")
    adm_path = tmp_path / "card_admissibility.json"
    adm_cards = {
        cid: {"admissible": True}
        for cid in ("EX13-075", "ST12-15", "BT27-001", "BT27-068", "BT27-103", "BT1-010", "BT1-001")
    }
    adm_path.write_text(json.dumps({"cards": adm_cards}), encoding="utf-8")

    monkeypatch.setattr(
        aegis_corpus,
        "load_engine_playable_ids",
        lambda: {"EX13-075", "ST12-15", "BT27-001", "BT27-068", "BT27-103", "BT1-010", "BT1-001"},
    )

    manifest = aegis_corpus.classify_corpus(
        out_dir=tmp_path,
        sets_filter=("EX13", "BT27"),
        deck_library_path=dl_path,
        admissibility_path=adm_path,
    )
    assert manifest["total_files"] == 1
    assert manifest["unique_cards_indexed"] >= 5
    rec = manifest["records"][0]
    assert "EX13-075" in rec["all_known_cards"]
    assert "BT27-068" in rec["all_known_cards"]
    assert rec["all_sets"] == ["BT1", "BT27", "EX13", "ST12"]

    card_index = json.loads((tmp_path / "card_index.json").read_text(encoding="utf-8"))
    assert "match-ex13-1" in card_index["by_card"]["EX13-075"]
    assert "match-ex13-1" in card_index["by_card"]["BT27-068"]
    assert "match-ex13-1" in card_index["by_set"]["EX13"]
    assert "match-ex13-1" in card_index["by_archetype"]["Jesmon"]


def test_fetch_public_replays_stops_early_on_consecutive_404(tmp_path, monkeypatch):
    import urllib.error
    from email.message import Message
    from tools import aegis_corpus

    listings = [{"id": f"r-{i}", "summary": {"deckIcons": []}} for i in range(40)]
    calls = []

    def fake_http_get(url, bucket, timeout_sec=30.0):
        calls.append(url)
        if "/replays/public?" in url:
            return json.dumps({"replays": listings, "nextCursor": None}).encode("utf-8")
        raise urllib.error.HTTPError(url, 404, "Not Found", Message(), None)

    monkeypatch.setattr(aegis_corpus, "_http_get", fake_http_get)

    summary = aegis_corpus.fetch_public_replays(
        out_dir=tmp_path,
        format_filter="all",
        max_consecutive_404=5,
    )
    assert summary["upstream_file_unavailable"] is True
    assert summary["downloaded"] == 0
    assert len(summary["errors"]) == 5
    # 1 listing call + 5 file calls (stopped before iterating all 40)
    assert len(calls) == 6
    assert (tmp_path / "public_index.json").exists()


def test_training_pool_archetype_filtering(tmp_path, monkeypatch):
    from tools import aegis_corpus

    raw_dir = tmp_path / "raw"
    raw_dir.mkdir(parents=True, exist_ok=True)
    (raw_dir / "match-ex13-1.aegis-replay").write_bytes(_sample_patch_archive())

    pool_path = tmp_path / "decks.json"
    pool_path.write_text(
        json.dumps([
            {"archetype": "Jesmon:sha256:abc", "cards": ["EX13-075", "ST12-15"]},
            {"archetype": "Chronicle:sha256:def", "cards": ["BT27-068", "BT27-103"]},
        ]),
        encoding="utf-8",
    )
    dl_path = tmp_path / "deck_library.json"
    dl_path.write_text(json.dumps({"archetypes": {}}), encoding="utf-8")
    adm_path = tmp_path / "card_admissibility.json"
    adm_cards = {
        cid: {"admissible": True}
        for cid in ("EX13-075", "ST12-15", "BT27-001", "BT27-068", "BT27-103", "BT1-010", "BT1-001")
    }
    adm_path.write_text(json.dumps({"cards": adm_cards}), encoding="utf-8")
    monkeypatch.setattr(aegis_corpus, "load_engine_playable_ids", lambda: set(adm_cards.keys()))

    manifest = aegis_corpus.classify_corpus(
        out_dir=tmp_path,
        sets_filter=("EX13", "BT27"),
        deck_library_path=dl_path,
        admissibility_path=adm_path,
        deck_pool_path=pool_path,
        min_pool_overlap=0.5,
    )
    assert manifest["pool_archetypes_total"] == 2
    assert manifest["pool_both_matched"] == 1
    rec = manifest["records"][0]
    assert rec["pool_seat0_archetype"]["archetype"] == "Jesmon"
    assert rec["pool_seat1_archetype"]["archetype"] == "Chronicle"
    assert aegis_corpus._record_matches_archetypes(
        rec, allowed_archetypes={"Jesmon"}, match_mode="either", min_pool_overlap=0.5
    )
    assert not aegis_corpus._record_matches_archetypes(
        rec, allowed_archetypes={"Jesmon"}, match_mode="both", min_pool_overlap=0.5
    )


def test_fetch_skips_404_pocket_and_caches_unavailable_ids(tmp_path, monkeypatch):
    import urllib.error
    from email.message import Message
    from tools import aegis_corpus

    listings = [{"id": f"r-{i}", "summary": {"deckIcons": []}} for i in range(6)]
    calls = []

    def fake_http_get(url, bucket):
        calls.append(url)
        if "/replays/public?" in url:
            return json.dumps({"replays": listings, "nextCursor": None}).encode("utf-8")
        if any(f"/replays/r-{i}/file" in url for i in (1, 2, 3, 4)):
            raise urllib.error.HTTPError(url, 404, "Not Found", Message(), None)
        return _sample_patch_archive()

    monkeypatch.setattr(aegis_corpus, "_http_get", fake_http_get)

    s1 = aegis_corpus.fetch_public_replays(
        out_dir=tmp_path,
        format_filter="all",
        max_consecutive_404=0,
    )
    assert s1["upstream_file_unavailable"] is False
    assert s1["downloaded"] == 2
    assert len(s1["errors"]) == 4
    unavail = json.loads((tmp_path / "unavailable_ids.json").read_text(encoding="utf-8"))
    assert unavail == ["r-1", "r-2", "r-3", "r-4"]

    # Second run skips cached files and known 404s without any file HTTP calls.
    calls.clear()
    s2 = aegis_corpus.fetch_public_replays(
        out_dir=tmp_path,
        format_filter="all",
        max_consecutive_404=0,
    )
    assert s2["downloaded"] == 0
    assert s2["cached"] == 2
    assert s2["skipped_unavailable"] == 4
    assert len(calls) == 1  # listing page only


def test_extract_aegis_trace_deck_override_replaces_starter_filler(tmp_path):
    import shutil
    import subprocess
    from pathlib import Path

    node_bin = shutil.which("node")
    if not node_bin:
        return

    payload = decode_aegis_replay_bytes(_sample_patch_archive())
    payload["format"] = "aegis-replay"
    replay_path = tmp_path / "sample.aegis-replay"
    replay_path.write_bytes(gzip.compress(json.dumps(payload).encode("utf-8")))

    override_path = tmp_path / "override.json"
    override_path.write_text(
        json.dumps([
            {
                "mainDeck": ["EX13-075"] * 4 + ["ST12-15"] * 4 + ["ST12-10"] * 42,
                "eggDeck": ["BT27-001"] * 4,
            },
            None,
        ]),
        encoding="utf-8",
    )
    out_trace = tmp_path / "trace.jsonl"
    script = Path("code/tools/aegis-replay/extract/extract_aegis_trace.mjs")
    res = subprocess.run(
        [node_bin, str(script), str(replay_path), "--out", str(out_trace), "--deck-override", str(override_path)],
        capture_output=True,
        text=True,
        check=True,
    )
    assert res.returncode == 0
    header = json.loads(out_trace.read_text(encoding="utf-8").splitlines()[0])
    assert header["type"] == "match_start"
    seat0_main = header["p0_deck_post_shuffle"]
    seat0_eggs = header["p0_egg_deck"]
    assert len(seat0_main) == 50
    assert len(seat0_eggs) == 4
    assert "BT1-010" not in seat0_main
    assert "BT1-001" not in seat0_eggs
    assert "EX13-075" in seat0_main
    assert "ST12-15" in seat0_main
    assert "ST12-10" in seat0_main
    assert "BT27-001" in seat0_eggs

