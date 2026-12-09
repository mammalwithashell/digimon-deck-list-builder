//! BT10-011 Canoweissmon — Digimon, Lv.5, Red, DP 8000, Cost 8.
//! Traits: Sky Dragon. Form: Ultimate. Attribute: Vaccine.
//! Digivolve: Red Lv.4 / cost 4; [Digivolve] 3 from Lv.4 w/[Gammamon] in name.
//!
//! Printed text (official Bandai DB — data/card_official.json):
//!   [Your Turn][Once Per Turn] When one of your Tamers becomes suspended, this
//!   Digimon gets +2000 DP for the turn. Then, if this Digimon has 12000 DP or
//!   more, it gains <Security Attack +1> for the turn.
//!   [All Turns] This Digimon gains all effects of cards with [Gammamon] in
//!   their names in this Digimon's digivolution cards.
//!   Inherited:
//!   [All Turns] This Digimon gains all effects of cards with [Gammamon] in
//!   their names in this Digimon's digivolution cards.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, PlaySource};

const CARD_ID: &str = "BT10-011";

/// Gammamon with a non-inherited [When Attacking] Draw 1 effect (to verify
/// multi-match face-up + inherited succession adopts non-inherited effects).
const GAMMAMON_DRAW_YAML: &str = r#"
card: T-GAMMA-DRAW
name: Gammamon
kind: digimon
level: 3
color: [red]
cost: 3
dp: 2000
traits: [Ceratopsian]
effects:
  - when: when_attacking
    summary: "[When Attacking] Draw 1"
    process:
      - draw: { of: you, count: 1 }
"#;

/// BetelGammamon with non-inherited <Blocker> and +1000 DP aura (second
/// [Gammamon]-name source to prove `all_matching: true` adopts BOTH cards).
const BETEL_BUFF_YAML: &str = r#"
card: T-BETEL-BUFF
name: BetelGammamon
kind: digimon
level: 4
color: [red]
cost: 5
dp: 5000
traits: [Dragonkin]
effects:
  - kind: grant_keyword
    keyword: Blocker
  - kind: aura
    target: {}
    dp_modifier: 1000
    summary: "+1000 DP"
"#;

/// Inherited +2000 DP aura to push Canoweissmon from 8000 -> 10000 so a Tamer
/// suspend pushes it to 12000 DP and unlocks <Security A. +1>.
const INHERITED_2K_YAML: &str = r#"
card: T-INH-2K
name: HiroHelper
kind: digimon
level: 4
color: [red]
cost: 5
dp: 5000
traits: []
effects:
  - kind: aura
    scope: inherited
    active_when: { your_turn: true }
    target: {}
    dp_modifier: 2000
    summary: "[Inherited][Your Turn] +2000 DP"
"#;

fn digimon(id: &str, name: &str, color: CardColor, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 5;
    c.dp = Some(dp);
    c
}

