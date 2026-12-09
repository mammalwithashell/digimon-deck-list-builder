//! ST22-09 High-Speed Plug-In H — Option, Blue, Cost 3, Traits: [Plug-In].
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-09.md):
//!   While you have a Tamer, you can ignore this card's color requirements.
//!   [Security] Until your turn ends, 1 of your opponent's Digimon or Tamers
//!   can't suspend. Then, add this card to the hand.
//!   [Main] You may link this card to 1 of your Digimon without paying the
//!   cost. Then, 1 of your opponent's Digimon or Tamers can't suspend until
//!   their turn ends.
//!   Link DP: +2000 DP
//!   Link Condition: <Link> Lv.3 or higher: Cost 2
//!   Link Effect: <Jamming>

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::PLAY_HAND_START;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, ModifierType};
use digimon_engine::selection::{OptionPlayResult, TriggerSource};

fn digimon(id: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(dp);
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn st22_09_color_bypass_with_tamer_and_main_links_for_jamming_plus_2000_and_freezes_opp() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-09")
        .expect("ST22-09 YAML compiles")
        .add_card(digimon("YEL-LV4", CardColor::Yellow, 4, 5000))
        .add_card(tamer("YEL-TAMER", CardColor::Yellow))
        .add_card(tamer("OPP-TAMER", CardColor::Red))
        .add_card(digimon("PAD", CardColor::Yellow, 3, 2000))
        .hand(0, &["ST22-09"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let host = r.place_on_field(0, "YEL-LV4", Some(0));
    let opp_tamer = r.place_on_field(1, "OPP-TAMER", Some(0));

    // Without Tamer, blue Option is unplayable on yellow-only board.
    assert_eq!(build_action_mask(&r.game, 0)[PLAY_HAND_START as usize], 0.0);

    // With Tamer, color requirement is bypassed.
    r.place_on_field(0, "YEL-TAMER", Some(0));
    assert_eq!(build_action_mask(&r.game, 0)[PLAY_HAND_START as usize], 1.0);

    // Play [Main]: link onto YEL-LV4 free, then freeze OPP-TAMER.
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    let link_sel = r.pending_selection_view().expect("link host pick");
    assert!(link_sel.is_optional);
    r.execute_action(0, link_sel.valid_action_ids[0])
        .expect("link ST22-09 onto YEL-LV4");

    let freeze_sel = r
        .pending_selection_view()
        .expect("freeze opponent Digimon or Tamer");
    r.execute_action(0, freeze_sel.valid_action_ids[0])
        .expect("freeze OPP-TAMER");

    assert!(r.game.has_keyword(host, Keyword::Jamming));
    assert_eq!(r.effective_dp(host), Some(7000), "5000 + 2000 Link DP");
    assert!(r.modifiers().has(opp_tamer, ModifierType::CannotSuspend));
}

#[test]
fn st22_09_security_freezes_opp_and_adds_self_to_hand() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-09")
        .expect("ST22-09 YAML compiles")
        .add_card(digimon("OPP", CardColor::Red, 4, 5000))
        .add_card(digimon("PAD", CardColor::Blue, 3, 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &["ST22-09"])
        .memory(0)
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_phase(GamePhase::Main);
    let opp = r.place_on_field(1, "OPP", Some(0));
    let _ = r.attack_player(opp, 0, false);

    let sel = r.pending_selection_view().expect("security freeze pick");
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("freeze OPP");

    assert!(r.modifiers().has(opp, ModifierType::CannotSuspend));
    assert!(r.game.players[0]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == "ST22-09"));
}
