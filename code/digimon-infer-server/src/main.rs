//! Stateless private ONNX inference HTTP server for the Split-WASM Digimon TCG
//! web simulator.
//!
//! Architecture:
//! - Browser runs `digimon-engine-wasm` (100% of game rules, masking, deck
//!   tools, and observation tensor computation).
//! - This service holds the private `.onnx` files in memory and exposes ONLY:
//!     * `GET  /health`     — liveness & loaded model count
//!     * `GET  /v1/models`  — public metadata (contract + display name, never weights)
//!     * `POST /v1/infer`   — stateless single-step inference returning `action_id`
//!       and an authenticated, encrypted `hidden_state_token` for LSTM/Entity models.
//!
//! Environment variables:
//! - `INFER_BIND`             (default `0.0.0.0:8080`)
//! - `INFER_MODELS_DIR`       (default `models`)
//! - `INFER_STATE_SECRET`     (recommended in production; random if unset)
//! - `INFER_API_KEY`          (optional bearer token; open if unset)
//! - `INFER_CORS_ORIGINS`     (comma-separated allowed origins; `*` if unset)
//! - `INFER_ORT_THREADS`      (default `2`)
//! - `INFER_RATE_LIMIT_RPS`   (default `20.0`, per-IP token bucket)

mod crypto;
mod model_store;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use digimon_engine::action::ACTION_SPACE_SIZE;
use serde::{Deserialize, Serialize};
use tower_http::cors::{Any, CorsLayer};

use crate::crypto::StateSeal;
use crate::model_store::{ModelStore, PublicModelInfo, TopAction};

struct AppState {
    store: ModelStore,
    seal: StateSeal,
    api_key: Option<String>,
    rate_limiter: Mutex<RateLimiter>,
}

// ─── Per-IP token bucket rate limiter ────────────────────────────────────

struct Bucket {
    tokens: f64,
    last: Instant,
}

struct RateLimiter {
    rps: f64,
    burst: f64,
    buckets: HashMap<IpAddr, Bucket>,
}

impl RateLimiter {
    fn new(rps: f64) -> Self {
        let rps = rps.max(1.0);
        Self {
            rps,
            burst: (rps * 2.0).max(10.0),
            buckets: HashMap::new(),
        }
    }

    fn allow(&mut self, ip: IpAddr) -> bool {
        let now = Instant::now();
        // Periodically prune stale buckets to bound memory.
        if self.buckets.len() > 10_000 {
            self.buckets
                .retain(|_, b| now.duration_since(b.last).as_secs() < 300);
        }
        let bucket = self.buckets.entry(ip).or_insert(Bucket {
            tokens: self.burst,
            last: now,
        });
        let elapsed = now.duration_since(bucket.last).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.rps).min(self.burst);
        bucket.last = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

// ─── HTTP DTOs ───────────────────────────────────────────────────────────

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    models_loaded: usize,
    action_space_size: usize,
    action_schema_version: u32,
}

#[derive(Serialize)]
struct ModelsResponse {
    models: Vec<PublicModelInfo>,
}

#[derive(Deserialize)]
struct InferRequest {
    model_id: String,
    /// Little-endian f32 bytes, standard base64 encoded (preferred compact wire format).
    #[serde(default)]
    obs_b64: Option<String>,
    /// Plain JSON float array fallback for debugging / curl.
    #[serde(default)]
    obs: Option<Vec<f32>>,
    /// Little-endian f32 bytes or raw 1-byte-per-action (0/1) base64 encoded.
    #[serde(default)]
    action_mask_b64: Option<String>,
    /// Plain JSON float array fallback.
    #[serde(default)]
    action_mask: Option<Vec<f32>>,
    /// Opaque encrypted recurrent state returned from the previous step.
    #[serde(default)]
    hidden_state_token: Option<String>,
    /// Optional number of top legal actions to include (capped at 5).
    #[serde(default)]
    top_k: Option<usize>,
}

#[derive(Serialize)]
struct InferResponse {
    model_id: String,
    action_id: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hidden_state_token: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    top_actions: Vec<TopAction>,
    inference_ms: f64,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

fn err_response(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(ErrorBody { error: msg.into() })).into_response()
}

