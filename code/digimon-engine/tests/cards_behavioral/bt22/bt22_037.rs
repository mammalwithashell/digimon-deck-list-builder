//! BT22-037 Chirinmon — Digimon, Lv.5, Yellow, DP 7000, Cost 7.
//! Traits: Holy Beast, CS.
//! Evo: Yellow Lv.4 / 3; [Digivolve] Lv.4 w/[CS] trait: Cost 3.
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-037.md):
//!   When effects trash this card from the security stack, 1 of your opponent's
//!   Digimon gets -8000 DP for the turn.
//!   [When Digivolving] By trashing your top security card, this Digimon may
//!   digivolve into a Digimon card with [Kentaurosmon] or [Mitamamon] in its
//!   name or the [CS] trait in the hand with the digivolution cost reduced by 2.
//!   Inherited Effect: [When Attacking] [Once Per Turn] 1 of your opponent's
//!   Digimon gets -4000 DP for the turn.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, PlaySource};

const ID: &str = "BT22-037";

const TRASHER_YAML: &str = r#"
card: DSL-SEC-TRASHER-037
name: Sec Trasher
kind: digimon
level: 4
color: [yellow]
cost: 0
dp: 3000
effects:
  - when: on_play
    summary: "[On Play] Trash your top security card"
    process:
      - trash_top_security: { of: you }
"#;

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 5;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn lv6_kentauros(id: &str) -> CardData {
    let mut c = digimon(id, "Kentaurosmon", CardColor::Yellow, 6, 12000, &["Holy Warrior"]);
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Yellow as u8,
        level: 5,
        memory_cost: 4,
    }];
    c
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-037 YAML loads")
        .from_dsl_yaml(TRASHER_YAML)
        .expect("trasher fixture compiles")
        .add_card(digimon("CS-LV4", "CsFour", CardColor::Red, 4, 5000, &["CS"]))
        .add_card(lv6_kentauros("KENTAUROS-6"))
        .add_card(digimon("OPP-BIG", "OppBig", CardColor::Red, 6, 12000, &[]))
        .add_card(digimon("FILL", "Filler", CardColor::Yellow, 3, 2000, &[]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(10)
}

#[test]
fn bt22_037_effect_trash_from_security_gives_opponent_minus_8000_dp() {
    let mut r = base()
        .hand(0, &["DSL-SEC-TRASHER-037"])
        .security(0, &["FILL", ID])
        .start();
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    r.play(0, 0).expect("play trasher");
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(opp), Some(4000), "12000 - 8000 = 4000 DP");
}

#[test]
fn bt22_037_when_digivolving_trashes_top_security_and_digivolves_at_minus_2_cost() {
    let mut r = base()
        .hand(0, &[ID, "KENTAUROS-6"])
        .security(0, &["FILL", "FILL"])
        .start();
    r.set_first_player(0);
    let base_perm = r.place_on_field(0, "CS-LV4", Some(0));
    let sec_before = r.security_count(0);

    // Alt-digivolve onto Red Lv.4 CS for cost 3.
    assert!(r
        .game
        .digivolve_from_hand(0, 0, base_perm.index as usize, PlaySource::ByDigivolve));
    assert!(r.pending_is_optional(), "by trashing top security is optional");
    let mem_after_chirin = r.memory();
    r.accept_optional_trigger().expect("accept security trash");
    r.auto_resolve().unwrap();

    assert_eq!(r.security_count(0), sec_before - 1);
    assert_eq!(
        r.game.players[0].battle_area[base_perm.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "KENTAUROS-6"
    );
    assert_eq!(
        mem_after_chirin - r.memory(),
        2,
        "Kentaurosmon printed evo cost 4 reduced by 2 = 2"
    );
}

#[test]
fn bt22_037_inherited_when_attacking_opt_gives_minus_4000_dp() {
    let mut r = base().security(1, &["FILL"; 3]).start();
    r.game.turn_count = 1;
    let attacker = r.place_stack(0, &[ID, "KENTAUROS-6"]);
    let opp = r.place_on_field(1, "OPP-BIG", Some(0));

    r.attack_player(attacker, 1, false);
    r.auto_resolve().unwrap();
    assert_eq!(r.effective_dp(opp), Some(8000), "12000 - 4000 = 8000 DP");
}
