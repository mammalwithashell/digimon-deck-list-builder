use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;

use clap::Parser;
use digimon_engine::card_data::CardData;

use aegis_replay::encoder::convert_trace;
use aegis_replay::trace::parse_trace;

#[derive(Debug, Parser)]
#[command(
    name = "aegis-replay",
    about = "Convert normalized Aegis Digimon TCG replay traces into canonical RecordingV1 JSONL"
)]
struct Args {
    /// Path to our canonical data/cards.json catalog.
    #[arg(long, default_value = "data/cards.json")]
    cards: PathBuf,

    /// Input AegisNormalizedTrace v1 JSONL file.
    #[arg(long)]
    input: PathBuf,

    /// Output RecordingV1 JSONL file (compatible with dcgo-replay).
    #[arg(long)]
    output: PathBuf,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    // Run on a worker thread with an explicit large stack, matching dcgo-replay.
    // Constructing the engine's CardEffectRegistry overflows Windows' 1 MB
    // main-thread stack in debug builds.
    let stack_size = std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(256 * 1024 * 1024);
    let handle = std::thread::Builder::new()
        .stack_size(stack_size)
        .spawn(move || run(args))
        .expect("failed to spawn worker thread");
    match handle.join() {
        Ok(res) => res.map_err(|e| -> Box<dyn std::error::Error> { e.into() }),
        Err(_) => Err("worker thread panicked".into()),
    }
}

fn run(args: Args) -> Result<(), String> {
    let card_db = CardData::load_from_file(&args.cards)
        .map_err(|e| format!("failed to load cards from {}: {e}", args.cards.display()))?;

    let input_file = File::open(&args.input).map_err(|e| e.to_string())?;
    let trace = parse_trace(BufReader::new(input_file)).map_err(|e| e.to_string())?;
    let result = convert_trace(&trace, &card_db)?;

    let out_file = File::create(&args.output).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(out_file);
    for row in &result.rows {
        serde_json::to_writer(&mut writer, row).map_err(|e| e.to_string())?;
        writeln!(writer).map_err(|e| e.to_string())?;
    }
    writer.flush().map_err(|e| e.to_string())?;

    eprintln!(
        "Converted {} -> {} ({} actions encoded, {} plan steps expanded, {} encoder failures)",
        args.input.display(),
        args.output.display(),
        result.encoded_actions,
        result.expanded_plan_steps,
        result.encoder_failures,
    );
    Ok(())
}
