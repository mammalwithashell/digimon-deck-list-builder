//! P-208 Merukimon behavioral tests (synthetic boards only).
//! - [Digivolve] Lv.5 w/[Beastkin]/[TS] trait: Cost 3
//! - <Execute>
//! - [When Digivolving] [On Deletion] You may play 1 level 4 or lower Digimon
//!   card with [Avian], [Bird], [Beast], [Animal] or [Sovereign], other than
//!   [Sea Animal], in any of its traits or the [TS] trait from your trash
//!   without paying the cost.
//! - [When Attacking] [Once Per Turn] Return 1 of your opponent's suspended
//!   Digimon to the bottom of the deck.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-208";

fn mon(id: &str, level: u8, color: CardColor, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-208 loads")
        .add_card(mon("BEASTKIN-5", 5, CardColor::Blue, 7000, &["Beastkin"]))
        .add_card(mon("BEAST-4", 4, CardColor::Green, 4000, &["Beast"]))
        .add_card(mon("TS-3", 3, CardColor::Red, 2000, &["TS"]))
        .add_card(mon("SEA-4", 4, CardColor::Blue, 4000, &["Sea Animal"]))
        .add_card(mon("BEAST-5", 5, CardColor::Green, 7000, &["Beast"]))
        .add_card(mon("OPP-SUS", 4, CardColor::Black, 4000, &[]))
        .add_card(mon("OPP-UNSUS", 4, CardColor::Black, 4000, &[]))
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
fn p_208_alt_digivolve_and_wd_revives_qualifying_trash_excluding_sea_animal() {
    let mut r = base(&[ID]);
    let slot = r.place_on_field(0, "BEASTKIN-5", Some(0)).index as usize;
    r.inject_trash(0, "BEAST-4");
    r.inject_trash(0, "TS-3");
    r.inject_trash(0, "SEA-4");
    r.inject_trash(0, "BEAST-5");
    let mem = r.memory();

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    assert_eq!(mem - r.memory(), 3, "Lv.5 [Beastkin] alt-digivolve costs 3");

    let v = r.pending_selection_view().expect("trash revive prompt");
    let picks: Vec<u16> = v
        .valid_action_ids
        .iter()
        .copied()
        .filter(|&a| a != PASS)
        .collect();
    assert_eq!(
        picks.len(),
        2,
        "only BEAST-4 and TS-3 qualify (SEA-4 and Lv.5 BEAST-5 excluded)"
    );
    r.execute_action(0, picks[0]).unwrap();
    r.auto_resolve().unwrap();

    let meruki = r.perm_handle(0, slot);
    assert!(r.game.has_keyword(meruki, Keyword::Execute));
    assert_eq!(r.battle_area_size(0), 2, "revived Digimon entered play free");
}

#[test]
fn p_208_when_attacking_returns_only_suspended_opponent_digimon_to_deck_bottom() {
    let mut r = base(&[]);
    let meruki = r.place_on_field(0, ID, Some(0));
    let opp_sus = r.place_on_field(1, "OPP-SUS", Some(0));
    r.place_on_field(1, "OPP-UNSUS", Some(0));
    r.game.players[1].battle_area[opp_sus.index as usize].is_suspended = true;
    let opp_deck_before = r.deck_size(1);

    r.game
        .enqueue_triggered(EffectTiming::WhenAttacking, TriggerSource::Permanent(meruki));
    r.game.drain_effect_queue();
    let v = r.pending_selection_view().expect("select suspended opp");
    assert_eq!(v.valid_action_ids.len(), 1, "only suspended opponent Digimon");
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(r.deck_size(1), opp_deck_before + 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-UNSUS"
    );
}