fn tamer(id: &str, name: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.play_cost = 4;
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT10-011 YAML compiles")
        .from_dsl_yaml(GAMMAMON_DRAW_YAML)
        .expect("T-GAMMA-DRAW compiles")
        .from_dsl_yaml(BETEL_BUFF_YAML)
        .expect("T-BETEL-BUFF compiles")
        .from_dsl_yaml(INHERITED_2K_YAML)
        .expect("T-INH-2K compiles")
        .add_card(digimon("RED4", "Greymon", CardColor::Red, 4, 5000))
        .add_card(digimon("GULUS4", "GulusGammamon", CardColor::Purple, 4, 6000))
        .add_card(digimon("BLUE4", "Garurumon", CardColor::Blue, 4, 5000))
        .add_card(digimon("LV6-HOST", "Siriusmon", CardColor::Red, 6, 12000))
        .add_card(digimon("SEC-1K", "SecWeak", CardColor::Blue, 3, 1000))
        .add_card(tamer("TAMER-A", "Hiro Amanokawa", CardColor::Red))
        .add_card(tamer("TAMER-B", "Hiro Amanokawa", CardColor::Red))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .security(1, &["SEC-1K", "SEC-1K"])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

#[test]
fn bt10_011_alt_digivolves_from_lv4_gammamon_for_3_and_red_lv4_for_4() {
    // Alt path: Purple Lv.4 with [Gammamon] in name costs 3.
    let mut r_alt = setup();
    let gulus = r_alt.place_on_field(0, "GULUS4", Some(0));
    let idx = r_alt.add_to_hand(0, CARD_ID);
    assert!(r_alt
        .game
        .digivolve_from_hand(0, idx, gulus.index as usize, PlaySource::ByDigivolve));
    assert_eq!(
        r_alt.memory(),
        7,
        "alt-digivolve from Lv.4 [Gammamon]-name costs 3"
    );

    // Standard path: Red Lv.4 costs 4.
    let mut r_std = setup();
    let red4 = r_std.place_on_field(0, "RED4", Some(0));
    let idx = r_std.add_to_hand(0, CARD_ID);
    assert!(r_std
        .game
        .digivolve_from_hand(0, idx, red4.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r_std.memory(), 6, "standard Red Lv.4 digivolve costs 4");

    // Negative: Blue non-Gammamon Lv.4 cannot digivolve into BT10-011.
    let mut r_bad = setup();
    let blue4 = r_bad.place_on_field(0, "BLUE4", Some(0));
    let idx = r_bad.add_to_hand(0, CARD_ID);
    assert!(!r_bad
        .game
        .digivolve_from_hand(0, idx, blue4.index as usize, PlaySource::ByDigivolve));
}

#[test]
fn bt10_011_tamer_suspend_grants_dp_opt_and_security_attack_at_12000_dp() {
    // Base 8000 DP: suspending own Tamer gives +2000 -> 10000 DP (< 12000),
    // so NO <Security A. +1>. Second Tamer suspend is blocked by [Once Per Turn].
    let mut r = setup();
    let cano = r.place_on_field(0, CARD_ID, Some(0));
    let t1 = r.place_on_field(0, "TAMER-A", Some(0));
    let t2 = r.place_on_field(0, "TAMER-B", Some(0));
    let opp_tamer = r.place_on_field(1, "TAMER-A", Some(0));

    // Opponent Tamer suspending must not trigger.
    r.game.suspend(opp_tamer);
    assert_eq!(r.effective_dp(cano), Some(8000));

    // First own Tamer suspend -> +2000 DP (10000), still < 12000 so Sec A stays 1.
    r.game.suspend(t1);
    assert_eq!(r.effective_dp(cano), Some(10000));
    assert_eq!(r.game.effective_security_strike(cano), 1);

    // Second own Tamer suspend on same turn -> blocked by [Once Per Turn].
    r.game.suspend(t2);
    assert_eq!(
        r.effective_dp(cano),
        Some(10000),
        "[Once Per Turn] prevents triggering twice in one turn"
    );

    // With inherited +2000 DP (10000 base effective DP): suspending own Tamer
    // boosts to 12000 DP -> gains <Security A. +1> for the turn, expires next turn.
    let mut r2 = setup();
    let boosted = r2.place_stack(0, &["T-INH-2K", CARD_ID]);
    let t = r2.place_on_field(0, "TAMER-A", Some(0));
    assert_eq!(r2.effective_dp(boosted), Some(10000));

    r2.game.suspend(t);
    assert_eq!(r2.effective_dp(boosted), Some(12000));
    assert_eq!(
        r2.game.effective_security_strike(boosted),
        2,
        "at >= 12000 DP, Canoweissmon gains <Security A. +1> for the turn"
    );

    r2.pass_turn();
    assert_eq!(
        r2.game.effective_security_strike(boosted),
        1,
        "<Security A. +1> expires at end of turn"
    );
}

#[test]
fn bt10_011_face_up_and_inherited_succession_adopt_all_matching_gammamon_sources() {
    // Face-up: stack [T-GAMMA-DRAW, T-BETEL-BUFF, BT10-011] must adopt BOTH
    // [Gammamon]-name sources (non-inherited +1000 DP/Blocker AND When Attacking Draw 1).
    let mut r = setup();
    let cano = r.place_stack(0, &["T-GAMMA-DRAW", "T-BETEL-BUFF", CARD_ID]);
    assert!(
        r.game.has_keyword(cano, Keyword::Blocker),
        "face-up Canoweissmon adopts <Blocker> from BetelGammamon"
    );
    assert_eq!(
        r.effective_dp(cano),
        Some(9000),
        "face-up Canoweissmon adopts +1000 DP aura from BetelGammamon"
    );
    let hand_before = r.hand_size(0);
    r.attack_player(cano, 1, false);
    let _ = r.auto_resolve();
    assert_eq!(
        r.hand_size(0),
        hand_before + 1,
        "face-up Canoweissmon ALSO adopts [When Attacking] Draw 1 from Gammamon"
    );

    // Inherited: stack [T-GAMMA-DRAW, T-BETEL-BUFF, BT10-011, LV6-HOST] must
    // adopt BOTH [Gammamon]-name sources via BT10-011's inherited effect.
    let mut r2 = setup();
    let host = r2.place_stack(0, &["T-GAMMA-DRAW", "T-BETEL-BUFF", CARD_ID, "LV6-HOST"]);
    assert!(
        r2.game.has_keyword(host, Keyword::Blocker),
        "inherited Canoweissmon grants <Blocker> from BetelGammamon"
    );
    assert_eq!(
        r2.effective_dp(host),
        Some(13000),
        "inherited Canoweissmon grants +1000 DP aura from BetelGammamon"
    );
    let hand_before2 = r2.hand_size(0);
    r2.attack_player(host, 1, false);
    let _ = r2.auto_resolve();
    assert_eq!(
        r2.hand_size(0),
        hand_before2 + 1,
        "inherited Canoweissmon ALSO grants [When Attacking] Draw 1 from Gammamon"
    );
}
