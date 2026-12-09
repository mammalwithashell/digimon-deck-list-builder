//! `aegis-replay` — Aegis normalized trace converter (`encoder`, `trace`) and
//! direct `.aegis-replay` (gzipped JSON v1/v2) parity runner (`format`, `replay`).

pub mod encoder;
pub mod format;
pub mod replay;
pub mod trace;

pub use format::{
    load_aegis_file, parse_aegis_bytes, reconstruct_initial_zones, AegisDeck, AegisFrame,
    AegisRecording, InitialZones, PlayerInitialZones,
};
pub use replay::{
    replay_aegis_recording, AegisReplayConfig, AegisReplayFail, AegisReplayOutcome,
    AegisReplayReport,
};
