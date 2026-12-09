use digimon_engine::action::space::encode_attack;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-016";

fn digimon(id: &str, name: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.dp = Some(4000);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Blue];
    c.play_cost = 3;
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-016 YAML loads")
        .add_card(digimon("BF-DIGI", "Greymon", 4, &["Dinosaur", "Blue Flare"]))
        .add_card(digimon("OTHER-DIGI", "Gabumon", 3, &["Reptile"]))
        .add_card(tamer("KIRIHA", "Kiriha Aonuma"))
        .deck(0, &["OTHER-DIGI"; 6])
        .deck(1, &["OTHER-DIGI"; 6])
        .memory(5)
}

fn choose_own_tamer(runner: &mut DebugRunner, tamer_handle: PermanentHandle) {
    let v = runner.pending_selection_view().expect("tamer selection");
    let action = encode_attack(0, tamer_handle.index as u16);
    assert!(
        v.valid_action_ids.contains(&action),
        "expected tamer action {action}, got {:?}",
        v.valid_action_ids
    );
    runner.execute_action(0, action).expect("pick tamer");
}

#[test]
fn bt19_016_on_play_places_blue_flare_digimon_under_tamer_and_draws_one() {
    let mut r = builder().hand(0, &["BF-DIGI", "OTHER-DIGI"]).start();
    r.skip_mulligan();
    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    let gaoss = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(gaoss));
    r.game.drain_effect_queue();

    if r.pending_selection().is_some() && r.prompt_card_candidates().is_empty() {
        r.accept_optional_trigger().expect("accept optional on play");
    }

    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["BF-DIGI".to_string()]);
    r.choose_prompt_card("BF-DIGI", None)
        .expect("select Blue Flare Digimon");
    choose_own_tamer(&mut r, kiriha);
    r.auto_resolve().expect("finish draw");

    assert_eq!(r.game.players[0].battle_area[kiriha.index as usize].card_sources.len(), 2);
    assert_eq!(r.deck_size(0), deck_before - 1);
}

#[test]
fn bt19_016_on_play_decline_neither_places_nor_draws() {
    let mut r = builder().hand(0, &["BF-DIGI"]).start();
    r.skip_mulligan();
    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    let gaoss = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(gaoss));
    r.game.drain_effect_queue();
    r.decline_prompt().expect("decline placing card");
    r.auto_resolve().expect("drain after decline");

    assert_eq!(r.game.players[0].battle_area[kiriha.index as usize].card_sources.len(), 1);
    assert_eq!(r.deck_size(0), deck_before);
}

#[test]
fn bt19_016_on_deletion_triggers_and_requires_tamer() {
    let mut r = builder().hand(0, &["BF-DIGI"]).start();
    r.skip_mulligan();
    let gaoss = r.place_on_field(0, CARD_ID, Some(0));
    let deck_before = r.deck_size(0);

    r.game
        .delete_permanent_with_cause(gaoss, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection_view().is_none(),
        "no prompt without a Tamer on field"
    );
    assert_eq!(r.deck_size(0), deck_before);

    let kiriha = r.place_on_field(0, "KIRIHA", Some(0));
    let gaoss2 = r.place_on_field(0, CARD_ID, Some(0));
    r.game
        .delete_permanent_with_cause(gaoss2, ReplacementCause::OpponentEffect);
    if r.pending_selection().is_some() && r.prompt_card_candidates().is_empty() {
        r.accept_optional_trigger().expect("accept on deletion");
    }
    r.choose_prompt_card("BF-DIGI", None)
        .expect("choose Blue Flare card on deletion");
    choose_own_tamer(&mut r, kiriha);
    r.auto_resolve().expect("finish on deletion draw");

    assert_eq!(r.game.players[0].battle_area[kiriha.index as usize].card_sources.len(), 2);
    assert_eq!(r.deck_size(0), deck_before - 1);
}
