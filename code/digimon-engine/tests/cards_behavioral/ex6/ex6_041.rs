//! EX6-041 Infermon — Digimon, Lv.5, Black, Cost 7, 7000 DP, Unidentified.
//! - [On Play] [When Digivolving] By deleting 1 of your Digimon with [Diaboromon]
//!   in its name, this Digimon may digivolve into [Diaboromon] in hand free.
//! - Inherited: [All Turns] [OPT] When another of your Digimon with [Diaboromon]
//!   in its name is played, <De-Digivolve 1> 1 opponent Digimon.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind};

const CARD_ID: &str = "EX6-041";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c
}

#[test]
fn ex6_041_on_play_deletes_own_diaboromon_and_digivolves_into_diaboromon_in_hand_free() {
    let mut diabo = digimon("DIABO-6", "Diaboromon", CardColor::Black, 6, 11000);
    diabo.evo_costs.push(EvoCost {
        card_color: CardColor::Black as u8,
        level: 5,
        memory_cost: 3,
    });

    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-041 compiles")
        .add_card(diabo)
        .add_card(digimon("DIABO-SAC", "Diaboromon", CardColor::White, 6, 3000))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 1000))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(4)
        .start();
    r.skip_mulligan();

    r.place_on_field(0, "DIABO-SAC", Some(0));
    let infermon = r.place_on_field(0, CARD_ID, None);
    r.add_to_hand(0, "DIABO-6");

    r.fire_on_play(0, infermon.index as usize);
    assert!(r.pending_is_optional());
    r.accept_optional_trigger().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 1, "sacrificed Diaboromon deleted");
    assert_eq!(
        r.game.players[0].battle_area[0].top_card().card_id(&r.game.card_data),
        "DIABO-6",
        "Infermon digivolved into Diaboromon from hand"
    );
    assert_eq!(r.memory(), 4, "digivolution paid 0 cost");
}

#[test]
fn ex6_041_inherited_de_digivolves_opp_when_another_own_diaboromon_is_played_opt() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-041 compiles")
        .add_card(digimon("HOST", "Diaboromon", CardColor::Black, 6, 11000))
        .add_card(digimon("OTHER-DIA", "Diaboromon", CardColor::White, 6, 3000))
        .add_card(digimon("OPP-3", "Opp3", CardColor::Blue, 3, 2000))
        .add_card(digimon("OPP-4", "Opp4", CardColor::Blue, 4, 5000))
        .add_card(digimon("OPP-5", "Opp5", CardColor::Blue, 5, 8000))
        .add_card(digimon("FILLER", "Filler", CardColor::Black, 3, 1000))
        .deck(0, &["FILLER"; 8])
        .deck(1, &["FILLER"; 8])
        .memory(5)
        .start();
    r.skip_mulligan();

    let _host = r.place_stack(0, &[CARD_ID, "HOST"]);
    let opp = r.place_stack(1, &["OPP-3", "OPP-4", "OPP-5"]);

    // Play another own Diaboromon -> De-Digivolve 1 opponent Digimon (stack 3 -> 2).
    let ally1 = r.place_on_field(0, "OTHER-DIA", None);
    r.fire_play_event_triggers(0, ally1.index as usize, false, false);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize].card_sources.len(),
        2,
        "De-Digivolve 1 trashed OPP-5"
    );

    // 2nd Diaboromon played same turn -> OPT prevents second De-Digivolve.
    let ally2 = r.place_on_field(0, "OTHER-DIA", None);
    r.fire_play_event_triggers(0, ally2.index as usize, false, false);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.game.players[1].battle_area[opp.index as usize].card_sources.len(),
        2,
        "OPT prevents second De-Digivolve"
    );
}
