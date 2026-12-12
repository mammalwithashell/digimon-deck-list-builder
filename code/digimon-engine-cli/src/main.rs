//! `digimon-engine-cli` — interactive REPL, replay viewer, and (stubbed)
//! scenario runner for the Rust source-of-truth engine.
//!
//! Phase 5 of the `add-engine-debug-mcp` change. Sits directly on top of
//! `digimon_engine::live_game::LiveGame`; no Python at runtime.

use std::collections::HashMap;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use digimon_engine::card_data::CardData;
use digimon_engine::live_game::LiveGame;
use digimon_engine::view::Perspective;
use serde_json::Value;

mod admission;
mod dcgo_agent;
mod debug_repl;
mod replay_view;
mod selfplay;
mod prepare_beliefs;
mod winprob;

#[cfg(windows)]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Top-level CLI parser.
#[derive(Parser, Debug)]
#[command(
    name = "digimon-engine-cli",
    version,
    about = "Interactive debugger + replay viewer + scenario runner for the Rust Digimon TCG engine",
    long_about = None,
)]
struct Cli {
    /// Card-pool source. Default = `implemented` (cards registered in the
    /// engine's CardEffectRegistry, same filter pilot_training and the
    /// architect agents use). Use `all` to load every card in
    /// `data/cards.json`. Or pass a JSON path containing a card-id array.
    #[arg(long, global = true, default_value = "implemented")]
    pool: String,

    /// Optional override path for `cards.json`. Defaults to the engine's
    /// embedded `cards.json` location if it can be found in the current
    /// repo. For v1, this flag is REQUIRED — the CLI does not embed the
    /// full card database.
    #[arg(long, global = true)]
    cards_json: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Launch an interactive REPL backed by a fresh or recording-derived
    /// `LiveGame`. Reads one command per line from stdin.
    Debug {
        /// Construct from these two deck files (JSON arrays of card_ids).
        /// Optional — REPL also supports `new decks <path> <path>`.
        #[arg(long)]
        deck1: Option<PathBuf>,
        #[arg(long)]
        deck2: Option<PathBuf>,
        /// Seed for shuffling. Defaults to system entropy.
        #[arg(long)]
        seed: Option<u64>,
    },

    /// Load a `GameRecorder` recording and print a chosen view at a
    /// chosen step. Single-shot — no REPL.
    Replay {
        /// Path to the recording JSON.
        recording: PathBuf,
        /// Step to seek to (0 = initial post-mulligan state). Defaults to 0.
        #[arg(long, default_value_t = 0)]
        step: u32,
        /// Perspective: `god` (default), `player0`, or `player1`.
        #[arg(long, default_value = "god")]
        view: String,
        /// Which view to print: `state` (default), `hand`, `field`,
        /// `security`, `pending`, `queue`, `events`, `actions`.
        #[arg(long, default_value = "state")]
        show: String,
        /// Player whose zone the `hand`/`field`/`security`/`actions`
        /// view should target. Defaults to 0.
        #[arg(long, default_value_t = 0u8)]
        player: u8,
        /// Run replay in verify mode (compares replayed state to recorded
        /// values, prints divergences).
        #[arg(long)]
        verify: bool,
    },

    /// Replay a `GameRecorder` recording and evaluate every decision with
    /// a policy+value ONNX export (task-0.2 inline-value graph), emitting a
    /// per-decision value / played-prior sidecar JSON — the review-v0
    /// "win-probability bar" trace (add-determinized-search task 0.5).
    Winprob {
        /// Path to the recording JSON (native GameRecorder format).
        recording: PathBuf,
        /// Path to the policy+value .onnx (must have an inline `value` output).
        #[arg(long)]
        model: PathBuf,
        /// Output sidecar path. Defaults to `<recording stem>.winprob.json`.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Evaluation batch size.
        #[arg(long, default_value_t = 256)]
        batch: usize,
        /// Observation profile for the model's input tensors. Defaults to
        /// the profile recorded in the model's embedded training contract.
        #[arg(long)]
        tensor_profile: Option<String>,
    },

