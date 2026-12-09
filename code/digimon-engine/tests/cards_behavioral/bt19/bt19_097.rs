use digimon_dsl::compiled::{CompiledClause, CompiledTiming};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase};
use digimon_engine::option_lifecycle::OptionFieldState;
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::TriggerSource;

const CARD_ID: &str = "BT19-097";

fn digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Purple];
    c.dp = Some(2000);
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card_with_level(id, name, 0);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Purple];
    c.play_cost = 3;
    c
}

struct MillOne;
impl CardEffect for MillOne {
    fn effects(&self, card: digimon_engine::card_source::CardHandle) -> Vec<Effect> {
        vec![Effect::on_play(card).process(|ctx| {
            ctx.trash_from_top(0, 1);
        }).build()]
    }
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-097 YAML loads")
        .add_card(digimon("IMPMON", "Impmon", 3))
        .add_card(digimon("OTHER", "Gabumon", 3))
        .add_card(tamer("AI-MAKO", "Ai & Mako"))
        .deck(0, &["OTHER", "OTHER", "OTHER", "OTHER"])
        .deck(1, &["OTHER"; 4])
        .memory(5)
}

#[test]
fn bt19_097_when_trashed_from_deck_places_in_battle_area_optionally() {
    let mut r = builder().deck(0, &["OTHER", CARD_ID]).start();
    r.skip_mulligan();
    r.register_effect("OTHER", std::sync::Arc::new(MillOne));
    let miller = r.place_on_field(0, "OTHER", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller));
    r.game.drain_effect_queue();

    // Optional prompt to place Bonds of True Love in battle area.
    assert!(r.pending_selection().is_some());
    r.accept_optional_trigger()
        .expect("accept placing Bonds of True Love in battle area");
    r.auto_resolve().expect("finish placement");

    let opt_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID)
        .expect("Bonds of True Love should be placed in battle area");
    assert!(matches!(
        r.game.option_field_state(PermanentHandle {
            player: 0,
            index: opt_idx as u8
        }),
        Some(OptionFieldState::Delay { .. })
    ));

    // Declining keeps it in trash.
    let mut r2 = builder().deck(0, &["OTHER", CARD_ID]).start();
    r2.skip_mulligan();
    r2.register_effect("OTHER", std::sync::Arc::new(MillOne));
    let miller2 = r2.place_on_field(0, "OTHER", Some(0));
    r2.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(miller2));
    r2.game.drain_effect_queue();
    r2.decline_prompt().expect("decline battle area placement");
    r2.auto_resolve().expect("finish decline");

    assert!(r2.game.players[0]
        .battle_area
        .iter()
        .all(|p| p.top_card().card_id(&r2.game.card_data) != CARD_ID));
    assert!(r2.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r2.game.card_data) == CARD_ID));
}

#[test]
fn bt19_097_main_trashes_top_two_and_places_as_delay_option() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);
    r.place_on_field(0, "AI-MAKO", Some(0));
    let deck_before = r.deck_size(0);

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid);
    r.auto_resolve().expect("finish Main option");

    assert_eq!(r.deck_size(0), deck_before - 2);
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == CARD_ID));
}

#[test]
fn bt19_097_start_of_turn_delay_plays_impmon_when_no_digimon() {
    let mut r = builder().hand(0, &[CARD_ID]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);
    r.set_turn(1);
    r.place_on_field(0, "AI-MAKO", Some(0));
    r.inject_trash(0, "IMPMON");
    r.inject_trash(0, "OTHER");

    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid);
    r.auto_resolve().expect("place Delay on turn 1");

    // Advance to next own turn so Delay fires at Start of Your Turn, with no Digimon on player 0's field.
    r.pass_turn();
    r.pass_turn();

    if matches!(
        r.pending_kind(),
        Some(digimon_engine::selection::SelectionKind::Replacement | digimon_engine::selection::SelectionKind::TriggerOrder)
    ) {
        r.accept_optional_trigger().expect("accept Delay trigger");
    }
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["IMPMON".to_string()]);
    r.choose_prompt_card("IMPMON", None)
        .expect("play Impmon from trash free");
    r.auto_resolve().expect("finish Delay");

    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "IMPMON"));
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == CARD_ID));
}

#[test]
fn bt19_097_has_security_placement_clause() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-097 compiles");
    assert!(compiled.effects.iter().any(|clause| matches!(
        clause,
        CompiledClause::Triggered(t) if t.when.contains(&CompiledTiming::OnSecurity)
    )));
}
