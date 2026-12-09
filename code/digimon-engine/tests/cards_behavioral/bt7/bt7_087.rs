//! Behavioral tests for BT7-087 Koji Minamoto.
//!
//! Printed text (official Bandai DB bundle `data/card_bundles/BT7-087.md`):
//!   [Security] Play this card without paying its memory cost.
//!   [Main][Once Per Turn] You may place 5 cards with [Hybrid] in their traits
//!     from your hand under this Tamer in any order to digivolve it into a
//!     [MagnaGarurumon] in your hand for its digivolution cost as if this Tamer
//!     is a level 5 blue Digimon.
//!   Inherited: [Your Turn][Once Per Turn] When an effect adds a card to your
//!     hand, gain 1 memory. Then, this Digimon can't be blocked for the turn.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{EFFECTS_PER_PERMANENT, FIELD_EFFECT_START};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, Expiry, GamePhase, Keyword, ModifierType};
use digimon_engine::permanent::PermanentHandle;

const CARD_ID: &str = "BT7-087";

const DRAW_OPTION_YAML: &str = r#"
card: TEST-DRAW-OPT
name: Test Draw Option
kind: option
color: [blue]
cost: 0
effects:
  - when: main_from_hand
    process:
      - draw: { of: you, count: 1 }
"#;

fn digi(
    id: &str,
    name: &str,
    level: u8,
    dp: i32,
    color: CardColor,
    traits: &[&str],
    evo_costs: Vec<EvoCost>,
) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![color];
    c.traits = traits.iter().map(|s| (*s).to_string()).collect();
    c.evo_costs = evo_costs;
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut b = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-087 YAML compiles")
        .from_dsl_yaml(DRAW_OPTION_YAML)
        .expect("draw option compiles")
        .add_card(digi("FILL", "Fill", 3, 2000, CardColor::White, &[], vec![]))
        .add_card(digi(
            "PLAIN-HAND",
            "Plain Hand",
            4,
            5000,
            CardColor::Blue,
            &["Beast"],
            vec![],
        ))
        .add_card(digi(
            "MAGNA-BLUE",
            "MagnaGarurumon",
            6,
            12000,
            CardColor::Blue,
            &["Hybrid", "Cyborg"],
            vec![EvoCost {
                card_color: CardColor::Blue as u8,
                level: 5,
                memory_cost: 4,
            }],
        ))
        .add_card(digi(
            "MAGNA-YELLOW-ONLY",
            "MagnaGarurumon",
            6,
            12000,
            CardColor::Yellow,
            &["Hybrid", "Cyborg"],
            vec![EvoCost {
                card_color: CardColor::Yellow as u8,
                level: 5,
                memory_cost: 4,
            }],
        ))
        .add_card(digi(
            "OTHER-LV6",
            "Other Blue Lv6",
            6,
            12000,
            CardColor::Blue,
            &["Cyborg"],
            vec![EvoCost {
                card_color: CardColor::Blue as u8,
                level: 5,
                memory_cost: 4,
            }],
        ))
        .add_card(digi(
            "CARRIER",
            "Blue Carrier",
            5,
            8000,
            CardColor::Blue,
            &["Hybrid"],
            vec![],
        ))
        .add_card(digi(
            "OPP-BLK",
            "Opp Blocker",
            6,
            11000,
            CardColor::Black,
            &[],
            vec![],
        ))
        .add_card(digi(
            "OPP-ATK",
            "Opp Attacker",
            5,
            8000,
            CardColor::Red,
            &[],
            vec![],
        ));
    for i in 1..=5 {
        b = b.add_card(digi(
            &format!("H{i}"),
            &format!("Hybrid {i}"),
            4,
            5000,
            CardColor::Blue,
            &["Hybrid"],
            vec![],
        ));
    }
    b.deck(0, &["FILL"; 15])
        .deck(1, &["FILL"; 15])
        .security(0, &["FILL"; 4])
        .security(1, &["FILL"; 4])
        .memory(10)
}

fn main_offered(r: &DebugRunner, h: PermanentHandle) -> bool {
    let mask = build_action_mask(&r.game, 0);
    let base = FIELD_EFFECT_START + h.index as u16 * EFFECTS_PER_PERMANENT;
    (base..base + EFFECTS_PER_PERMANENT).any(|a| mask[a as usize] == 1.0)
}

fn stack_ids(r: &DebugRunner, h: PermanentHandle) -> Vec<String> {
    r.game.players[h.player as usize].battle_area[h.index as usize]
        .card_sources
        .iter()
        .map(|c| c.card_id(&r.game.card_data).to_string())
        .collect()
}

#[test]
fn bt7_087_metadata() {
    let r = builder().start();
    let c = r.compiled_card(CARD_ID).expect("compiled");
    assert_eq!(c.name, "Koji Minamoto");
    assert_eq!(c.cost, Some(3));
}

#[test]
fn bt7_087_main_requires_5_hybrids_in_hand() {
    let mut r = builder()
        .hand(0, &["H1", "H2", "H3", "H4", "PLAIN-HAND"])
        .start();
    let koji = r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);
    assert!(
        !main_offered(&r, koji),
        "only 4 Hybrid cards in hand -> [Main] not offered"
    );

    let mut r = builder()
        .hand(0, &["H1", "H2", "H3", "H4", "H5"])
        .start();
    let koji = r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);
    assert!(
        main_offered(&r, koji),
        "5 Hybrid cards in hand -> [Main] offered"
    );
}

