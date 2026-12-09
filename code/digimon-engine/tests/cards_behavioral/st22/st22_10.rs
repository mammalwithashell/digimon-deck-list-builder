//! ST22-10 Amethyst Mandala — Option, Yellow, Cost 6, Traits: [Onmyōjutsu].
//!
//! Printed text (official Bandai DB — data/card_official.json & data/cards.json):
//!   When effects trash this card from the security stack, activate its
//!     [Security] effects.
//!   {Security} [All Turns] When any of your Digimon with [Renamon], [Kyubimon],
//!     [Taomon] or [Sakuyamon] in their names would leave the battle area other
//!     than in battle, by trashing this card, 1 of those Digimon doesn't leave.
//!   [Main] ＜Draw 1＞. Then, place this card face up as the bottom security card.
//!   [Security] 1 of your opponent's Digimon gets -9000 DP for the turn.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::OptionPlayResult;

const ID: &str = "ST22-10";

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = u16::from(level);
    c
}

#[test]
fn st22_10_main_draws_1_and_places_self_face_up_at_bottom_of_security() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("YEL-HOST", "Renamon", CardColor::Yellow, 3, 2000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .hand(0, &[ID])
        .security(0, &["PAD"])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .memory(8)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, "YEL-HOST", Some(0));

    let hand_before = r.game.players[0].hand.len();
    let sec_before = r.game.players[0].security.len();
    assert_ne!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Invalid);

    // Spent ST22-10 (-1) and drew 1 (+1) -> hand count unchanged, deck -1.
    assert_eq!(r.game.players[0].hand.len(), hand_before);
    assert_eq!(r.game.players[0].security.len(), sec_before + 1);

    // Index 0 is the bottom of the security stack.
    let bottom = &r.game.players[0].security[0];
    assert_eq!(bottom.card_id(&r.game.card_data), ID);
    assert!(
        r.game.players[0].face_up_security.contains(&bottom.card_index),
        "ST22-10 must be placed FACE UP as the bottom security card"
    );
    assert!(
        !r.game.players[0]
            .trash
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == ID),
        "ST22-10 must not go to trash after [Main]"
    );
}

#[test]
fn st22_10_security_gives_opponent_digimon_minus_9000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("OPP-BIG", "Greymon", CardColor::Red, 5, 11000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .security(0, &[ID])
        .start();
    r.skip_mulligan();
    r.set_first_player(1);
    r.set_turn(3);
    r.set_phase(GamePhase::Main);

    let opp = r.place_on_field(1, "OPP-BIG", Some(0));
    r.attack_player(opp, 0, false);

    let sel = r.pending_selection_view().expect("security -9000 DP pick");
    assert!(!sel.is_optional);
    r.execute_action(0, sel.valid_action_ids[0])
        .expect("apply -9000 DP");

    assert_eq!(r.effective_dp(opp), Some(2000), "11000 - 9000 = 2000 DP");
}

#[test]
fn st22_10_face_up_security_saves_sakuyamon_from_effect_and_triggers_minus_9000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("SAKUYA", "Sakuyamon", CardColor::Yellow, 6, 11000))
        .add_card(digimon("OPP-BIG", "WarGreymon", CardColor::Red, 6, 12000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .security(0, &[ID])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    // Flip ST22-10 face up in P0's security stack.
    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);

    let sakuya = r.place_on_field(0, "SAKUYA", Some(0));
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    // Opponent effect attempts to delete Sakuyamon.
    r.game
        .delete_permanent_with_cause(sakuya, ReplacementCause::OpponentEffect);

    // P0 is prompted to optionally use ST22-10 from face-up security.
    let rep_prompt = r
        .pending_selection_view()
        .expect("face-up ST22-10 must offer leave replacement");
    assert!(rep_prompt.is_optional);
    let accept = *rep_prompt
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("accept replacement");
    r.execute_action(0, accept)
        .expect("accept trashing ST22-10 to save Sakuyamon");

    // Trashing ST22-10 from security by its own effect triggers its OnDiscardSecurity (-9000 DP).
    let dp_prompt = r
        .pending_selection_view()
        .expect("trashing ST22-10 from security must trigger its [Security] -9000 DP effect");
    assert!(!dp_prompt.is_optional);
    r.execute_action(0, dp_prompt.valid_action_ids[0])
        .expect("give opponent Digimon -9000 DP");

    assert_eq!(r.battle_area_size(0), 1, "Sakuyamon did not leave the battle area");
    assert!(r.game.players[0].security.is_empty(), "ST22-10 was trashed from security");
    assert!(r.game.players[0]
        .trash
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == ID));
    assert_eq!(r.effective_dp(opp), Some(3000), "12000 - 9000 = 3000 DP");
}

