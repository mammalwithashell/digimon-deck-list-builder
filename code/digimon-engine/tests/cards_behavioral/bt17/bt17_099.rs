//! BT17-099 Awakening of the Sun — Option, Yellow, Cost 3.
//! [Main] You may play 1 [Marcus Damon] or [Rhythm] from your hand or trash
//! without paying the cost. Then, place this card in the battle area.
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

fn marcus() -> CardData {
    let mut c = make_test_card("MARCUS", "Marcus Damon");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Yellow];
    c.play_cost = 4;
    c
}

fn yellow_agumon() -> CardData {
    let mut c = make_test_card_with_level("YAGU", "Agumon", 3);
    c.colors = vec![CardColor::Yellow];
    c.dp = Some(2000);
    c
}

#[test]
fn bt17_099_main_plays_marcus_and_places_as_delay() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT17-099")
        .expect("BT17-099 in DSL pack")
        .add_card(marcus())
        .add_card(yellow_agumon())
        .hand(0, &["BT17-099", "MARCUS"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.place_on_field(0, "YAGU", Some(0));
    r.game.current_phase = GamePhase::Main;
    let opt_idx = r.game.players[0]
        .hand
        .iter()
        .position(|c| c.card_id(&r.game.card_data) == "BT17-099")
        .unwrap();
    r.game.play_option_from_hand(0, opt_idx);
    r.game.drain_effect_queue();
    if let Some(p) = r.pending_selection() {
        let pick = p.valid_action_ids[0];
        r.game.decode_action(pick, 0);
        r.game.drain_effect_queue();
    }
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "MARCUS"),
        "BT17-099 [Main] must play Marcus Damon free"
    );
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "BT17-099"),
        "BT17-099 [Main] must place itself in the battle area"
    );
}
