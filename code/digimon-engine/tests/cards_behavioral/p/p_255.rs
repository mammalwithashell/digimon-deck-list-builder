//! P-255 Omnimon Incursion — Option, White, Cost 6, trait: [Royal Knight].
//!
//! Printed card text (Digimon Card Game Wiki / digimoncard.io / Official Store
//! Tournament 2027 Vol. 1 / Tamer Battle Pack 34):
//!
//!   [Main] You may play 1 card with [Omnimon] or [Royal Knight] in its text
//!   and a play cost of 6 or less from your hand without paying the cost. Then,
//!   place this card in the battle area.
//!
//!   [Opponent's Turn] When any of your [Royal Knight] trait Digimon would
//!   leave the battle area other than by your effects, <Delay> (By trashing
//!   this card after the placing turn, activate the effect below.)
//!   ・You may play 1 [Omnimon] from your hand or under your [King Drasil_7D6]s
//!     on the field without paying the cost.
//!
//!   [Security] 1 of your opponent's Digimon can't attack for the turn. Then,
//!   add this card or 1 [Omnimon] from your trash to the hand.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{HAND_EFFECT_START, PASS, PLAY_HAND_START, REPLACEMENT_ACCEPT};
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, DelayTrigger, GamePhase, ModifierType};
use digimon_engine::permanent::OptionState;
use digimon_engine::replacement::ReplacementCause;
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "P-255";

fn filler(id: &str) -> CardData {
    make_test_card(id, id)
}

fn rk_digimon(
    id: &str,
    name: &str,
    level: u8,
    cost: u16,
    dp: i32,
    traits: &[&str],
    text: &str,
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = cost;
    c.colors = vec![CardColor::White];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c.effect_text = text.to_string();
    c
}

fn plain_digimon(id: &str, name: &str, level: u8, cost: u16, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = cost;
    c.colors = vec![CardColor::Red];
    c
}

fn field_contains(r: &DebugRunner, player: u8, card_id: &str) -> bool {
    r.game.players[player as usize]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == card_id)
}

fn hand_contains(r: &DebugRunner, player: u8, card_id: &str) -> bool {
    r.game.players[player as usize]
        .hand
        .iter()
        .any(|c| c.card_id(&r.game.card_data) == card_id)
}

fn add_to_trash(r: &mut DebugRunner, player: u8, card_id: &str) {
    let idx = r.add_to_hand(player, card_id);
    let card = r.game.players[player as usize].hand.remove(idx);
    r.game.players[player as usize].trash.push(card);
}

fn place_under_breeding(r: &mut DebugRunner, player: u8, top_id: &str, bottom_id: &str) {
    r.place_in_breeding(player, top_id);
    let idx = r.add_to_hand(player, bottom_id);
    let card = r.game.players[player as usize].hand.remove(idx);
    let breed = r.game.players[player as usize]
        .breeding_area
        .as_mut()
        .expect("breeding permanent present");
    breed.card_sources.insert(0, card);
}

fn seat_as_delay_option(r: &mut DebugRunner, handle: digimon_engine::permanent::PermanentHandle) {
    let turn = r.game.turn_count;
    let perm = &mut r.game.players[handle.player as usize].battle_area[handle.index as usize];
    perm.option_state = OptionState::Delayed {
        owner: handle.player,
        trash_on_turn: turn + 2,
        trigger: DelayTrigger::EndOfYourNextTurn,
        placed_on_turn: turn.saturating_sub(1),
    };
}

fn rk_tamer_text(id: &str, name: &str, cost: u16, text: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.play_cost = cost;
    c.colors = vec![CardColor::White];
    c.traits = vec!["TS".to_string()];
    c.effect_text = text.to_string();
    c
}