    /// Play one game in our engine with a model on both seats and save it as a native recording (the input of
    /// DCGO playback: `make_playback_plan.py` + `dcgo-agent --script`).
    SimRecord {
        #[arg(long)]
        model: PathBuf,
        /// JSON list of card ids (eggs included) for seat 0.
        #[arg(long)]
        deck0: PathBuf,
        #[arg(long)]
        deck1: PathBuf,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        tensor_profile: Option<String>,
        #[arg(long, default_value_t = 3000)]
        max_steps: u32,
    },

    /// Let a trained policy+value model play one seat inside the installed DCGO client (with the MelonLoader
    /// recorder mod): watch `--dir` for request files from the mod, replay the game so far, and answer with the
    /// model's action described in DCGO terms. See `dcgo_agent.rs` and docs/DCGO_MELONLOADER.md.
    DcgoAgent {
        /// Shared directory the mod writes `request-*.json` into.
        #[arg(long)]
        dir: PathBuf,
        /// Policy+value ONNX export (e.g. an EX13 campaign checkpoint).
        #[arg(long)]
        model: PathBuf,
        /// The mod's raw-log converter (code/dcgo-melon-recorder/convert_raw.py).
        #[arg(long)]
        converter: PathBuf,
        /// Python interpreter used to run the converter.
        #[arg(long, default_value = "python")]
        python: String,
        /// Observation profile; defaults to the model's embedded contract.
        #[arg(long)]
        tensor_profile: Option<String>,
        /// Play back a native recording instead of choosing with the model: answer each request with the action
        /// the seat took in that game (see `sim-record`). The model is still loaded but not consulted.
        #[arg(long)]
        script: Option<PathBuf>,
        /// Answer the requests currently in `--dir` and exit (for tests).
        #[arg(long)]
        once: bool,
    },

