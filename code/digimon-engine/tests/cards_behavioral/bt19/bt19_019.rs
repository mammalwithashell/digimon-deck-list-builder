use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-019";

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 4;
    c
}

fn digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(6000);
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-019 YAML loads")
        .add_card(tamer("YAO", "Yao Qinglan"))
        .add_card(tamer("OTHER-TAMER", "Davis Motomiya"))
        .add_card(digimon("TOP-LV5", "MarineBullmon", 5))
        .deck(0, &["TOP-LV5"; 6])
        .deck(1, &["TOP-LV5"; 6])
        .memory(3)
}

#[test]
fn bt19_019_has_rule_trait_aquatic() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-019 compiled");
    assert!(compiled.traits.iter().any(|t| t == "Mollusk"));
    assert!(compiled.traits.iter().any(|t| t == "LIBERATOR"));
    assert!(compiled.traits.iter().any(|t| t == "Aquatic"));
}

#[test]
fn bt19_019_when_digivolving_plays_yao_with_one_or_fewer_tamers() {
    let mut r = builder().hand(0, &["YAO", "OTHER-TAMER"]).start();
    r.skip_mulligan();
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    let shellmon = r.place_on_field(0, CARD_ID, Some(0));
    let mem_before = r.memory();

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(shellmon),
    );
    r.game.drain_effect_queue();
    if r.pending_selection().is_some() && r.prompt_card_candidates().is_empty() {
        r.accept_optional_trigger().expect("accept optional WD");
    }

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["YAO".to_string()]);
    r.choose_prompt_card("YAO", None).expect("play Yao free");
    r.auto_resolve().expect("finish WD");

    assert_eq!(r.memory(), mem_before);
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "YAO"));
}

#[test]
fn bt19_019_when_digivolving_blocked_with_two_tamers() {
    let mut r = builder().hand(0, &["YAO"]).start();
    r.skip_mulligan();
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    r.place_on_field(0, "OTHER-TAMER", Some(0));
    let shellmon = r.place_on_field(0, CARD_ID, Some(0));

    r.game.enqueue_triggered(
        EffectTiming::WhenDigivolving,
        TriggerSource::Permanent(shellmon),
    );
    r.game.drain_effect_queue();

    assert!(r.pending_selection_view().is_none());
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "YAO"));
}

#[test]
fn bt19_019_inherited_end_of_attack_gains_one_memory_once_per_turn() {
    let mut r = builder().start();
    r.skip_mulligan();
    let carrier = r.place_stack(0, &[CARD_ID, "TOP-LV5"]);
    let mem_before = r.memory();

    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(carrier));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);

    // Second EndOfAttack in same turn should NOT gain memory again (OPT).
    r.game
        .enqueue_triggered(EffectTiming::EndOfAttack, TriggerSource::Permanent(carrier));
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), mem_before + 1);
}