fn base_builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("P-255 in embedded DSL pack")
        .dsl_card("BT27-104")
        .expect("BT27-104 King Drasil in embedded DSL pack")
        .dsl_card("BT20-083")
        .expect("BT20-083 Omekamon in embedded DSL pack")
        .dsl_card("BT13-007")
        .expect("BT13-007 King Drasil_7D6 in embedded DSL pack")
        .add_card(filler("FILLER"))
        .add_card(rk_tamer_text(
            "KD_TEXT",
            "King Drasil",
            4,
            "[End of Your Turn] digivolve into a [Royal Knight] trait card.",
        ))
        .add_card(rk_digimon(
            "OMEKA_TEXT",
            "Omekamon",
            4,
            5,
            5000,
            &["Puppet", "X Antibody"],
            "[On Play] digivolve into [Omnimon (X Antibody)].",
        ))
        .add_card(rk_digimon(
            "RK_LV6",
            "Gallantmon",
            6,
            12,
            12000,
            &["Holy Warrior", "Royal Knight"],
            "",
        ))
        .add_card(rk_digimon(
            "OMNI_PLAIN",
            "Omnimon",
            7,
            14,
            14000,
            &["Holy Warrior", "Royal Knight"],
            "",
        ))
        .add_card(plain_digimon("OPP_MON", "OppMon", 4, 5, 5000))
        .add_card(plain_digimon("NON_RK_C4", "PlainMon", 4, 4, 4000))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .memory(10)
}

#[test]
fn p_255_main_plays_cost_lte_6_rk_or_omnimon_text_card_and_places_delay() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID, "KD_TEXT", "OMEKA_TEXT", "RK_LV6", "NON_RK_C4"])
        .start();
    // Need a White permanent for White Option color requirement.
    r.place_in_breeding(0, "BT13-007");

    let mask_main = build_action_mask(&r.game, 0);
    assert!(
        mask_main[PLAY_HAND_START as usize] > 0.5,
        "P-255 should be playable from hand when White King Drasil_7D6 is in breeding"
    );
    let _ = r.game.play_option_from_hand(0, 0);
    r.game.drain_effect_queue();

    let pending = r
        .game
        .pending_selection
        .as_ref()
        .expect("P-255 [Main] should prompt optional hand selection");
    assert!(pending.is_optional, "P-255 [Main] play must be optional");

    let hand_ids: Vec<String> = r.game.players[0]
        .hand
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect();
    let legal_cards: Vec<&str> = hand_ids
        .iter()
        .enumerate()
        .filter(|(i, _)| pending.valid_action_ids.contains(&(PLAY_HAND_START + *i as u16)))
        .map(|(_, id)| id.as_str())
        .collect();

    assert!(legal_cards.contains(&"KD_TEXT"), "KD_TEXT (cost 4 RK-text Tamer) must be legal: {legal_cards:?}");
    assert!(legal_cards.contains(&"OMEKA_TEXT"), "OMEKA_TEXT (cost 5 Omnimon-text Digimon) must be legal: {legal_cards:?}");
    assert!(!legal_cards.contains(&"RK_LV6"), "cost-12 RK must NOT be legal");
    assert!(!legal_cards.contains(&"NON_RK_C4"), "non-RK/non-Omnimon must NOT be legal");

    let kd_idx = hand_ids.iter().position(|id| id == "KD_TEXT").unwrap();
    r.game
        .resolve_selection(0, PLAY_HAND_START + kd_idx as u16)
        .expect("play KD_TEXT free");
    r.game.drain_effect_queue();

    assert!(field_contains(&r, 0, "KD_TEXT"), "KD_TEXT should enter battle area free");
    assert!(
        r.game.players[0].battle_area.iter().any(|p| {
            p.top_card().card_id(&r.game.card_data) == CARD_ID
                && matches!(p.option_state, OptionState::Delayed { .. })
        }),
        "P-255 should be placed in battle area as a Delay Option"
    );
    assert_eq!(r.memory(), 4, "Should pay 6 memory for P-255 only");
}

