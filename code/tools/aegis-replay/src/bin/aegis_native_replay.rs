//! `aegis-replay` CLI — replay one or many `.aegis-replay` recordings through
//! `digimon-engine` and emit a JSON parity report.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use digimon_engine::card_data::CardData;
use digimon_engine::cards::build_registry_cached;

use aegis_replay::format::{load_aegis_file, peek_aegis_decks, AegisDeck};
use aegis_replay::replay::{
    replay_aegis_recording, AegisGameEntry, AegisReplayConfig, AegisReplayOutcome,
    AegisReplayReport,
};

#[derive(Parser, Debug)]
#[command(about = "Replay Aegis (.aegis-replay) recordings through digimon-engine and report parity.")]
struct Args {
    /// Input recording: a single .aegis-replay file or a directory of .aegis-replay files.
    #[arg(short, long)]
    input: PathBuf,

    /// Path to data/cards.json (auto-discovered upward if omitted).
    #[arg(long)]
    cards_json: Option<PathBuf>,

    /// Output JSON report path (stdout if omitted).
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Only replay games where 100% of both decks are implemented in the Rust engine.
    #[arg(long, default_value_t = false)]
    only_implemented: bool,

    /// Disable memory parity assertions (legality + winner only).
    #[arg(long, default_value_t = false)]
    no_memory_check: bool,

    /// Verbose per-step trace to stderr.
    #[arg(long, default_value_t = false)]
    verbose: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let stack_size = std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(256 * 1024 * 1024);
    std::thread::Builder::new()
        .stack_size(stack_size)
        .spawn(move || run(args))
        .expect("failed to spawn worker thread")
        .join()
        .expect("worker thread panicked")
}

fn find_cards_json(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    let mut cur = std::env::current_dir().map_err(|e| e.to_string())?;
    loop {
        let cand = cur.join("data").join("cards.json");
        if cand.exists() {
            return Ok(cand);
        }
        if !cur.pop() {
            return Err("could not locate data/cards.json".to_string());
        }
    }
}

fn collect_paths(input: &Path) -> Result<Vec<PathBuf>, String> {
    if input.is_file() {
        return Ok(vec![input.to_path_buf()]);
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(input).map_err(|e| format!("read_dir {}: {}", input.display(), e))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e == "aegis-replay" || e == "json")
        {
            out.push(p);
        }
    }
    out.sort();
    Ok(out)
}

fn missing_implemented_cards(decks: &[Option<AegisDeck>], implemented: &HashSet<String>) -> Vec<String> {
    let mut missing: HashSet<String> = HashSet::new();
    for dk in decks.iter().flatten() {
        for cid in dk.main_deck.iter().chain(dk.egg_deck.iter()) {
            if !implemented.contains(cid) {
                missing.insert(cid.clone());
            }
        }
    }
    let mut v: Vec<String> = missing.into_iter().collect();
    v.sort();
    v
}

fn run(args: Args) -> ExitCode {
    let cards_path = match find_cards_json(args.cards_json.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::from(2);
        }
    };
    let card_data = match CardData::load_from_file(&cards_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("error loading cards.json: {}", e);
            return ExitCode::from(2);
        }
    };
    let paths = match collect_paths(&args.input) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {}", e);
            return ExitCode::from(2);
        }
    };
    if paths.is_empty() {
        eprintln!("error: no .aegis-replay files found under {}", args.input.display());
        return ExitCode::from(2);
    }

    let implemented: HashSet<String> = build_registry_cached()
        .registered_card_ids()
        .into_iter()
        .collect();

    let cfg = AegisReplayConfig {
        verbose: args.verbose,
        check_memory: !args.no_memory_check,
        ..Default::default()
    };

    let mut report = AegisReplayReport {
        total: 0,
        pass: 0,
        fail: 0,
        skipped: 0,
        by_kind: BTreeMap::new(),
        by_card: BTreeMap::new(),
        games: Vec::new(),
    };

    eprintln!("Replaying {} Aegis recording(s)...", paths.len());
    for p in &paths {
        let fname = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string();
        let (game_id, missing, deck_names, outcome) = if args.only_implemented {
            let (gid, decks) = match peek_aegis_decks(p) {
                Ok(pair) => pair,
                Err(e) => {
                    eprintln!("  warn: skipping {}: {}", fname, e);
                    continue;
                }
            };
            let missing = missing_implemented_cards(&decks, &implemented);
            let deck_names: Vec<String> = decks
                .iter()
                .map(|d| {
                    d.as_ref()
                        .map(|x| x.deck_name.clone())
                        .unwrap_or_else(|| "<missing>".to_string())
                })
                .collect();
            if !missing.is_empty() {
                (
                    gid,
                    missing.clone(),
                    deck_names,
                    AegisReplayOutcome::Skipped {
                        reason: format!("{} unimplemented card(s): {:?}", missing.len(), missing),
                    },
                )
            } else {
                let rec = match load_aegis_file(p) {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("  warn: skipping {}: {}", fname, e);
                        continue;
                    }
                };
                let outcome = replay_aegis_recording(&rec, &card_data, &cfg);
                (rec.id, missing, deck_names, outcome)
            }
        } else {
            let rec = match load_aegis_file(p) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("  warn: skipping {}: {}", fname, e);
                    continue;
                }
            };
            let missing = missing_implemented_cards(&rec.decks, &implemented);
            let deck_names: Vec<String> = rec
                .decks
                .iter()
                .map(|d| {
                    d.as_ref()
                        .map(|x| x.deck_name.clone())
                        .unwrap_or_else(|| "<missing>".to_string())
                })
                .collect();
            let outcome = replay_aegis_recording(&rec, &card_data, &cfg);
            (rec.id, missing, deck_names, outcome)
        };

        report.total += 1;
        match &outcome {
            AegisReplayOutcome::Pass {
                steps_consumed,
                turns,
                winner,
            } => {
                report.pass += 1;
                if args.verbose {
                    eprintln!(
                        "  {} -> PASS ({} steps, {} turns, winner={:?})",
                        fname, steps_consumed, turns, winner
                    );
                }
            }
            AegisReplayOutcome::Skipped { reason } => {
                report.skipped += 1;
                if args.verbose {
                    eprintln!("  {} -> SKIP ({})", fname, reason);
                }
            }
            AegisReplayOutcome::Fail(f) => {
                report.fail += 1;
                *report.by_kind.entry(f.kind.clone()).or_insert(0) += 1;
                if let Some(ref c) = f.card {
                    *report.by_card.entry(c.clone()).or_insert(0) += 1;
                }
                if args.verbose {
                    eprintln!(
                        "  {} -> FAIL [{} @ step {} f={} t={} P{} {:?} card={:?}]: {}",
                        fname, f.kind, f.step, f.frame, f.turn, f.actor, f.phase, f.card, f.detail
                    );
                }
            }
        }

        report.games.push(AegisGameEntry {
            file: fname,
            game_id,
            decks: deck_names,
            missing_yaml: missing,
            outcome,
        });
    }

    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    match args.output {
        Some(ref out) => {
            if let Err(e) = fs::write(out, &json) {
                eprintln!("error writing {}: {}", out.display(), e);
                return ExitCode::from(2);
            }
            eprintln!("Wrote {} bytes to {}", json.len(), out.display());
        }
        None => println!("{}", json),
    }

    eprintln!(
        "\nDone. {} pass, {} fail, {} skipped (of {}).",
        report.pass, report.fail, report.skipped, report.total
    );

    if report.fail > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
