# Multi-stage Docker build for the stateless private ONNX inference server.
# Build from repository root:
#   docker build -f code/digimon-infer-server/Dockerfile -t digimon-infer-server .
# Run (mounting your private .onnx models directory read-only):
#   docker run -p 8080:8080 -v /path/to/private-models:/models:ro \
#     -e INFER_STATE_SECRET="$(openssl rand -hex 32)" \
#     -e INFER_CORS_ORIGINS="https://your-site.pages.dev" \
#     digimon-infer-server

FROM rust:1.86-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock ./
COPY code/digimon-dsl code/digimon-dsl
COPY code/digimon-engine code/digimon-engine
COPY code/digimon-infer-server code/digimon-infer-server
COPY data/cards.json data/tested_cards.json data/
COPY data/card_sources/observations/official data/card_sources/observations/official

RUN cargo build --release --manifest-path code/digimon-infer-server/Cargo.toml

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libstdc++6 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/digimon-infer-server /usr/local/bin/digimon-infer-server

ENV INFER_BIND=0.0.0.0:8080 \
    INFER_MODELS_DIR=/models \
    INFER_ORT_THREADS=2

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/digimon-infer-server"]