#[test]
fn p_255_delay_triggers_on_opponents_turn_and_plays_omnimon_from_king_drasil_breeding() {
    let mut r = base_builder().start();
    place_under_breeding(&mut r, 0, "BT13-007", "OMNI_PLAIN");
    let rk_h = r.place_on_field(0, "RK_LV6", Some(0));
    let opt_h = r.place_on_field(0, CARD_ID, Some(0));
    seat_as_delay_option(&mut r, opt_h);

    // Advance to Opponent's Turn (player 1 active).
    r.pass_turn();
    // BT27-104 King Drasil has an optional [End of Your Turn] trigger; decline it so the turn passes to P1.
    if let Some(p) = &r.game.pending_selection {
        let pl = p.selecting_player;
        r.game.resolve_selection(pl, PASS).unwrap();
    }
    assert_eq!(r.turn_player(), 1);

    r.game
        .delete_permanent_with_cause(rk_h, ReplacementCause::OpponentEffect);

    let pending = r
        .game
        .pending_selection
        .as_ref()
        .expect("P-255 <Delay> replacement prompt must open on opponent's turn");
    assert_eq!(pending.kind, SelectionKind::Replacement);
    assert!(pending.valid_action_ids.contains(&REPLACEMENT_ACCEPT));

    r.game
        .resolve_selection(0, REPLACEMENT_ACCEPT)
        .expect("accept P-255 <Delay>");

    // P-255 self-trashed as Delay cost.
    assert!(!field_contains(&r, 0, CARD_ID), "P-255 must trash itself to pay <Delay>");

    // Union selection exposes OMNI_PLAIN under breeding King Drasil_7D6.
    let pending2 = r
        .game
        .pending_selection
        .as_ref()
        .expect("Union selection must open for Omnimon under breeding King Drasil_7D6");
    let pick_act = *pending2
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("OMNI_PLAIN under King Drasil_7D6 must be selectable");
    r.game
        .resolve_selection(0, pick_act)
        .expect("play OMNI_PLAIN free from breeding King Drasil_7D6");
    r.game.drain_effect_queue();

    assert!(!field_contains(&r, 0, "RK_LV6"), "Leaving RK must still leave (non-cancelling)");
    assert!(
        field_contains(&r, 0, "OMNI_PLAIN"),
        "OMNI_PLAIN must be played free onto battle area from under breeding King Drasil_7D6"
    );
}

#[test]
fn p_255_delay_does_not_pull_from_bt27_104_and_bt27_104_eot_can_use_p255_from_hand_for_3() {
    // Part A: BT27-104 King Drasil is NOT treated as [King Drasil_7D6], so P-255 <Delay>
    // must NOT pull an Omnimon stored under BT27-104.
    let mut r = base_builder().start();
    r.place_stack(0, &["OMNI_PLAIN", "BT27-104"]);
    let rk_h = r.place_on_field(0, "RK_LV6", Some(0));
    let opt_h = r.place_on_field(0, CARD_ID, Some(0));
    seat_as_delay_option(&mut r, opt_h);

    r.pass_turn();
    if let Some(p) = &r.game.pending_selection {
        let pl = p.selecting_player;
        r.game.resolve_selection(pl, PASS).unwrap();
    }
    assert_eq!(r.turn_player(), 1);

    r.game
        .delete_permanent_with_cause(rk_h, ReplacementCause::OpponentEffect);
    r.game
        .resolve_selection(0, REPLACEMENT_ACCEPT)
        .expect("accept P-255 <Delay>");
    r.game.drain_effect_queue();
    assert!(
        !field_contains(&r, 0, "OMNI_PLAIN"),
        "BT27-104 is NOT [King Drasil_7D6]; OMNI_PLAIN under it must NOT be played"
    );

    // Part B: BT27-104 [End of Your Turn] can use P-255 (cost 6 Royal Knight Option)
    // straight from HAND with cost reduced by 3 (paying 3 memory)!
    let mut r2 = base_builder().hand(0, &[CARD_ID, "OMEKA_TEXT"]).start();
    r2.place_on_field(0, "BT27-104", Some(0));
    r2.game.set_memory(5);
    r2.pass_turn(); // triggers BT27-104 [End of Your Turn]
    let p_opt = r2
        .game
        .pending_selection
        .as_ref()
        .expect("BT27-104 [End of Your Turn] optional prompt");
    // Accept outer optional (non-PASS action)
    let acc = *p_opt.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r2.game.resolve_selection(0, acc).unwrap();
    // Pick branch 1: "Use a Royal Knight Option"
    let p_br = r2.game.pending_selection.as_ref().expect("branch choice");
    let br1 = p_br.valid_action_ids[1];
    r2.game.resolve_selection(0, br1).unwrap();
    // Pick P-255 from hand!
    let p_pick = r2
        .game
        .pending_selection
        .as_ref()
        .expect("select_union_zone must offer P-255 from hand");
    let opt_act = *p_pick.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r2.game.resolve_selection(0, opt_act).unwrap();
    // P-255 [Main] prompts optional play of OMEKA_TEXT (cost 5, Omnimon in text)!
    let p_main = r2
        .game
        .pending_selection
        .as_ref()
        .expect("P-255 [Main] should prompt OMEKA_TEXT play");
    let omeka_act = *p_main.valid_action_ids.iter().find(|&&a| a != PASS).unwrap();
    r2.game.resolve_selection(0, omeka_act).unwrap();
    r2.game.drain_effect_queue();

    assert!(field_contains(&r2, 0, "OMEKA_TEXT"), "OMEKA_TEXT should be played free via P-255");
    assert!(field_contains(&r2, 0, CARD_ID), "P-255 should park in battle area as Delay");
}

