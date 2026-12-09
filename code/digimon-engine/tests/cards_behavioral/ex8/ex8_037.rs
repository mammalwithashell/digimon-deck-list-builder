//! EX8-037 Sakuyamon (X Antibody) — Digimon, Lv.6, Yellow, DP 12000, Cost 12.
//!
//! Printed text (data/card_bundles/EX8-037.md):
//!   [Digivolve] Lv.6 w/[Sakuyamon] in name w/o [X Antibody] trait: Cost 1
//!   [When Digivolving] If [Sakuyamon] or [X Antibody] is in this Digimon's
//!     digivolution cards, play 1 [Uka no Mitama] Token.
//!     (Digimon/Yellow/9000 DP/<Rush>)
//!   [Your Turn] [Once Per Turn] When one of your Digimon attacks, you may use
//!     1 single-color Option card with a use cost of 5 or less from your hand
//!     without paying the cost. If this effect used, 1 of your Digimon
//!     unsuspends.

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword, PlaySource};
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "EX8-037";

const OPT_Y3_YAML: &str = r#"
card: T-OPT-Y3
name: YellowOptThree
kind: option
color: [yellow]
cost: 3
effects:
  - when: main_from_hand
    summary: "[Main] <Draw 1>"
    process:
      - draw: { of: you, count: 1 }
"#;

const OPT_Y6_YAML: &str = r#"
card: T-OPT-Y6
name: YellowOptSix
kind: option
color: [yellow]
cost: 6
effects:
  - when: main_from_hand
    summary: "[Main] <Draw 1>"
    process:
      - draw: { of: you, count: 1 }
"#;

const OPT_DUAL3_YAML: &str = r#"
card: T-OPT-DUAL3
name: DualOptThree
kind: option
color: [yellow, red]
cost: 3
effects:
  - when: main_from_hand
    summary: "[Main] <Draw 1>"
    process:
      - draw: { of: you, count: 1 }
"#;

fn mon(id: &str, name: &str, color: CardColor, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![color];
    c.dp = Some(10000);
    c.play_cost = 10;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn setup() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("EX8-037 YAML loads")
        .from_dsl_yaml(OPT_Y3_YAML)
        .expect("OPT-Y3 loads")
        .from_dsl_yaml(OPT_Y6_YAML)
        .expect("OPT-Y6 loads")
        .from_dsl_yaml(OPT_DUAL3_YAML)
        .expect("OPT-DUAL3 loads")
        .add_card(mon("SAKUYA", "Sakuyamon", CardColor::Yellow, 6, &["Shaman"]))
        .add_card(mon(
            "SAKUYA-X",
            "Sakuyamon: Maid Mode",
            CardColor::Yellow,
            6,
            &["Shaman", "X Antibody"],
        ))
        .add_card(mon("YELLOW5", "YellowFive", CardColor::Yellow, 5, &["Shaman"]))
        .add_card(mon("RED3", "RedThree", CardColor::Red, 3, &[]))
        .add_card(mon("FILL", "Filler", CardColor::Yellow, 3, &[]))
        .deck(0, &["FILL"; 8])
        .deck(1, &["FILL"; 8])
        .security(1, &["FILL"; 5])
        .memory(10)
        .start()
}

#[test]
fn ex8_037_alt_digivolve_and_when_digivolving_plays_uka_no_mitama_token() {
    let mut r = setup();
    let sakuya = r.place_on_field(0, "SAKUYA", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    let mem_before = r.memory();

    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, sakuya.index as usize, PlaySource::ByHand));
    r.auto_resolve().unwrap();

    assert_eq!(mem_before - r.memory(), 1, "alt-digivolve over Lv.6 [Sakuyamon] w/o [X Antibody] costs 1");
    assert_eq!(r.battle_area_size(0), 2, "Uka no Mitama Token played");

    let token_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "TOKEN_UKA_NO_MITAMA")
        .expect("TOKEN_UKA_NO_MITAMA must be on field");
    let token_handle = r.perm_handle(0, token_idx);
    assert_eq!(r.effective_dp(token_handle), Some(9000));
    assert!(r.game.has_keyword(token_handle, Keyword::Rush));

    // Negative: Lv.6 [Sakuyamon] WITH [X Antibody] trait cannot use the Cost 1 alt-path.
    let mut r2 = setup();
    let sakuya_x = r2.place_on_field(0, "SAKUYA-X", Some(0));
    let hand_idx2 = r2.add_to_hand(0, CARD_ID);
    assert!(
        !r2.game
            .digivolve_from_hand(0, hand_idx2, sakuya_x.index as usize, PlaySource::ByHand),
        "Lv.6 Sakuyamon WITH [X Antibody] trait must not satisfy w/o [X Antibody] alt-path"
    );

    // Negative: digivolving over plain Yellow Lv.5 without [Sakuyamon] or [X Antibody] plays no token.
    let mut r3 = setup();
    let y5 = r3.place_on_field(0, "YELLOW5", Some(0));
    let hand_idx3 = r3.add_to_hand(0, CARD_ID);
    assert!(r3
        .game
        .digivolve_from_hand(0, hand_idx3, y5.index as usize, PlaySource::ByHand));
    r3.auto_resolve().unwrap();
    assert_eq!(r3.battle_area_size(0), 1, "no [Sakuyamon]/[X Antibody] in sources => no token");
}

#[test]
fn ex8_037_on_ally_attack_uses_single_color_cost_le5_option_free_and_unsuspends_opt() {
    let mut r = setup();
    let sakuya_x = r.place_on_field(0, CARD_ID, Some(0));
    // Place a Red Digimon too so the Yellow/Red dual Option's color requirements are satisfied
    // (confirming it is excluded specifically because it is NOT single-color).
    r.place_on_field(0, "RED3", Some(0));
    r.add_to_hand(0, "T-OPT-Y3");
    r.add_to_hand(0, "T-OPT-Y6");
    r.add_to_hand(0, "T-OPT-DUAL3");

    let mem_before = r.memory();
    let deck_before = r.deck_size(0);

    r.attack_player(sakuya_x, 1, false);
    assert!(r.pending_is_optional(), "[Your Turn][OPT] attack trigger is optional");

    r.assert_prompt(SelectionKind::Hand, true, 0);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        candidates,
        vec!["T-OPT-Y3"],
        "only single-color Option with use cost <= 5 is selectable"
    );

    r.choose_prompt_card("T-OPT-Y3", None).expect("use T-OPT-Y3 free");
    // After Option resolves (<Draw 1>), mandatory unsuspend pick for 1 of your Digimon.
    r.choose_prompt_card(CARD_ID, None).expect("unsuspend Sakuyamon (X Antibody)");
    r.auto_resolve().unwrap();

    assert_eq!(r.memory(), mem_before, "Option used without paying cost");
    assert_eq!(r.deck_size(0), deck_before - 1, "T-OPT-Y3 drew 1");
    assert!(
        !r.game.players[0].battle_area[sakuya_x.index as usize].is_suspended,
        "Sakuyamon (X Antibody) unsuspended after using the Option"
    );

    // Second attack same turn: OPT already spent, so another T-OPT-Y3 in hand is not offered.
    r.add_to_hand(0, "T-OPT-Y3");
    r.attack_player(sakuya_x, 1, false);
    assert!(
        r.pending_selection().is_none(),
        "[Once Per Turn] must prevent a second Option-use trigger this turn"
    );
}
