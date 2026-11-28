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

# Stage 3: Validate parity using the existing DCGO parity harness
cargo run --manifest-path code/tools/dcgo-replay/Cargo.toml -- \
  --cards data/cards.json match.recording.jsonl
```

## Alignment Invariants

- **Zero action-space drift:** All emitted `ActionRow`s use `digimon_engine::action::space` (`0..2191`).
- **Batch-to-sequential expansion:** Aegis's `OrderTriggersResponse` (`order` + `optionalAnswers`), `chooseTargets` (`instanceIds[]`), `orderCards` (`order[]`), and `dnaDigivolve` (`materialPermanentIds[]`) expand cleanly into sequential 1-step engine actions.
- **Honest gap reporting:** Unsupported Aegis intents or unmapped selections emit an explicit `EncoderFailureRow` (never silently dropped), so `dcgo-replay` classifies them as `PartialPass` for transparent triage.
