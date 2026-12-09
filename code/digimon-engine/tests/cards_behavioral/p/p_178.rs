//! P-178 Sagittarimon behavioral tests (synthetic boards only).
//! - [Digivolve] [Veemon]: Cost 2
//! - <Armor Purge>
//! - [When Digivolving] 1 of your opponent's Digimon gets -3000 DP for the turn.
//! - [When Attacking] Delete 1 of your opponent's Digimon with 4000 DP or less.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-178";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-178 loads")
        .add_card(mon("VEEMON", "Veemon", 3, CardColor::Blue, 2000))
        .add_card(mon("OPP-4K", "SmallOpp", 4, CardColor::Black, 4000))
        .add_card(mon("OPP-5K", "BigOpp", 4, CardColor::Black, 5000))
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
fn p_178_alt_digivolves_over_blue_veemon_for_2_and_gives_minus_3000_dp() {
    let mut r = base(&[ID]);
    let slot = r.place_on_field(0, "VEEMON", Some(0)).index as usize;
    let opp = r.place_on_field(1, "OPP-5K", Some(0));
    let mem = r.memory();

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    let v = r.pending_selection_view().expect("select opponent Digimon");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(mem - r.memory(), 2, "[Veemon] alt-digivolve costs 2");
    let sag = r.perm_handle(0, slot);
    assert!(r.game.has_keyword(sag, Keyword::ArmorPurge));
    assert_eq!(r.effective_dp(opp), Some(2000), "5000 - 3000 = 2000 DP");
}

#[test]
fn p_178_when_attacking_deletes_only_4000_dp_or_less() {
    let mut r = base(&[]);
    let sag = r.place_on_field(0, ID, Some(0));
    r.place_on_field(1, "OPP-4K", Some(0));
    r.place_on_field(1, "OPP-5K", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(sag));
    r.game.drain_effect_queue();
    let v = r.pending_selection_view().expect("select delete victim");
    assert_eq!(
        v.valid_action_ids.len(),
        1,
        "only OPP-4K (4000 DP) is legal, not OPP-5K (5000 DP)"
    );
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-5K"
    );
}