fn decode_f32_b64(raw_b64: &str, label: &str) -> Result<Vec<f32>, String> {
    let bytes = BASE64_STD
        .decode(raw_b64)
        .map_err(|e| format!("invalid base64 for {label}: {e}"))?;
    if bytes.len() % 4 != 0 {
        return Err(format!(
            "{label} byte length {} is not a multiple of 4 (f32)",
            bytes.len()
        ));
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

fn decode_mask_b64(raw_b64: &str) -> Result<Vec<f32>, String> {
    let bytes = BASE64_STD
        .decode(raw_b64)
        .map_err(|e| format!("invalid base64 for action_mask_b64: {e}"))?;
    if bytes.len() == ACTION_SPACE_SIZE {
        // Compact u8 (0/1) mask format — 2,192 bytes instead of 8,768.
        return Ok(bytes
            .into_iter()
            .map(|b| if b > 0 { 1.0_f32 } else { 0.0_f32 })
            .collect());
    }
    if bytes.len() == ACTION_SPACE_SIZE * 4 {
        let mut out = Vec::with_capacity(ACTION_SPACE_SIZE);
        for chunk in bytes.chunks_exact(4) {
            out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        return Ok(out);
    }
    Err(format!(
        "action_mask_b64 byte length {} does not match {} (u8) or {} (f32)",
        bytes.len(),
        ACTION_SPACE_SIZE,
        ACTION_SPACE_SIZE * 4
    ))
}

fn extract_client_ip(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    if let Some(xff) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .and_then(|s| s.trim().parse::<IpAddr>().ok())
    {
        return xff;
    }
    peer.ip()
}

// ─── Route handlers ──────────────────────────────────────────────────────

async fn health_handler(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        models_loaded: state.store.len(),
        action_space_size: ACTION_SPACE_SIZE,
        action_schema_version: digimon_engine::action::space::SCHEMA_VERSION,
    })
}

async fn list_models_handler(State(state): State<Arc<AppState>>) -> Json<ModelsResponse> {
    Json(ModelsResponse {
        models: state.store.list(),
    })
}

async fn infer_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<InferRequest>,
) -> Response {
    if let Some(ref expected_key) = state.api_key {
        let provided = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        if provided != Some(expected_key.as_str()) {
            return err_response(StatusCode::UNAUTHORIZED, "missing or invalid API key");
        }
    }

    let ip = extract_client_ip(&headers, peer);
    {
        let mut limiter = state.rate_limiter.lock().unwrap();
        if !limiter.allow(ip) {
            return err_response(StatusCode::TOO_MANY_REQUESTS, "rate limit exceeded");
        }
    }

    let Some(model) = state.store.get(&req.model_id) else {
        return err_response(
            StatusCode::NOT_FOUND,
            format!("model '{}' not found", req.model_id),
        );
    };

    let obs = match (req.obs_b64.as_deref(), req.obs) {
        (Some(b64), _) => match decode_f32_b64(b64, "obs_b64") {
            Ok(v) => v,
            Err(e) => return err_response(StatusCode::BAD_REQUEST, e),
        },
        (None, Some(v)) => v,
        (None, None) => return err_response(StatusCode::BAD_REQUEST, "missing obs or obs_b64"),
    };

    let mask = match (req.action_mask_b64.as_deref(), req.action_mask) {
        (Some(b64), _) => match decode_mask_b64(b64) {
            Ok(v) => v,
            Err(e) => return err_response(StatusCode::BAD_REQUEST, e),
        },
        (None, Some(v)) => v,
        (None, None) => {
            return err_response(
                StatusCode::BAD_REQUEST,
                "missing action_mask or action_mask_b64",
            )
        }
    };

    let prev_hidden = if model.info.model_type.is_recurrent() {
        match req.hidden_state_token.as_deref() {
            Some(tok) if !tok.is_empty() => match state.seal.open(
                tok,
                &model.info.id,
                model.info.num_layers,
                model.info.hidden_size,
            ) {
                Ok(opened) => Some((opened.h, opened.c)),
                Err(e) => return err_response(StatusCode::BAD_REQUEST, e),
            },
            _ => None,
        }
    } else {
        None
    };

    let top_k = req.top_k.unwrap_or(0).min(5);
    let model_id = req.model_id.clone();
    let num_layers = model.info.num_layers;
    let hidden_size = model.info.hidden_size;
    let state_clone = Arc::clone(&state);

    let started = Instant::now();
    let result = tokio::task::spawn_blocking(move || {
        let model = state_clone
            .store
            .get(&model_id)
            .ok_or_else(|| "model disappeared".to_string())?;
        model.infer(&obs, &mask, prev_hidden, top_k)
    })
    .await;

    let infer_out = match result {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => {
            return err_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("inference worker failed: {e}"),
            )
        }
    };

    let hidden_state_token = match infer_out.next_hidden {
        Some((h_out, c_out)) => match state.seal.seal(
            &req.model_id,
            num_layers,
            hidden_size,
            &h_out,
            &c_out,
        ) {
            Ok(tok) => Some(tok),
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, e),
        },
        None => None,
    };

    let inference_ms = started.elapsed().as_secs_f64() * 1000.0;
    Json(InferResponse {
        model_id: req.model_id,
        action_id: infer_out.action_id,
        value: infer_out.value,
        hidden_state_token,
        top_actions: infer_out.top_actions,
        inference_ms,
    })
    .into_response()
}