#[test]
fn st22_10_replacement_skips_face_down_security_battle_and_non_matching_names() {
    // (1) Face-down ST22-10 in security must NOT offer replacement.
    let mut r1 = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("RENA", "Renamon", CardColor::Yellow, 3, 2000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .security(0, &[ID])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .start();
    r1.skip_mulligan();
    let rena = r1.place_on_field(0, "RENA", Some(0));
    r1.game
        .delete_permanent_with_cause(rena, ReplacementCause::OpponentEffect);
    assert!(
        r1.pending_selection_view().is_none(),
        "face-down ST22-10 must not offer replacement"
    );
    assert_eq!(r1.battle_area_size(0), 0);

    // (2) Face-up ST22-10 must NOT trigger on battle deletion.
    let mut r2 = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("KYUBI", "Kyubimon", CardColor::Yellow, 4, 5000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .security(0, &[ID])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .start();
    r2.skip_mulligan();
    let sec_idx = r2.game.players[0].security[0].card_index;
    r2.game.players[0].face_up_security.insert(sec_idx);
    let kyubi = r2.place_on_field(0, "KYUBI", Some(0));
    r2.game
        .delete_permanent_with_cause(kyubi, ReplacementCause::Battle);
    assert!(
        r2.pending_selection_view().is_none(),
        "ST22-10 must not trigger on battle deletion ('other than in battle')"
    );
    assert_eq!(r2.battle_area_size(0), 0);

    // (3) Face-up ST22-10 must NOT trigger for non-matching Digimon name.
    let mut r3 = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("AGU", "Agumon", CardColor::Red, 3, 2000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .security(0, &[ID])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .start();
    r3.skip_mulligan();
    let sec_idx = r3.game.players[0].security[0].card_index;
    r3.game.players[0].face_up_security.insert(sec_idx);
    let agu = r3.place_on_field(0, "AGU", Some(0));
    r3.game
        .delete_permanent_with_cause(agu, ReplacementCause::OpponentEffect);
    assert!(
        r3.pending_selection_view().is_none(),
        "ST22-10 must not trigger for Agumon"
    );
    assert_eq!(r3.battle_area_size(0), 0);
}

#[test]
fn st22_10_simultaneous_deletion_saves_only_chosen_1_of_2_matching_digimon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST22-10 YAML loads")
        .add_card(digimon("RENA", "Renamon", CardColor::Yellow, 3, 2000))
        .add_card(digimon("TAO", "Taomon", CardColor::Yellow, 5, 7000))
        .add_card(digimon("OPP-BIG", "WarGreymon", CardColor::Red, 6, 12000))
        .add_card(digimon("PAD", "Padmon", CardColor::Yellow, 3, 2000))
        .security(0, &[ID])
        .deck(0, &["PAD"; 6])
        .deck(1, &["PAD"; 6])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);

    let rena = r.place_on_field(0, "RENA", Some(0));
    let tao = r.place_on_field(0, "TAO", Some(0));
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    // Simultaneous batch deletion of BOTH Renamon and Taomon.
    r.game
        .delete_permanents_batch(vec![rena, tao], ReplacementCause::OpponentEffect);

    // Step 1: accept ST22-10 optional replacement.
    let rep_prompt = r
        .pending_selection_view()
        .expect("ST22-10 offers optional replacement");
    assert!(rep_prompt.is_optional);
    let accept = *rep_prompt
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .unwrap();
    r.execute_action(0, accept).expect("accept ST22-10");

    // Step 2: choose WHICH 1 of the 2 leaving Digimon doesn't leave (pick Taomon, index 1).
    let subject_prompt = r
        .pending_selection_view()
        .expect("choose which 1 of the 2 matching Digimon doesn't leave");
    assert_eq!(subject_prompt.valid_action_ids.len(), 2);
    r.execute_action(0, subject_prompt.valid_action_ids[1])
        .expect("save Taomon");

    // Step 3: resolve ST22-10's OnDiscardSecurity (-9000 DP).
    let dp_prompt = r
        .pending_selection_view()
        .expect("OnDiscardSecurity -9000 DP prompt");
    r.execute_action(0, dp_prompt.valid_action_ids[0])
        .expect("give OPP-BIG -9000 DP");

    assert_eq!(r.battle_area_size(0), 1, "only 1 of the 2 Digimon survived");
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "TAO",
        "chosen Taomon stayed; Renamon was deleted"
    );
    assert_eq!(r.effective_dp(opp), Some(3000));
}