    /// Generate AlphaZero self-play training data: play search-driven
    /// games (determinized MCTS on both seats) and write `(obs, π, z)`
    /// shards + a manifest (add-determinized-search task 3.1).
    PrepareBeliefPrior {
        #[arg(long)] decks: PathBuf,
        #[arg(long)] out: PathBuf,
        #[arg(long, default_value="standard")] format_id: String,
        #[arg(long)] provenance: String,
    },
    Selfplay {
        #[arg(long)] policy_only: bool,
        #[arg(long, default_value="open_decklist", value_parser=["open_decklist","closed_decklist"])]
        information_regime: String,
        #[arg(long)]
        belief_prior: Option<PathBuf>,
        /// Path to the policy+value .onnx export (task-0.2, inline `value`
        /// output). Mutually exclusive with --uniform.
        #[arg(long)]
        model: Option<PathBuf>,
        /// Frozen weighted historical-opponent manifest. Requires --model.
        #[arg(long)]
        opponent_pool: Option<PathBuf>,
        /// Use the uniform stub evaluator (cold start / smoke runs).
        #[arg(long)]
        uniform: bool,
        /// Deck-pool JSON: `[[card_ids...], ...]` or
        /// `[{"name":..., "cards":[...]}, ...]`. Pair sampled per game.
        #[arg(long)]
        decks: PathBuf,
        /// Games to play.
        #[arg(long, default_value_t = 16)]
        games: u32,
        /// Global first game ID; preserves serial seeds and deck sampling.
        #[arg(long, default_value_t = 0)]
        game_start: u32,
        /// TOTAL simulations per decision (PIMC divides them across worlds).
        #[arg(long, default_value_t = 160)]
        sims: u32,
        /// Sampled worlds K (PIMC only).
        #[arg(long, default_value_t = 4)]
        worlds: u32,
        /// Maximum independent PIMC worlds per neural-evaluation batch.
        /// One retains the serial reference. IS-MCTS remains serial.
        #[arg(long, default_value_t = 4)]
        eval_batch_size: usize,
        /// Determinization mode: `pimc` (default) or `ismcts`.
        #[arg(long, default_value = "pimc")]
        mode: String,
        /// Master seed (deck sampling, shuffles, temperature, search).
        #[arg(long, default_value_t = 0)]
        seed: u64,
        /// Output directory for shards + manifest.json.
        #[arg(long)]
        out: PathBuf,
        /// τ=1 visit-sampling for this many non-forced decisions per game,
        /// argmax after.
        #[arg(long, default_value_t = 16)]
        temperature_decisions: u32,
        /// Hard per-game decision cap; truncated games score z=0.
        #[arg(long, default_value_t = 600)]
        decision_cap: u32,
        /// Rows per shard flush (checked on game boundaries).
        #[arg(long, default_value_t = 4096)]
        shard_rows: usize,
        /// Phase budget: TOTAL simulations for roots that are not an
        /// unconstrained Main-phase decision (pending selections, mulligan,
        /// breeding, block/counter/alliance windows). Omit to search every
        /// root with --sims.
        #[arg(long)]
        reduced_sims: Option<u32>,
        /// Playout-cap randomization: probability that a non-forced
        /// decision receives the full search and becomes a policy target.
        /// Below 1.0 the other decisions get a cheap noise-free
        /// --cheap-sims search recorded with policy_weight 0.
        #[arg(long, default_value_t = 1.0)]
        full_search_fraction: f32,
        /// TOTAL simulations for the cheap searches when
        /// --full-search-fraction < 1.
        #[arg(long, default_value_t = 64)]
        cheap_sims: u32,
        /// Emit value-only rows (`policy_weight = 0.0`, `forced_selection = 1`)
        /// at choiceless (`legal.len() == 1`) `PendingSelection` decisions.
        #[arg(long)]
        include_forced_selection_value: bool,
        /// Always run full search (with root noise and policy_weight = 1.0) on
        /// strategic binary decisions: Mulligan and genuine Breeding promote-vs-stay.
        #[arg(long)]
        full_search_strategic_phases: bool,
        /// Root Dirichlet noise weight for every searched decision (both
        /// seats). Omit for the search default; 0 for evaluation games.
        #[arg(long)]
        root_noise_epsilon: Option<f32>,
        /// Interior non-combat pending-selection macro-substeps per expansion
        /// (0 = single-decision expansion, unchanged).
        #[arg(long, default_value_t = 0)]
        macro_substeps: u32,
        /// Minimum top prior probability required to bundle an interior
        /// pending-selection macro-substep (0.0 = unconditional).
        #[arg(long, default_value_t = 0.0)]
        macro_substep_min_prior: f32,
        /// Observation profile override. Defaults to the model's
        /// embedded training contract.
        #[arg(long)]
        tensor_profile: Option<String>,
    },

    /// Print the card pool as a sorted JSON array of card IDs and exit.
    /// With the default `--pool implemented`, this is the set of cards the
    /// engine has a registered `CardEffect` for, intersected with
    /// `cards.json` (so test fixtures and token IDs are excluded).
    /// `tools/build_tested_cards.py` consumes this to regenerate the
    /// deck-builder allowlist snapshot.
    Pool,

    /// Run a YAML scenario file (or a directory of them). v1 deliberately
    /// stubs this — the Python `ScenarioRunner` shape is rich enough that
    /// porting it is out of v1 scope; the stub exits with a clear message
    /// and a non-zero code so CI surfaces it.
    Scenario {
        /// Path to a single scenario YAML file or a directory.
        path: PathBuf,
        /// Glob pattern for batch mode. Default matches all YAML.
        #[arg(long, default_value = "*.yaml")]
        pattern: String,
    },
}

fn main() -> ExitCode {
    // Run the real work on a worker thread with a large stack. Building the
    // engine's `CardEffectRegistry` (via `LiveGame::default_pool()`, reached
    // by `Pool` and the game-constructing subcommands) recurses deeply enough
    // to overflow the OS-default main-thread stack on Windows (~1 MB),
    // aborting with STATUS_STACK_OVERFLOW. `RUST_MIN_STACK` only governs
    // spawned threads, not `main`, so the fix is to spawn one explicitly.
    let stack_size = std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(256 * 1024 * 1024);
    std::thread::Builder::new()
        .stack_size(stack_size)
        .spawn(run)
        .expect("failed to spawn worker thread")
        .join()
        .expect("worker thread panicked")
}

