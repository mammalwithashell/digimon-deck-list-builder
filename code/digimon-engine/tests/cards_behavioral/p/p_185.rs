//! P-185 EmperorGreymon behavioral tests (synthetic boards only).
//! - [Digivolve] [Takuya Kanbara] w/5 [Hybrid] trait cards under: Cost 4
//! - <Blocker>
//! - [When Digivolving] Delete 1 of your opponent's Digimon with as much or
//!   less DP as this Digimon.
//! - [All Turns] This Digimon gets +1000 DP for each color in its digivolution
//!   cards.
//! - [End of Your Turn] [Once Per Turn] This Digimon unsuspends.

use digimon_engine::action::build_action_mask;
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-185";

fn mon(id: &str, level: u8, color: CardColor, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn takuya() -> CardData {
    let mut c = make_test_card("TAKUYA", "Takuya Kanbara");
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.colors = vec![CardColor::Red];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-185 loads")
        .add_card(takuya())
        .add_card(mon("HYB-R", 4, CardColor::Red, 4000, &["Hybrid"]))
        .add_card(mon("HYB-B", 4, CardColor::Blue, 4000, &["Hybrid"]))
        .add_card(mon("HYB-G", 4, CardColor::Green, 4000, &["Hybrid"]))
        .add_card(mon("OPP-14K", 6, CardColor::Black, 14000, &[]))
        .add_card(mon("OPP-16K", 7, CardColor::Black, 16000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_185_alt_digivolves_over_takuya_with_5_hybrids_and_not_4() {
    let mut r4 = base(&[ID]);
    let s4 = r4
        .place_stack(0, &["HYB-R", "HYB-B", "HYB-G", "HYB-R", "TAKUYA"])
        .index as usize;
    assert!(
        build_action_mask(&r4.game, 0)[encode_digivolve(0, s4 as u16) as usize] < 0.5,
        "4 Hybrids under Takuya must not allow digivolve"
    );

    let mut r5 = base(&[ID]);
    let s5 = r5
        .place_stack(
            0,
            &["HYB-R", "HYB-B", "HYB-G", "HYB-R", "HYB-B", "TAKUYA"],
        )
        .index as usize;
    r5.place_on_field(1, "OPP-14K", Some(0));
    r5.place_on_field(1, "OPP-16K", Some(0));
    let mem = r5.memory();

    assert!(
        build_action_mask(&r5.game, 0)[encode_digivolve(0, s5 as u16) as usize] > 0.5,
        "5 Hybrids under Takuya must allow digivolve"
    );
    assert!(r5.game.digivolve_from_hand(0, 0, s5, PlaySource::ByHand));
    assert_eq!(mem - r5.memory(), 4, "Takuya alt-digivolve costs 4");

    // 3 distinct colors in sources (Red, Blue, Green) -> 12000 + 3000 = 15000 DP.
    // OPP-14K (14000 <= 15000) is legal; OPP-16K (16000 > 15000) is not.
    let v = r5.pending_selection_view().expect("select delete victim");
    assert_eq!(v.valid_action_ids.len(), 1, "only OPP-14K <= 15000 DP");
    r5.execute_action(0, v.valid_action_ids[0]).unwrap();
    r5.auto_resolve().unwrap();

    let emp = r5.perm_handle(0, s5);
    assert!(r5.game.has_keyword(emp, Keyword::Blocker));
    assert_eq!(r5.effective_dp(emp), Some(15000));
    assert_eq!(r5.battle_area_size(1), 1);
    assert_eq!(
        r5.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r5.game.card_data),
        "OPP-16K"
    );
}

#[test]
fn p_185_end_of_your_turn_unsuspends_self() {
    let mut r = base(&[]);
    let emp = r.place_on_field(0, ID, Some(0));
    r.game.players[0].battle_area[emp.index as usize].is_suspended = true;

    r.game.enqueue_triggered(
        EffectTiming::EndOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert!(
        !r.game.players[0].battle_area[emp.index as usize].is_suspended,
        "P-185 must unsuspend at End of Your Turn"
    );
}
