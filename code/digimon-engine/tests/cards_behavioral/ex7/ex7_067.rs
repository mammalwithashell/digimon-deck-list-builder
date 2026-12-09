//! EX7-067 Summon Frost — Option, Blue, Cost 5.
//!
//! Printed text (data/card_bundles/EX7-067.md):
//!   [Main] Trash the top 2 digivolution cards of all of your opponent's
//!     Digimon. If this effect didn't trash, you may play 1 level 4 or lower
//!     Digimon card with the [Ice-Snow] trait from your hand without paying
//!     the cost. Then, until the end of your opponent's turn, none of their
//!     Digimon with no digivolution cards can attack.
//!   [Security] Activate this card's [Main] effects.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::CardColor;
use digimon_engine::selection::{OptionPlayResult, SelectionKind};

const CARD_ID: &str = "EX7-067";

fn mon(id: &str, name: &str, color: CardColor, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    c.dp = Some(4000);
    c.play_cost = 4;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn setup() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX7-067 YAML loads")
        .add_card(mon("BLUE-HOST", "BlueHost", CardColor::Blue, 3, &["Ice-Snow"]))
        .add_card(mon("ICE4", "IceFour", CardColor::Blue, 4, &["Ice-Snow"]))
        .add_card(mon("ICE5", "IceFive", CardColor::Blue, 5, &["Ice-Snow"]))
        .add_card(mon("PLAIN4", "PlainFour", CardColor::Blue, 4, &["Beast"]))
        .add_card(mon("OPP-SRC1", "OppSrc1", CardColor::Red, 3, &[]))
        .add_card(mon("OPP-SRC2", "OppSrc2", CardColor::Red, 4, &[]))
        .add_card(mon("OPP-SRC3", "OppSrc3", CardColor::Red, 4, &[]))
        .add_card(mon("OPP-TOP", "OppTop", CardColor::Red, 5, &[]))
        .add_card(mon("OPP-BARE", "OppBare", CardColor::Red, 4, &[]))
        .deck(0, &["BLUE-HOST"; 6])
        .deck(1, &["OPP-BARE"; 6])
        .memory(10)
        .start()
}

#[test]
fn ex7_067_main_trashes_top_2_sources_skips_play_and_locks_sourceless_digimon_continuously() {
    let mut r = setup();
    r.game.enter_main_phase();
    r.place_on_field(0, "BLUE-HOST", Some(0)); // satisfies Blue color requirement
    r.add_to_hand(0, CARD_ID);
    r.add_to_hand(0, "ICE4");

    // Opp Digimon 1: 2 digivolution cards -> becomes sourceless (stack len 1).
    let opp1 = r.place_stack(1, &["OPP-SRC1", "OPP-SRC2", "OPP-TOP"]);
    // Opp Digimon 2: 3 digivolution cards -> keeps 1 digivolution card (stack len 2).
    let opp2 = r.place_stack(1, &["OPP-SRC1", "OPP-SRC2", "OPP-SRC3", "OPP-TOP"]);

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Trashed);
    assert!(
        r.pending_selection().is_none(),
        "trashed sources => must NOT prompt to play Ice-Snow from hand"
    );
    assert_eq!(r.game.players[1].battle_area[opp1.index as usize].card_sources.len(), 1);
    assert_eq!(r.game.players[1].battle_area[opp2.index as usize].card_sources.len(), 2);
    assert_eq!(r.battle_area_size(0), 1, "ICE4 remained in hand");

    // Pass to opponent's turn: sourceless opp1 cannot attack; opp2 with 1 source can.
    r.pass_turn();
    r.game.enter_main_phase();
    r.game.tick_declarative_effects();
    let mask = digimon_engine::action::build_action_mask(&r.game, 1);
    let sec_t = digimon_engine::action::space::SECURITY_TARGET;
    assert!(
        mask[digimon_engine::action::space::encode_attack(opp1.index as u16, sec_t) as usize] < 0.5,
        "opponent Digimon with no digivolution cards cannot attack until end of their turn"
    );
    assert!(
        mask[digimon_engine::action::space::encode_attack(opp2.index as u16, sec_t) as usize] > 0.5,
        "opponent Digimon that still has a digivolution card CAN attack"
    );

    // Continuous floating lock: a newly placed sourceless Digimon also cannot attack.
    let opp_new = r.place_on_field(1, "OPP-BARE", Some(0));
    r.game.tick_declarative_effects();
    let mask2 = digimon_engine::action::build_action_mask(&r.game, 1);
    assert!(
        mask2[digimon_engine::action::space::encode_attack(opp_new.index as u16, sec_t) as usize] < 0.5,
        "floating continuous attack lock applies to newly entered sourceless Digimon too"
    );
}

#[test]
fn ex7_067_main_when_nothing_trashed_plays_lv4_or_lower_ice_snow_free_and_locks_attacks() {
    let mut r = setup();
    r.game.enter_main_phase();
    r.place_on_field(0, "BLUE-HOST", Some(0));
    r.add_to_hand(0, CARD_ID);
    r.add_to_hand(0, "ICE4");
    r.add_to_hand(0, "ICE5");
    r.add_to_hand(0, "PLAIN4");

    // Opponent only has a Digimon with no digivolution cards -> nothing gets trashed.
    let opp_bare = r.place_on_field(1, "OPP-BARE", Some(0));

    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    r.assert_prompt(SelectionKind::Hand, true, 0);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        candidates,
        vec!["ICE4"],
        "only Lv.4 or lower [Ice-Snow] Digimon is selectable"
    );

    r.choose_prompt_card("ICE4", None).expect("play ICE4 free");
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), 5, "paid 5 for Summon Frost, 0 for ICE4");
    assert_eq!(r.battle_area_size(0), 2, "ICE4 played onto battle area");

    // Attack lock still applies on opponent's turn.
    r.pass_turn();
    r.game.enter_main_phase();
    r.game.tick_declarative_effects();
    let mask = digimon_engine::action::build_action_mask(&r.game, 1);
    assert!(
        mask[digimon_engine::action::space::encode_attack(
            opp_bare.index as u16,
            digimon_engine::action::space::SECURITY_TARGET,
        ) as usize]
            < 0.5,
        "sourceless opponent Digimon cannot attack"
    );
}

#[test]
fn ex7_067_security_activates_main_effects() {
    let mut r = setup();
    r.game.enter_main_phase();
    r.game.players[1].security.clear();
    r.add_to_hand(1, "ICE4");

    // Inject EX7-067 into P1's security stack.
    let data_idx = r
        .game
        .card_data
        .iter()
        .position(|c| c.card_id == CARD_ID)
        .expect("EX7-067 card data");
    let next = r.game.next_card_index();
    r.game.players[1]
        .security
        .push(digimon_engine::card_source::CardSource::new(data_idx, 1, next));

    // P0 attacks with a sourceless Digimon -> Security triggers EX7-067 [Main] -> nothing trashed -> P1 plays ICE4!
    let atk = r.place_on_field(0, "OPP-BARE", Some(0));
    r.attack_player(atk, 1, false);
    r.assert_prompt(SelectionKind::Hand, true, 1);
    r.choose_prompt_card("ICE4", None).expect("P1 plays ICE4 from security");
    r.auto_resolve().unwrap();

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "ICE4"));
}