fn run() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Command::Debug { deck1, deck2, seed } => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            debug_repl::run(deck1, deck2, seed, card_data)
        }
        Command::Replay {
            recording,
            step,
            view,
            show,
            player,
            verify,
        } => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            replay_view::run(recording, step, &view, &show, player, verify, card_data)
        }
        Command::Winprob {
            recording,
            model,
            out,
            batch,
            tensor_profile,
        } => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            winprob::run(recording, model, out, batch, tensor_profile, card_data)
        }
        Command::DcgoAgent { dir, model, converter, python, tensor_profile, once, script } => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            dcgo_agent::run(dir, model, converter, python, tensor_profile, once, script, card_data)
        }
        Command::SimRecord { model, deck0, deck1, seed, out, tensor_profile, max_steps } => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            dcgo_agent::sim_record(model, deck0, deck1, seed, out, tensor_profile, max_steps, card_data)
        }
        Command::PrepareBeliefPrior {decks,out,format_id,provenance} => {
            let data = match load_card_data(&cli.cards_json,&cli.pool) { Ok(data)=>data,Err(e)=>{eprintln!("{e}");return ExitCode::from(2)}};
            let path=cli.cards_json.clone().or_else(default_cards_json_path).expect("card database resolved");
            prepare_beliefs::run(decks,out,format_id,provenance,data,path.parent().unwrap().to_path_buf())
        },
        Command::Selfplay {
            policy_only, information_regime, belief_prior,
            model,
            opponent_pool,
            uniform,
            decks,
            games,
            game_start,
            sims,
            worlds,
            eval_batch_size,
            mode,
            seed,
            out,
            temperature_decisions,
            decision_cap,
            shard_rows,
            reduced_sims,
            full_search_fraction,
            cheap_sims,
            include_forced_selection_value,
            full_search_strategic_phases,
            root_noise_epsilon,
            macro_substeps,
            macro_substep_min_prior,
            tensor_profile,
        } => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            selfplay::run(
                policy_only, information_regime, belief_prior,
                model,
                opponent_pool,
                uniform,
                decks,
                games,
                game_start,
                sims,
                worlds,
                eval_batch_size,
                mode,
                seed,
                out,
                temperature_decisions,
                decision_cap,
                shard_rows,
                reduced_sims,
                full_search_fraction,
                cheap_sims,
                include_forced_selection_value,
                full_search_strategic_phases,
                root_noise_epsilon,
                macro_substeps,
                macro_substep_min_prior,
                tensor_profile,
                card_data,
                cli.cards_json
                    .clone()
                    .or_else(default_cards_json_path)
                    .expect("card data path resolved above")
                    .parent()
                    .expect("card data parent directory")
                    .to_path_buf(),
            )
        }
        Command::Pool => {
            let card_data = match load_card_data(&cli.cards_json, &cli.pool) {
                Ok(cd) => cd,
                Err(e) => {
                    eprintln!("error loading card data: {}", e);
                    return ExitCode::from(2);
                }
            };
            let mut ids: Vec<&String> = card_data.keys().collect();
            ids.sort();
            match serde_json::to_string_pretty(&ids) {
                Ok(json) => {
                    println!("{}", json);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error serializing pool: {}", e);
                    ExitCode::from(2)
                }
            }
        }
        Command::Scenario { path, pattern } => {
            let _ = (path, pattern);
            eprintln!(
                "scenario subcommand is not yet implemented in v1. \
                 The Python ScenarioRunner shape (deck1_archetype, fuzzy `find:` \
                 actions, archetype-derived setup) is out of scope for v1. \
                 Track in the next change after `add-engine-debug-mcp` lands."
            );
            ExitCode::from(64) // EX_USAGE
        }
    }
}