#[test]
fn bt7_087_main_places_5_hybrids_from_hand_in_order_and_digivolves_into_magnagarurumon() {
    let mut r = builder()
        .hand(0, &["H1", "H2", "H3", "H4", "H5", "MAGNA-BLUE", "OTHER-LV6", "PLAIN-HAND"])
        .start();
    let koji = r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);
    assert!(main_offered(&r, koji));

    assert!(r.game.activate_field_main(0, koji.index as usize));
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        let cands = r.prompt_card_candidates();
        assert!(!cands.iter().any(|(_, cid)| cid == "PLAIN-HAND"));
        r.choose_prompt_card(id, None).unwrap();
    }

    // Optional hand digivolve: only MAGNA-BLUE is eligible (OTHER-LV6 excluded).
    assert!(r.pending_is_optional());
    let evo_cands = r.prompt_card_candidates();
    assert_eq!(evo_cands.len(), 1);
    assert_eq!(evo_cands[0].1, "MAGNA-BLUE");
    r.choose_prompt_card("MAGNA-BLUE", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        stack_ids(&r, koji),
        vec!["H5", "H4", "H3", "H2", "H1", CARD_ID, "MAGNA-BLUE"],
        "H1 is closest to Koji, H5 bottom-most, MAGNA-BLUE on top"
    );
    assert_eq!(r.memory(), 6, "printed digivolution cost 4 paid");
    assert_eq!(r.hand_size(0), 3, "OTHER-LV6 + PLAIN-HAND + digivolution draw");
}

#[test]
fn bt7_087_main_tucking_sole_magnagarurumon_leaves_none_to_digivolve_and_spends_opt() {
    let mut r = builder()
        .hand(0, &["H1", "H2", "H3", "H4", "MAGNA-BLUE"])
        .start();
    let koji = r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r.game.activate_field_main(0, koji.index as usize));
    for id in ["H1", "H2", "H3", "H4", "MAGNA-BLUE"] {
        r.choose_prompt_card(id, None).unwrap();
    }
    // MAGNA-BLUE was placed under Koji, so no MagnaGarurumon remains in hand.
    assert!(r.pending_selection_view().is_none());
    assert_eq!(
        stack_ids(&r, koji),
        vec!["MAGNA-BLUE", "H4", "H3", "H2", "H1", CARD_ID]
    );
    assert_eq!(r.memory(), 10);
    assert_eq!(r.hand_size(0), 0);

    // OPT is spent even if 5 more Hybrids arrive in hand.
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.game.stage_inject_card(0, id, "hand").unwrap();
    }
    assert!(!main_offered(&r, koji));
}

#[test]
fn bt7_087_main_rejects_magnagarurumon_without_blue_lv5_circle() {
    let mut r = builder()
        .hand(0, &["H1", "H2", "H3", "H4", "H5", "MAGNA-YELLOW-ONLY"])
        .start();
    let koji = r.place_on_field(0, CARD_ID, Some(0));
    r.set_phase(GamePhase::Main);

    assert!(r.game.activate_field_main(0, koji.index as usize));
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.choose_prompt_card(id, None).unwrap();
    }
    assert!(r.pending_selection_view().is_none());
    assert_eq!(
        stack_ids(&r, koji),
        vec!["H5", "H4", "H3", "H2", "H1", CARD_ID]
    );
    assert_eq!(r.memory(), 10);
}

#[test]
fn bt7_087_inherited_effect_add_gains_memory_and_cannot_be_blocked_opt() {
    let mut r = builder()
        .hand(0, &["TEST-DRAW-OPT", "TEST-DRAW-OPT"])
        .memory(3)
        .start();
    let carrier = r.place_stack(0, &[CARD_ID, "CARRIER"]);
    r.game.players[0].battle_area[carrier.index as usize].turn_played = 0;
    let blk = r.place_on_field(1, "OPP-BLK", Some(0));
    r.game
        .modifiers
        .grant_keyword(blk, Keyword::Blocker, Expiry::Permanent, 1);
    r.set_phase(GamePhase::Main);

    assert!(!r.game.modifiers.has(carrier, ModifierType::CannotBeBlocked));

    // First effect draw triggers inherited: +1 memory and CannotBeBlocked for the turn.
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "first draw option");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4);
    assert!(r.game.modifiers.has(carrier, ModifierType::CannotBeBlocked));

    // Second effect draw in the same turn does not trigger again (OPT).
    assert_ne!(r.game.play_option_from_hand(0, 0), digimon_engine::selection::OptionPlayResult::Invalid, "second draw option");
    r.auto_resolve().unwrap();
    assert_eq!(r.memory(), 4);

    // Attack skips BlockTiming despite opponent's Blocker and checks security.
    let sec_before = r.security_count(1);
    r.attack_player(carrier, 1, false);
    assert_ne!(r.current_phase(), GamePhase::BlockTiming);
    r.auto_resolve().unwrap();
    assert_eq!(r.security_count(1), sec_before - 1);

    // CannotBeBlocked expires at end of turn.
    r.end_turn();
    r.auto_resolve().unwrap();
    assert!(!r.game.modifiers.has(carrier, ModifierType::CannotBeBlocked));
}

#[test]
fn bt7_087_security_plays_self_without_paying_cost() {
    let mut r = builder().security(1, &[CARD_ID]).memory(5).start();
    let atk = r.place_on_field(0, "OPP-ATK", Some(0));
    r.set_phase(GamePhase::Main);

    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        CARD_ID
    );
}
