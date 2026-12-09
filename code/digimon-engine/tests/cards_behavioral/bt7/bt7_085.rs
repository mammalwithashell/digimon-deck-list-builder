//! Behavioral tests for BT7-085 Takuya Kanbara.
//!
//! Printed text (official Bandai DB bundle `data/card_bundles/BT7-085.md`):
//!   [Security] Play this card without paying its memory cost.
//!   [Main][Once Per Turn] You may place 5 cards with [Hybrid] in their traits
//!     from your trash under this Tamer in any order to digivolve it into an
//!     [EmperorGreymon] in your hand for its digivolution cost as if this Tamer
//!     is a level 5 red Digimon.
//!   Inherited: [Your Turn] This Digimon gets +2000 DP. While this Digimon has
//!     10000 DP or more, it gains <Security Attack +1>.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::mask::build_action_mask;
use digimon_engine::action::space::{EFFECTS_PER_PERMANENT, FIELD_EFFECT_START, PASS};
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};
use digimon_engine::permanent::PermanentHandle;

const CARD_ID: &str = "BT7-085";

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
        .expect("BT7-085 YAML compiles")
        .add_card(digi("FILL", "Fill", 3, 2000, CardColor::White, &[], vec![]))
        .add_card(digi(
            "PLAIN-TRASH",
            "Plain Trash",
            4,
            5000,
            CardColor::Red,
            &["Dragon"],
            vec![],
        ))
        .add_card(digi(
            "EMP-RED",
            "EmperorGreymon",
            6,
            12000,
            CardColor::Red,
            &["Hybrid", "Dragon Warrior"],
            vec![EvoCost {
                card_color: CardColor::Red as u8,
                level: 5,
                memory_cost: 4,
            }],
        ))
        .add_card(digi(
            "EMP-GREEN-ONLY",
            "EmperorGreymon",
            6,
            12000,
            CardColor::Green,
            &["Hybrid", "Dragon Warrior"],
            vec![EvoCost {
                card_color: CardColor::Green as u8,
                level: 5,
                memory_cost: 4,
            }],
        ))
        .add_card(digi(
            "OTHER-LV6",
            "Other Red Lv6",
            6,
            12000,
            CardColor::Red,
            &["Hybrid"],
            vec![EvoCost {
                card_color: CardColor::Red as u8,
                level: 5,
                memory_cost: 4,
            }],
        ))
        .add_card(digi(
            "CARRIER-7K",
            "Carrier 7K",
            5,
            7000,
            CardColor::Red,
            &["Hybrid"],
            vec![],
        ))
        .add_card(digi(
            "CARRIER-8K",
            "Carrier 8K",
            5,
            8000,
            CardColor::Red,
            &["Hybrid"],
            vec![],
        ))
        .add_card(digi(
            "CARRIER-12K",
            "Carrier 12K",
            6,
            12000,
            CardColor::Red,
            &["Hybrid"],
            vec![],
        ))
        .add_card(digi(
            "OPP-ATK",
            "Opp Attacker",
            5,
            8000,
            CardColor::Blue,
            &[],
            vec![],
        ));
    for i in 1..=5 {
        b = b.add_card(digi(
            &format!("H{i}"),
            &format!("Hybrid {i}"),
            4,
            5000,
            CardColor::Red,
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
fn bt7_085_metadata() {
    let r = builder().start();
    let c = r.compiled_card(CARD_ID).expect("compiled");
    assert_eq!(c.name, "Takuya Kanbara");
    assert_eq!(c.cost, Some(3));
}

#[test]
fn bt7_085_main_requires_5_hybrids_in_trash() {
    let mut r = builder().start();
    let takuya = r.place_on_field(0, CARD_ID, Some(0));
    for id in ["H1", "H2", "H3", "H4", "PLAIN-TRASH"] {
        r.inject_trash(0, id);
    }
    r.set_phase(GamePhase::Main);
    assert!(
        !main_offered(&r, takuya),
        "only 4 Hybrid cards in trash -> [Main] not offered"
    );

    r.inject_trash(0, "H5");
    assert!(
        main_offered(&r, takuya),
        "5 Hybrid cards in trash -> [Main] offered"
    );
}

#[test]
fn bt7_085_main_places_5_hybrids_in_chosen_order_and_digivolves_into_emperorgreymon() {
    let mut r = builder().hand(0, &["EMP-RED", "OTHER-LV6"]).start();
    let takuya = r.place_on_field(0, CARD_ID, Some(0));
    for id in ["H1", "H2", "H3", "H4", "H5", "PLAIN-TRASH"] {
        r.inject_trash(0, id);
    }
    r.set_phase(GamePhase::Main);
    assert!(main_offered(&r, takuya));

    assert!(r.game.activate_field_main(0, takuya.index as usize));
    // Pick H1..H5 in explicit order; PLAIN-TRASH must never appear.
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        let cands = r.prompt_card_candidates();
        assert!(!cands.iter().any(|(_, cid)| cid == "PLAIN-TRASH"));
        r.choose_prompt_card(id, None).unwrap();
    }

    // Optional hand digivolve: only EMP-RED is eligible (OTHER-LV6 excluded).
    assert!(r.pending_is_optional());
    let evo_cands = r.prompt_card_candidates();
    assert_eq!(evo_cands.len(), 1);
    assert_eq!(evo_cands[0].1, "EMP-RED");
    r.choose_prompt_card("EMP-RED", None).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        stack_ids(&r, takuya),
        vec!["H5", "H4", "H3", "H2", "H1", CARD_ID, "EMP-RED"],
        "H1 is closest to Takuya, H5 bottom-most, EMP-RED on top"
    );
    assert_eq!(r.memory(), 6, "printed digivolution cost 4 paid");
    assert_eq!(r.trash_size(0), 1, "only PLAIN-TRASH remains in trash");
    assert_eq!(r.hand_size(0), 2, "OTHER-LV6 + digivolution draw");
}

#[test]
fn bt7_085_main_may_decline_digivolve_and_spends_opt() {
    let mut r = builder().hand(0, &["EMP-RED"]).start();
    let takuya = r.place_on_field(0, CARD_ID, Some(0));
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.inject_trash(0, id);
    }
    r.set_phase(GamePhase::Main);

    assert!(r.game.activate_field_main(0, takuya.index as usize));
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.choose_prompt_card(id, None).unwrap();
    }
    assert!(r.pending_is_optional());
    r.decline_prompt().unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(
        stack_ids(&r, takuya),
        vec!["H5", "H4", "H3", "H2", "H1", CARD_ID]
    );
    assert_eq!(r.memory(), 10);
    assert_eq!(r.hand_size(0), 1, "EMP-RED stays in hand");

    // Once Per Turn is spent even when digivolve is declined (5 cards were placed).
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.inject_trash(0, id);
    }
    assert!(!main_offered(&r, takuya));
}

