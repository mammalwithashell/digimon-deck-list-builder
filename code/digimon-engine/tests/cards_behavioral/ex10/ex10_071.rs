//! EX10-071 Paradise Lost — Option, Purple/Yellow, Cost 2.
//!
//! While you have a Digimon with [Lucemon] in its name on the field, you can
//! ignore this card's color requirements.
//! [Trash] [End of Your Turn] If you have a Digimon with [Lucemon] in its name,
//! by returning this card to the bottom of the deck, trash your top security
//! card and 1 of your Digimon attacks without suspending.
//! [Main] Until your opponent's turn ends, 1 of your Digimon with [Lucemon] in
//! its name gains <Raid>, <Piercing>, <Blocker> and +3000 DP.
//! [Security] You may play 1 [Lucemon] from your trash without paying the cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

fn make_mon(id: &str, name: &str, dp: i32, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.dp = Some(dp);
    c.play_cost = 6;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-071")
        .expect("EX10-071 YAML compiles")
        .add_card(make_mon("LUCEMON", "Lucemon", 10000, CardColor::Yellow))
        .add_card(make_mon("LUCEMON-CM", "Lucemon: Chaos Mode", 13000, CardColor::Red))
        .add_card(make_mon("OTHER", "Agumon", 5000, CardColor::Red))
        .add_card(make_mon("OPP-ATK", "OppAtk", 6000, CardColor::Blue))
        .deck(0, &["OTHER"; 10])
        .deck(1, &["OTHER"; 10])
        .security(0, &["OTHER", "OTHER"])
        .security(1, &["OTHER", "OTHER"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn ex10_071_main_ignores_color_with_lucemon_and_grants_raid_piercing_blocker_3000_dp() {
    let mut r = setup();
    // Red Lucemon: Chaos Mode (neither Purple nor Yellow!) satisfies the color waiver.
    let luce = r.place_on_field(0, "LUCEMON-CM", Some(0));
    let idx = r.add_to_hand(0, "EX10-071");
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    assert_ne!(r.game.play_option_from_hand(0, idx), digimon_engine::selection::OptionPlayResult::Invalid,
        "color requirements ignored with Lucemon on field");

    let v = r.pending_selection_view().expect("select Lucemon target");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("buff Lucemon");

    assert!(r.game.has_keyword(luce, Keyword::Raid));
    assert!(r.game.has_keyword(luce, Keyword::Piercing));
    assert!(r.game.has_keyword(luce, Keyword::Blocker));
    assert_eq!(r.effective_dp(luce), Some(16000));
}

#[test]
fn ex10_071_trash_end_of_your_turn_returns_self_trashes_sec_and_attacks_without_suspending() {
    let mut r = setup();
    let luce = r.place_on_field(0, "LUCEMON", Some(0));
    r.inject_trash(0, "EX10-071");
    let deck_before = r.deck_size(0);
    let sec_before = r.security_count(0);

    // End P0's turn -> [Trash] [End of Your Turn] fires.
    r.end_turn();
    assert!(
        r.pending_selection().is_some(),
        "[Trash] [End of Your Turn] must prompt optional activation"
    );
    r.accept_optional_trigger().expect("accept Paradise Lost from trash");

    // Pick attacker (LUCEMON), then pick attack target.
    let v_atk = r.pending_selection_view().expect("pick attacker");
    r.execute_action(v_atk.selecting_player, v_atk.valid_action_ids[0])
        .expect("choose Lucemon");
    let v_tgt = r.pending_selection_view().expect("pick attack target");
    r.execute_action(v_tgt.selecting_player, v_tgt.valid_action_ids[0])
        .expect("attack opponent");
    r.auto_resolve().expect("finish attack");

    assert_eq!(r.trash_size(0), 1, "Paradise Lost left trash (1 trashed security entered)");
    assert_eq!(r.deck_size(0), deck_before + 1, "Paradise Lost returned to deck bottom");
    assert_eq!(r.security_count(0), sec_before - 1, "own top security trashed");
    assert!(
        !r.game.players[0].battle_area[luce.index as usize].is_suspended,
        "attacked without suspending"
    );
}

#[test]
fn ex10_071_security_plays_lucemon_from_trash_free() {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-071")
        .expect("EX10-071 YAML compiles")
        .add_card(make_mon("LUCEMON", "Lucemon", 10000, CardColor::Yellow))
        .add_card(make_mon("LUCEMON-CM", "Lucemon: Chaos Mode", 13000, CardColor::Purple))
        .add_card(make_mon("OPP-ATK", "OppAtk", 6000, CardColor::Blue))
        .deck(0, &["LUCEMON"; 6])
        .deck(1, &["OPP-ATK"; 6])
        .security(0, &["EX10-071"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    r.inject_trash(0, "LUCEMON");
    r.inject_trash(0, "LUCEMON-CM"); // exact name [Lucemon] required, not Chaos Mode
    let atk = r.place_on_field(1, "OPP-ATK", Some(0));

    r.end_turn(); // P1 attacks P0's security
    r.attack_player(atk, 0, false);

    let v = r.pending_selection_view().expect("select [Lucemon] from trash");
    assert_eq!(v.valid_action_ids.len(), 1, "only exact [Lucemon] eligible");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("play Lucemon");
    r.auto_resolve().expect("finish security check");

    assert_eq!(r.battle_area_size(0), 1);
    assert_eq!(
        r.game.players[0].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "LUCEMON"
    );
}