/// Load the `CardData` map from disk, filtered by the pool spec.
///
/// Pool spec semantics:
/// - `implemented` — intersect with `LiveGame::default_pool()`. Default.
/// - `all` — no filter.
/// - any other string — treated as a path to a JSON file containing a
///   `[card_id, ...]` array; intersect with that set.
fn load_card_data(
    cards_json: &Option<PathBuf>,
    pool_spec: &str,
) -> Result<HashMap<String, CardData>, String> {
    let path = cards_json
        .clone()
        .or_else(default_cards_json_path)
        .ok_or_else(|| {
            "no --cards-json path provided and no default cards.json found in current dir or repo root"
                .to_string()
        })?;
    let bytes = std::fs::read(&path).map_err(|e| format!("reading {}: {}", path.display(), e))?;
    let text =
        std::str::from_utf8(&bytes).map_err(|e| format!("cards.json is not valid UTF-8: {}", e))?;
    let all = CardData::load_from_str(text).map_err(|e| format!("parsing cards.json: {}", e))?;

    match pool_spec {
        "all" => Ok(all),
        "implemented" => {
            let pool = LiveGame::default_pool();
            Ok(all
                .into_iter()
                .filter(|(id, _)| pool.contains(id))
                .collect())
        }
        other => {
            // Treat `other` as a path to a JSON array of card_ids.
            let p = PathBuf::from(other);
            let pool_bytes = std::fs::read(&p)
                .map_err(|e| format!("reading pool file {}: {}", p.display(), e))?;
            let pool: Vec<String> = serde_json::from_slice(&pool_bytes)
                .map_err(|e| format!("parsing pool file as [card_id...]: {}", e))?;
            let pool: HashSet<String> = pool.into_iter().collect();
            Ok(all
                .into_iter()
                .filter(|(id, _)| pool.contains(id))
                .collect())
        }
    }
}

/// Walk up from CWD looking for a `data/cards.json`. Returns `None` if
/// none found.
fn default_cards_json_path() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    for _ in 0..6 {
        let candidate = dir.join("data").join("cards.json");
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// Parse a perspective string (`god` / `player0` / `player1`) into the
/// engine enum. Falls back to `God` on unknown input.
pub(crate) fn parse_perspective(s: &str) -> Perspective {
    match s {
        "player0" | "p0" | "0" => Perspective::Player(0),
        "player1" | "p1" | "1" => Perspective::Player(1),
        _ => Perspective::God,
    }
}

/// Helper used by both subcommands and tests — load a deck file (a JSON
/// `[card_id, ...]` array).
pub(crate) fn load_deck(path: &std::path::Path) -> Result<Vec<String>, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("reading deck {}: {}", path.display(), e))?;
    serde_json::from_slice::<Vec<String>>(&bytes)
        .map_err(|e| format!("parsing deck {}: {}", path.display(), e))
}

/// Pretty-print a `serde_json::Value` to stdout with 2-space indent.
pub(crate) fn print_json(v: &Value) {
    let pretty = serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string());
    println!("{}", pretty);
}

/// Read one line from `reader`, returning `None` on EOF. Trims the
/// trailing newline. Used by the REPL.
pub(crate) fn read_line<R: BufRead>(reader: &mut R) -> Option<String> {
    let mut buf = String::new();
    match reader.read_line(&mut buf) {
        Ok(0) => None,
        Ok(_) => Some(buf.trim_end_matches(['\n', '\r']).to_string()),
        Err(_) => None,
    }
}

/// Read an entire file or stdin (`-`) into a JSON value.
pub(crate) fn read_json_path(path: &std::path::Path) -> Result<Value, String> {
    let bytes = if path.as_os_str() == "-" {
        let mut v = Vec::new();
        std::io::stdin()
            .read_to_end(&mut v)
            .map_err(|e| format!("reading stdin: {}", e))?;
        v
    } else {
        std::fs::read(path).map_err(|e| format!("reading {}: {}", path.display(), e))?
    };
    serde_json::from_slice(&bytes).map_err(|e| format!("parsing JSON: {}", e))
}

/// Tiny io-flush helper used by the REPL prompt.
pub(crate) fn flush_stdout() {
    let _ = std::io::stdout().flush();
}

/// Shared reader factory — separated so tests can pipe scripted input.
pub(crate) fn stdin_reader() -> BufReader<std::io::Stdin> {
    BufReader::new(std::io::stdin())
}