#[test]
fn p_255_delay_does_not_trigger_on_own_turn_or_own_effect() {
    let mut r = base_builder().hand(0, &["OMNI_PLAIN"]).start();
    let rk_h = r.place_on_field(0, "RK_LV6", Some(0));
    let opt_h = r.place_on_field(0, CARD_ID, Some(0));
    seat_as_delay_option(&mut r, opt_h);

    // Own turn: must NOT trigger even for OpponentEffect cause.
    r.game
        .delete_permanent_with_cause(rk_h, ReplacementCause::OpponentEffect);
    assert!(
        r.game.pending_selection.is_none(),
        "P-255 must NOT trigger on Your Turn"
    );

    // Opponent's turn, but OwnEffect cause: must NOT trigger.
    let rk_h2 = r.place_on_field(0, "RK_LV6", Some(0));
    r.pass_turn();
    // BT27-104 King Drasil has an optional [End of Your Turn] trigger; decline it so the turn passes to P1.
    if let Some(p) = &r.game.pending_selection {
        let pl = p.selecting_player;
        r.game.resolve_selection(pl, PASS).unwrap();
    }
    assert_eq!(r.turn_player(), 1);
    r.game
        .delete_permanent_with_cause(rk_h2, ReplacementCause::OwnEffect);
    assert!(
        r.game.pending_selection.is_none(),
        "P-255 must NOT trigger when leaving by your own effect"
    );
}

#[test]
fn p_255_security_stuns_opponent_digimon_and_can_add_omnimon_from_trash() {
    let mut r = base_builder()
        .security(0, &[CARD_ID])
        .start();
    add_to_trash(&mut r, 0, "OMNI_PLAIN");
    let opp_h = r.place_on_field(1, "OPP_MON", Some(0));

    // Switch to P1's turn and attack P0's security with OPP_MON.
    r.pass_turn();
    // BT27-104 King Drasil has an optional [End of Your Turn] trigger; decline it so the turn passes to P1.
    if let Some(p) = &r.game.pending_selection {
        let pl = p.selecting_player;
        r.game.resolve_selection(pl, PASS).unwrap();
    }
    assert_eq!(r.turn_player(), 1);
    r.game.set_memory(5);
    let _ = r.game.attack_player(opp_h, 0, false);
    // Pass Block/Counter windows if offered
    for _ in 0..4 {
        if let Some(p) = &r.game.pending_selection {
            if p.kind == SelectionKind::OppField {
                break;
            }
            let pl = p.selecting_player;
            if p.valid_action_ids.contains(&PASS) {
                r.game.resolve_selection(pl, PASS).unwrap();
            } else {
                break;
            }
        } else {
            break;
        }
    }

    // Step 1: Select OPP_MON to grant CannotAttack!
    let p1 = r
        .game
        .pending_selection
        .as_ref()
        .expect("Security must prompt opponent Digimon for CannotAttack");
    let tgt = p1.valid_action_ids[0];
    r.game.resolve_selection(0, tgt).unwrap();
    assert!(
        r.game.modifiers.has(opp_h, ModifierType::CannotAttack),
        "OPP_MON must receive CannotAttack for the turn"
    );

    // Step 2: Choose between adding P-255 to hand (index 0) or OMNI_PLAIN from trash (index 1).
    let p2 = r
        .game
        .pending_selection
        .as_ref()
        .expect("Security must prompt choice: add this card vs add [Omnimon] from trash");
    assert_eq!(p2.valid_action_ids.len(), 2);
    let branch_omni = p2.valid_action_ids[1];
    r.game.resolve_selection(0, branch_omni).unwrap();

    // Select OMNI_PLAIN from trash.
    let p3 = r
        .game
        .pending_selection
        .as_ref()
        .expect("Must prompt trash selection for [Omnimon]");
    let trash_act = p3.valid_action_ids[0];
    r.game.resolve_selection(0, trash_act).unwrap();
    r.game.drain_effect_queue();

    assert!(
        hand_contains(&r, 0, "OMNI_PLAIN"),
        "OMNI_PLAIN from trash should be added to hand"
    );
}
