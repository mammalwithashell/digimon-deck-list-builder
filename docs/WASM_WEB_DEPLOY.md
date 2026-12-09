# Split-WASM Web Simulator & Private ONNX Inference Deployment

This guide covers running and deploying the **Split-WASM** web simulator, which combines:

1. **Client-Side WebAssembly Engine (`code/digimon-engine-wasm/`)** — runs the full Rust rules engine, embedded card catalog, DSL card pack, deck parser/validator, action masking, and observation tensor computation locally in a browser Web Worker at **\$0 server compute**.
2. **Stateless Private ONNX Inference Server (`code/digimon-infer-server/`)** — a lean native Rust HTTP microservice (~20 MB RSS + model weights) that keeps `.onnx` files strictly private on your server and evaluates single steps (`MLP`, `LSTM`, and `EntityAttention` with inline value head) via `POST /v1/infer`.
3. **Zero-Login Web UI (`code/frontend/`, `VITE_BUILD_TARGET=wasm`)** — Aegis-inspired tactical play launchpad, full-bleed arena, and local browser-backed deck builder with built-in ST1–ST6 starter decks.

## Architecture

```text
Browser (Static CDN / Cloudflare Pages)
  ├── React UI (WasmPlayPage, GamePage, DeckBuilderPage)
  └── Web Worker (digimon-engine-wasm)
        ├── Rules, Action Mask, Deck Validation, Cards DB
        └── Builds (obs_f32, action_mask_u8) locally
              │
              │  HTTPS POST /v1/infer (no .onnx weights ever downloaded!)
              │  { model_id, obs_b64, action_mask_b64, hidden_state_token? }
              ▼
Private Rust Inference Server (Fly.io / Cloud Run / Docker)
  ├── Validates embedded digimon_contract on startup
  ├── Decrypts/verifies HMAC-authenticated LSTM hidden_state_token
  ├── Runs single ONNX forward pass via ort (2–15ms CPU)
  └── Returns { action_id, value?, hidden_state_token?, inference_ms }
```

## 1. Build the WASM Engine

One-time prerequisites:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.118
```

Compile `digimon-engine-wasm` into `code/frontend/src/wasm/pkg/`:

```bash
chmod +x scripts/build_wasm.sh
./scripts/build_wasm.sh
```

## 2. Run the Private ONNX Inference Server

Place your `.onnx` models (with embedded `digimon_contract` metadata) inside a private directory, e.g. `./private_models/`. You can optionally place a `<model_stem>.meta.json` sidecar alongside each `.onnx` file to customize its public display name and opponent deck:

```json
{
  "id": "medusamon-entity-v3",
  "name": "Medusamon Entity v3",
  "archetype": "Medusamon",
  "deck_name": "Medusamon Meta",
  "starter_deck": "starter_st1_gaia_red",
  "notes": "EntityAttention LSTM trained on standard_v3."
}
```

Start the server locally:

```bash
INFER_MODELS_DIR=./private_models \
INFER_STATE_SECRET="replace-with-random-32-byte-hex" \
INFER_CORS_ORIGINS="http://localhost:5173" \
cargo run --release -p digimon-infer-server
```

Endpoints exposed:
- `GET /health` — liveness check & loaded model count
- `GET /v1/models` — public metadata & contracts (never paths or weights)
- `POST /v1/infer` — stateless single-step inference with encrypted recurrent tokens

### Environment Variables (`digimon-infer-server`)

| Variable | Default | Purpose |
| --- | --- | --- |
| `INFER_BIND` | `0.0.0.0:8080` | Bind address |
| `INFER_MODELS_DIR` | `models` | Private directory scanned recursively for `.onnx` files |
| `INFER_STATE_SECRET` | ephemeral random | HMAC+CTR secret for sealing LSTM `(h, c)` tokens across replicas |
| `INFER_CORS_ORIGINS` | `*` | Comma-separated allowed browser origins |
| `INFER_API_KEY` | unset (open) | Optional `Authorization: Bearer <key>` gate |
| `INFER_ORT_THREADS` | `2` | ONNX Runtime intra-op CPU threads |
| `INFER_RATE_LIMIT_RPS` | `20.0` | Per-IP token-bucket rate limit |

## 3. Run or Build the Web UI

```bash
cd code/frontend
npm install
npm run dev:wasm
```

Open `http://localhost:5173`. Even if `digimon-infer-server` is offline, the local WASM engine + Deck Builder + Greedy Bot work 100% offline.

For a production static bundle (Cloudflare Pages, Netlify, Vercel, S3+CloudFront):

```bash
cd code/frontend
VITE_INFER_API_URL=https://infer.yourdomain.com npm run build:wasm
```

Deploy `code/frontend/dist/` to any static host, and deploy `code/digimon-infer-server/Dockerfile` to Fly.io, Google Cloud Run (scale-to-zero), or a small VPS with your private models volume mounted read-only at `/models`.
