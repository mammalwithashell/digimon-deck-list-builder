//! BT15-058 Ginryumon behavioral tests (synthetic boards only).
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};

const ID: &str = "BT15-058";

fn mon(id: &str, level: u8, color: CardColor, cost: u16, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

fn tamer(id: &str, cost: u16, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.play_cost = cost;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn bt15_058_alt_digivolve_blocker_suspend_and_digipolice_freeze() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT15-058 loads")
        .add_card(mon("RYU", 3, CardColor::Red, 3, 2000, &["X Antibody"]))
        .add_card(tamer("DP-TAMER", 3, &["DigiPolice"]))
        .add_card(mon("OPP-MON", 4, CardColor::Red, 4, 5000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let base = r.place_stack(0, &["DP-TAMER", "RYU"]);
    let opp = r.place_on_field(1, "OPP-MON", Some(0));

    let act = encode_digivolve(0, base.index as u16);
    let mask = build_action_mask(&r.game, 0);
    assert!(mask[act as usize] > 0.5, "alt digivolve over Red Lv.3 X Antibody for 2");
    r.game.decode_action(act, 0);
    let v = r.pending_selection_view().expect("select opp Digimon to suspend");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert_eq!(r.game.memory, 3, "alt digivolve cost is 2");
    assert!(r.game.has_keyword(base, Keyword::Blocker));
    assert!(r.game.players[1].battle_area[opp.index as usize].is_suspended);
    assert!(
        r.game
            .modifiers
            .has(opp, digimon_engine::enums::ModifierType::CannotUnsuspend),
        "with [DigiPolice] Tamer in sources, target cannot unsuspend"
    );
}

#[test]
fn bt15_058_inherited_suspends_opp_digimon_or_tamer_with_play_cost_lte_host() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT15-058 loads")
        .add_card(mon("HOST-5", 5, CardColor::Black, 7, 8000, &[]))
        .add_card(tamer("OPP-TAMER-4", 4, &[]))
        .add_card(mon("OPP-EXPENSIVE-12", 6, CardColor::Red, 12, 12000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST-5"]);
    let opp_tamer = r.place_on_field(1, "OPP-TAMER-4", Some(0));
    let opp_big = r.place_on_field(1, "OPP-EXPENSIVE-12", Some(0));

    r.game.suspend(host);
    let v = r.pending_selection_view().expect("select opp Digimon/Tamer cost <= 7");
    assert_eq!(v.valid_action_ids.len(), 1, "only the cost-4 Tamer should be eligible (not cost 12)");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();

    assert!(r.game.players[1].battle_area[opp_tamer.index as usize].is_suspended);
    assert!(!r.game.players[1].battle_area[opp_big.index as usize].is_suspended);
}
