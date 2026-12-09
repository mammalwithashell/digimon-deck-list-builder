//! BT11-107 Hades Force — Option, Red/Black, Cost 7.
//! Cost -2 when you have a Digimon with [X Antibody] in its digivolution cards.
//! [Main] Choose any number of opponent's Digimon/Tamers whose combined play
//!   costs <= play cost of 1 of your [Greymon]-named Digimon and delete them.
//!   Then 1 of your [Greymon]-named Digimon may attack a player.
//! [Security] Delete 1 opponent Digimon with the highest play cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, color: CardColor, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c
}

fn x_antibody() -> CardData {
    let mut c = make_test_card("X-AB", "X Antibody");
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::White];
    c.level = None;
    c.dp = None;
    c
}

fn opp_tamer(id: &str, cost: u16) -> CardData {
    let mut c = make_test_card(id, "Opp Tamer");
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Blue];
    c.play_cost = cost;
    c.level = None;
    c.dp = None;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-107")
        .expect("BT11-107 YAML loads")
        .add_card(digi("BWG", "BlackWarGreymon", 6, CardColor::Black, 12, 12000))
        .add_card(digi("RED-ALLY", "Agumon", 3, CardColor::Red, 3, 2000))
        .add_card(digi("OPP-3", "Opp3", 3, CardColor::Blue, 3, 2000))
        .add_card(digi("OPP-8", "Opp8", 5, CardColor::Blue, 8, 8000))
        .add_card(digi("OPP-13", "Opp13", 6, CardColor::Blue, 13, 13000))
        .add_card(opp_tamer("OPP-T4", 4))
        .add_card(x_antibody())
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(1, &["PAD", "PAD"])
        .memory(10)
}

#[test]
fn bt11_107_cost_reduced_by_2_with_x_antibody_source_and_deletes_within_greymon_cost() {
    let mut r = builder().hand(0, &["BT11-107"]).start();
    r.set_first_player(0);
    // Meet both Black + Red option color requirements and X Antibody source condition.
    r.place_stack(0, &["X-AB", "BWG"]);
    r.place_on_field(0, "RED-ALLY", Some(0));
    r.place_on_field(1, "OPP-3", Some(0));
    r.place_on_field(1, "OPP-T4", Some(0));
    r.place_on_field(1, "OPP-13", Some(0));

    r.set_phase(digimon_engine::enums::GamePhase::Main);
    assert_ne!(
        r.game.play_option_from_hand(0, 0),
        digimon_engine::selection::OptionPlayResult::Invalid,
        "play Hades Force"
    );
    assert_eq!(r.memory(), 5, "cost 7 reduced by 2 to 5 with X Antibody source");

    // Pick BWG (cost 12), pick OPP-3 (cost 3) and OPP-T4 (cost 4), decline attack.
    while let Some(view) = r.pending_selection_view() {
        let pick = if view.is_optional && r.battle_area_size(1) <= 1 {
            PASS
        } else {
            view.valid_action_ids
                .iter()
                .copied()
                .find(|&a| a != PASS)
                .unwrap_or(PASS)
        };
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert_eq!(r.battle_area_size(1), 1, "OPP-3 and OPP-T4 deleted; OPP-13 (cost 13 > 12) survives");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-13"
    );
}

#[test]
fn bt11_107_security_deletes_highest_play_cost_opponent_digimon() {
    let mut r = builder().security(0, &["BT11-107"]).start();
    r.set_first_player(1);
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    let opp3 = r.place_on_field(1, "OPP-3", Some(0));
    r.place_on_field(1, "OPP-8", Some(0));

    let _ = r.attack_player(opp3, 0, false);

    let view = r.pending_selection_view().expect("highest play cost deletion");
    assert_eq!(view.valid_action_ids.len(), 1, "only OPP-8 has highest play cost");
    r.execute_action(0, view.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-3"
    );
}
