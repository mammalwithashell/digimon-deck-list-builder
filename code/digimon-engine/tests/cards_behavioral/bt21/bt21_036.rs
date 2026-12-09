//! BT21-036 Magnamon — Digimon, Lv.4, Blue/Yellow, Cost 7, DP 7000.
//! Form: Armor Form. Traits: Holy Warrior, Royal Knight, Hero. Attribute: Free.
//!
//! [Digivolve] [Veemon]/Lv.3 w/[Hero] trait: Cost 3
//! <Blocker> <Armor Purge>
//! [When Digivolving] This Digimon unsuspends. Then, to 1 of your opponent's
//! Digimon, give -2000 DP for the turn for each card with the [Armor Form]
//! trait in your trash.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};
use digimon_engine::selection::SelectionKind;

fn make_veemon(id: &str) -> CardData {
    let mut c = make_test_card(id, "Veemon");
    c.colors = vec![CardColor::Red];
    c.level = Some(3);
    c
}

fn make_armor_card(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.traits = vec!["Armor Form".to_string()];
    c.level = Some(4);
    c.dp = Some(6000);
    c
}

fn make_opp_digimon(id: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.level = Some(5);
    c.dp = Some(dp);
    c
}

#[test]
fn bt21_036_alt_digivolves_unsuspends_and_debuffs_2000_per_armor_form_in_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card("BT21-036")
        .expect("BT21-036 registered")
        .add_card(make_veemon("VEEMON"))
        .add_card(make_armor_card("ARMOR-1"))
        .add_card(make_opp_digimon("OPP-10K", 10000))
        .hand(0, &["BT21-036"])
        .deck(0, &["VEEMON", "VEEMON"])
        .deck(1, &["OPP-10K", "OPP-10K"])
        .memory(5)
        .start();

    let veemon = r.place_on_field(0, "VEEMON", Some(0));
    r.game.players[0].battle_area[veemon.index as usize].is_suspended = true;
    let opp = r.place_on_field(1, "OPP-10K", Some(0));

    // Inject 2 [Armor Form] cards + 1 non-Armor card in trash -> -4000 DP.
    r.inject_trash(0, "ARMOR-1");
    r.inject_trash(0, "ARMOR-1");
    r.inject_trash(0, "VEEMON");

    let act = encode_digivolve(0, veemon.index as u16);
    assert_eq!(build_action_mask(&r.game, 0)[act as usize], 1.0);
    r.game.decode_action(act, 0);

    // Mandatory opponent Digimon pick for the -DP debuff.
    r.assert_prompt(SelectionKind::OppField, false, 0);
    r.choose_prompt_card("OPP-10K", None).unwrap();
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), 2, "alt digivolve onto Veemon costs 3");
    assert!(
        !r.game.players[0].battle_area[veemon.index as usize].is_suspended,
        "[When Digivolving] unsuspended Magnamon"
    );
    assert!(r.game.has_keyword(veemon, Keyword::Blocker));
    assert!(r.game.has_keyword(veemon, Keyword::ArmorPurge));
    assert_eq!(
        r.effective_dp(opp),
        Some(6000),
        "10000 - 2 * 2000 = 6000 DP for the turn"
    );

    // Debuff expires at end of turn.
    r.end_turn();
    assert_eq!(r.effective_dp(opp), Some(10000), "-DP expires after end of turn");
}
