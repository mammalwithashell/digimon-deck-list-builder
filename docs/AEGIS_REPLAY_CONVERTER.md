# Aegis Replay Converter (`aegis-replay`)

Translates match replays from `vinicius3333/aegis-digimon-tcg` (`aegis-replay-inputs/1` JSON and exported `.aegis-replay` files) into our canonical `RecordingV1` JSONL schema ([DCGO_RECORDING_SCHEMA.md](./DCGO_RECORDING_SCHEMA.md)) so DCGO and Aegis replays share one parity harness (`dcgo-replay`) and one action space (`ACTION_SPACE_SIZE = 2192`).

## Two-Stage Pipeline

```text
Aegis ReplayRecord / .aegis-replay
  ──► Stage 1 (code/tools/aegis-replay/extract/extract_aegis_trace.mjs)
        Emits AegisNormalizedTrace v1 JSONL (decks, first_player, resolved entity intents)
  ──► Stage 2 (code/tools/aegis-replay Rust CLI)
        Drives digimon_engine::Game in lockstep, resolves instanceId/permanentId -> 0..2191,
        expands batch plans (orderTriggers + optionalAnswers, multi-target, DNA/DigiXros),
        and emits standard RecordingV1 JSONL
  ──► Existing dcgo-replay Parity Harness (Pass / PartialPass / Fail triage)
```

## CLI Usage

```bash
# Stage 1: Normalize an Aegis replay file into AegisNormalizedTrace v1 JSONL
node code/tools/aegis-replay/extract/extract_aegis_trace.mjs match.json --out match.trace.jsonl

# Stage 2: Convert normalized trace into canonical RecordingV1 JSONL
cargo run --manifest-path code/tools/aegis-replay/Cargo.toml -- \
  --cards data/cards.json \
  --input match.trace.jsonl \
  --output match.recording.jsonl

# Stage 3: Validate parity & optionally emit `standard_v3` Phase-0 warm-start shards
cargo run --release --manifest-path code/tools/dcgo-replay/Cargo.toml -- \
  --input match.recording.jsonl \
  --cards-json data/cards.json \
  --emit-shards runs/aegis_v3_shards \
  --profile standard_v3 \
  --policy-weight 1.0 --loser-policy-weight 0.35 --policy-label-smoothing 0.05 \
  --information-regime open-decklist

# Batch harvest + DigiLab partial deck completion (avoids BT1-010/BT1-001 filler) + v3 shard emission
PYTHONPATH=code python code/tools/aegis_corpus.py convert \
  --out-dir runs/aegis_replays \
  --sets EX13,BT27 \
  --use-digilab-api \
  --emit-shards runs/aegis_v3_shards \
  --tensor-profile standard_v3
```

## Partial Deck Completion & Shard Emission

- **DigiLab / `deck_library.json` deck completion:** Public `.aegis-replay` files without full deck metadata are completed via `DigiLabDeckCompleter` (`code/tools/aegis_corpus.py`) and `extract_aegis_trace.mjs --deck-override`, preserving 100% of observed cards in exact chronological order while filling unseen deck/security slots from the highest-overlap admissible tournament list instead of starter-deck `BT1-010` Agumon / `BT1-001` Koromon.
- **Phase-0 warm-start only:** `dcgo-replay --emit-shards` admits only clean non-truncated `ReplayOutcome::Pass` games (`allow_skipped_plays = false`), emits `sec_margin.npy` and `turns_remaining.npy` for `v3` auxiliary heads, and supports winner/loser policy weighting + legal-action label smoothing. Pass the resulting directory to `run_v3_hybrid_campaign.py --warmstart-shards` (Phase 0 only; never pooled into Phase 1+ MCTS replay windows).

## Alignment Invariants

- **Zero action-space drift:** All emitted `ActionRow`s use `digimon_engine::action::space` (`0..2191`).
- **Batch-to-sequential expansion:** Aegis's `OrderTriggersResponse` (`order` + `optionalAnswers`), `chooseTargets` (`instanceIds[]`), `orderCards` (`order[]`), and `dnaDigivolve` (`materialPermanentIds[]`) expand cleanly into sequential 1-step engine actions.
- **Honest gap reporting:** Unsupported Aegis intents or unmapped selections emit an explicit `EncoderFailureRow` (never silently dropped), so `dcgo-replay` classifies them as `PartialPass` for transparent triage.