fn build_cors_layer() -> CorsLayer {
    let raw = std::env::var("INFER_CORS_ORIGINS").unwrap_or_else(|_| "*".to_string());
    let base = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers(Any);
    if raw.trim() == "*" {
        return base.allow_origin(Any);
    }
    let origins: Vec<HeaderValue> = raw
        .split(',')
        .filter_map(|s| HeaderValue::from_str(s.trim()).ok())
        .collect();
    if origins.is_empty() {
        base.allow_origin(Any)
    } else {
        base.allow_origin(origins)
    }
}

#[tokio::main]
async fn main() {
    let bind_addr: SocketAddr = std::env::var("INFER_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
        .parse()
        .expect("INFER_BIND must be a valid host:port");
    let models_dir = PathBuf::from(
        std::env::var("INFER_MODELS_DIR").unwrap_or_else(|_| "models".to_string()),
    );
    let intra_threads: usize = std::env::var("INFER_ORT_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let rps: f64 = std::env::var("INFER_RATE_LIMIT_RPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20.0);
    let api_key = std::env::var("INFER_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let seal = match std::env::var("INFER_STATE_SECRET") {
        Ok(secret) if !secret.trim().is_empty() => StateSeal::from_secret(secret.as_bytes()),
        _ => {
            eprintln!(
                "[infer-server] INFER_STATE_SECRET not set; using ephemeral key (set INFER_STATE_SECRET for multi-replica deployments)"
            );
            StateSeal::random()
        }
    };

    let store = ModelStore::load_dir(&models_dir, intra_threads);
    eprintln!(
        "[infer-server] listening on http://{bind_addr} with {} loaded model(s) from '{}'",
        store.len(),
        models_dir.display()
    );

    let state = Arc::new(AppState {
        store,
        seal,
        api_key,
        rate_limiter: Mutex::new(RateLimiter::new(rps)),
    });

    let app = Router::new()
        .route("/health", get(health_handler))
        .route("/v1/models", get(list_models_handler))
        .route("/v1/infer", post(infer_handler))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(build_cors_layer())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .expect("failed to bind INFER_BIND");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .expect("server error");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn decode_f32_b64_roundtrips_little_endian() {
        let input = [0.0_f32, 1.5, -2.25, 42.0];
        let bytes: Vec<u8> = input.iter().flat_map(|v| v.to_le_bytes()).collect();
        let b64 = BASE64_STD.encode(bytes);
        let decoded = decode_f32_b64(&b64, "obs_b64").expect("decode");
        assert_eq!(decoded, input);
    }

    #[test]
    fn decode_mask_b64_accepts_compact_u8_format() {
        let mut raw = vec![0u8; ACTION_SPACE_SIZE];
        raw[0] = 1;
        raw[62] = 1;
        let b64 = BASE64_STD.encode(raw);
        let mask = decode_mask_b64(&b64).expect("decode u8 mask");
        assert_eq!(mask.len(), ACTION_SPACE_SIZE);
        assert_eq!(mask[0], 1.0);
        assert_eq!(mask[1], 0.0);
        assert_eq!(mask[62], 1.0);
    }

    #[test]
    fn rate_limiter_enforces_burst_cap() {
        let mut limiter = RateLimiter::new(5.0);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        for _ in 0..10 {
            assert!(limiter.allow(ip));
        }
        assert!(!limiter.allow(ip));
    }
}
