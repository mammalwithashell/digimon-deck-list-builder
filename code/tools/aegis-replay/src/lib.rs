//! `aegis-replay` — replay Aegis `.aegis-replay` (gzipped JSON v1/v2) recordings
//! through `digimon-engine` and report action/memory/winner parity.

pub mod format;
pub mod replay;

pub use format::{
    load_aegis_file, parse_aegis_bytes, reconstruct_initial_zones, AegisDeck, AegisFrame,
    AegisRecording, InitialZones, PlayerInitialZones,
};
pub use replay::{
    replay_aegis_recording, AegisReplayConfig, AegisReplayFail, AegisReplayOutcome,
    AegisReplayReport,
};
