//! EX6-010 Durandamon — Digimon, Lv.6, Red, Cost 12, 12000 DP, Holy Sword/Legend-Arms.
//! - [Digivolve] Lv.5 w/[Legend-Arms] trait: Cost 4 (standard: Red Lv.5 / Cost 4).
//! - {Hand} [Main] By paying 3 cost and placing this card as 1 of your [Legend-Arms]
//!   trait or 1 of your level 6 Digimon's bottom digivolution card, delete 1 of your
//!   opponent's Digimon with as much or less DP as that Digimon.
//! - <Raid> <Piercing>
//! - [When Digivolving] 1 of your Digimon may attack.
//! - Inherited: <Piercing>
//! - Inherited: [Your Turn] While this Digimon is [RagnaLoardmon], it doesn't activate
//!   [Security] effects on cards it checks.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, ModifierType, PlaySource};

const CARD_ID: &str = "EX6-010";

fn digimon(
    id: &str,
    name: &str,
    color: CardColor,
    level: u8,
    dp: i32,
    traits: &[&str],
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn ex6_010_alt_digivolve_from_legend_arms_lv5_and_keywords() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-010 compiles")
        .add_card(digimon("LA-5", "RaijiLudomon", CardColor::Black, 5, 7000, &["Legend-Arms"]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let host = r.place_on_field(0, "LA-5", Some(0));
    let idx = r.add_to_hand(0, CARD_ID);
    assert!(
        r.game
            .digivolve_from_hand(0, idx, host.index as usize, PlaySource::ByDigivolve),
        "must digivolve onto Black Lv.5 [Legend-Arms] via alt-digivolve"
    );
    assert_eq!(r.memory(), 2, "alt-digivolve costs 4 memory");

    // Decline the optional [When Digivolving] attack.
    while let Some(v) = r.pending_selection_view() {
        assert!(v.is_optional);
        r.execute_action(v.selecting_player, PASS).unwrap();
    }

    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(host, Keyword::Raid), "has <Raid>");
    assert!(r.game.has_keyword(host, Keyword::Piercing), "has <Piercing>");
}

#[test]
fn ex6_010_hand_main_pays_3_tucks_under_lv6_and_deletes_opp_le_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-010 compiles")
        .add_card(digimon("OWN-LV6", "OwnLv6", CardColor::Blue, 6, 8000, &[]))
        .add_card(digimon("OPP-8K", "Opp8K", CardColor::Blue, 5, 8000, &[]))
        .add_card(digimon("OPP-9K", "Opp9K", CardColor::Blue, 6, 9000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 2000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let host = r.place_on_field(0, "OWN-LV6", Some(0));
    r.place_on_field(1, "OPP-8K", Some(0));
    r.place_on_field(1, "OPP-9K", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r.game.activate_hand_main(0, hand_idx));

    // Pick host (OWN-LV6).
    if let Some(v) = r.pending_selection_view() {
        let act = *v.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
        r.execute_action(v.selecting_player, act).unwrap();
    }

    // Delete target prompt: only OPP-8K (<= 8000 DP) is legal; OPP-9K is excluded.
    let v = r
        .pending_selection_view()
        .expect("delete target prompt expected");
    assert_eq!(
        v.valid_action_ids.len(),
        1,
        "only OPP-8K (DP <= host's 8000 DP) is eligible"
    );
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .unwrap();

    assert_eq!(r.memory(), 2, "paid 3 memory");
    assert_eq!(
        r.game.players[0].battle_area[host.index as usize]
            .card_sources
            .len(),
        2,
        "EX6-010 placed as bottom digivolution card of host"
    );
    assert_eq!(
        r.game.players[0].battle_area[host.index as usize].card_sources[0]
            .card_id(&r.game.card_data),
        CARD_ID
    );
    assert_eq!(r.battle_area_size(1), 1, "OPP-8K deleted");
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-9K"
    );
}

#[test]
fn ex6_010_when_digivolving_allows_one_of_your_digimon_to_attack() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-010 compiles")
        .add_card(digimon("RED-5", "RedLv5", CardColor::Red, 5, 7000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["FILLER"; 3])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let host = r.place_on_field(0, "RED-5", Some(0));
    let idx = r.add_to_hand(0, CARD_ID);
    assert!(r
        .game
        .digivolve_from_hand(0, idx, host.index as usize, PlaySource::ByDigivolve));

    // Accept the optional [When Digivolving] attack and resolve it.
    while let Some(v) = r.pending_selection_view() {
        let act = *v
            .valid_action_ids
            .iter()
            .find(|&&a| a != PASS)
            .unwrap_or(&v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, act).unwrap();
    }

    assert_eq!(
        r.security_count(1),
        2,
        "[When Digivolving] attack checked 1 opponent security card"
    );
}

#[test]
fn ex6_010_inherited_piercing_and_suppresses_security_effects_while_ragnaloardmon() {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX6-010 compiles")
        .dsl_card("BT21-083")
        .expect("BT21-083 (Tamer with [Security] Play free) compiles")
        .add_card(digimon(
            "RAGNA",
            "RagnaLoardmon",
            CardColor::Red,
            7,
            15000,
            &["Unique", "Legend-Arms"],
        ))
        .add_card(digimon("OTHER-7", "WarGreymon", CardColor::Red, 6, 12000, &[]))
        .add_card(digimon("FILLER", "Filler", CardColor::Red, 3, 1000, &[]))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["BT21-083", "BT21-083"])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let ragna = r.place_stack(0, &[CARD_ID, "RAGNA"]);
    let other = r.place_stack(0, &[CARD_ID, "OTHER-7"]);
    r.game.tick_declarative_effects();

    // Inherited <Piercing> applies to both.
    assert!(r.game.has_keyword(ragna, Keyword::Piercing));
    assert!(r.game.has_keyword(other, Keyword::Piercing));

    // Inherited DoesNotActivateSecurityEffects applies ONLY to [RagnaLoardmon] on Your Turn.
    assert!(
        r.game
            .modifiers
            .has(ragna, ModifierType::DoesNotActivateSecurityEffects),
        "EX6-010 inherited must grant DoesNotActivateSecurityEffects to [RagnaLoardmon]"
    );
    assert!(
        !r.game
            .modifiers
            .has(other, ModifierType::DoesNotActivateSecurityEffects),
        "EX6-010 inherited must NOT grant DoesNotActivateSecurityEffects to non-[RagnaLoardmon]"
    );

    // End-to-end: RagnaLoardmon checks opponent's top security (BT21-083 Tamer with
    // [Security] Play this card without paying the cost) -> Security effect does NOT activate!
    let _ = r.attack_player(ragna, 1, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(1), 1, "top security card was checked");
    assert_eq!(
        r.battle_area_size(1),
        0,
        "BT21-083's [Security] Play effect must NOT activate when checked by RagnaLoardmon with EX6-010"
    );

    // Opponent's Turn: [Your Turn] gate turns off DoesNotActivateSecurityEffects.
    r.game.turn_player_idx = 1;
    r.game.tick_declarative_effects();
    assert!(
        !r.game
            .modifiers
            .has(ragna, ModifierType::DoesNotActivateSecurityEffects),
        "DoesNotActivateSecurityEffects is [Your Turn] only"
    );
}