#[test]
fn bt7_085_main_rejects_emperorgreymon_without_red_lv5_circle() {
    let mut r = builder().hand(0, &["EMP-GREEN-ONLY"]).start();
    let takuya = r.place_on_field(0, CARD_ID, Some(0));
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.inject_trash(0, id);
    }
    r.set_phase(GamePhase::Main);

    assert!(r.game.activate_field_main(0, takuya.index as usize));
    for id in ["H1", "H2", "H3", "H4", "H5"] {
        r.choose_prompt_card(id, None).unwrap();
    }
    // No Red Lv.5 digivolve circle on EMP-GREEN-ONLY -> no digivolve prompt offered.
    assert!(r.pending_selection_view().is_none());
    assert_eq!(
        stack_ids(&r, takuya),
        vec!["H5", "H4", "H3", "H2", "H1", CARD_ID]
    );
    assert_eq!(r.memory(), 10);
}

#[test]
fn bt7_085_inherited_dp_and_conditional_security_attack_plus_1() {
    let mut r = builder().start();
    let c7k = r.place_stack(0, &[CARD_ID, "CARRIER-7K"]);
    let c8k = r.place_stack(0, &[CARD_ID, "CARRIER-8K"]);
    let c12k = r.place_stack(0, &[CARD_ID, "CARRIER-12K"]);
    r.set_phase(GamePhase::Main);
    r.game.tick_declarative_effects();

    // On P0's turn: +2000 DP applies; 10000+ effective DP gains <Security Attack +1>.
    assert_eq!(r.effective_dp(c7k), Some(9000));
    assert_eq!(r.game.security_attack_keyword_bonus(c7k), 0);

    assert_eq!(r.effective_dp(c8k), Some(10000));
    assert_eq!(r.game.security_attack_keyword_bonus(c8k), 1);
    assert!(r.game.has_keyword(c8k, Keyword::SecurityAttackPlus(1)));

    assert_eq!(r.effective_dp(c12k), Some(14000));
    assert_eq!(r.game.security_attack_keyword_bonus(c12k), 1);

    // On opponent's turn: neither +2000 DP nor <Security Attack +1> applies.
    r.end_turn();
    r.auto_resolve().unwrap();
    assert_eq!(r.turn_player(), 1);
    assert_eq!(r.effective_dp(c8k), Some(8000));
    assert_eq!(r.game.security_attack_keyword_bonus(c8k), 0);
    assert_eq!(r.effective_dp(c12k), Some(12000));
    assert_eq!(r.game.security_attack_keyword_bonus(c12k), 0);
}

#[test]
fn bt7_085_security_plays_self_without_paying_cost() {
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
