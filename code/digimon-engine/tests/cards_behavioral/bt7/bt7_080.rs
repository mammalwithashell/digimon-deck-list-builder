//! BT7-080 Neemon — Digimon, Lv.3, White, DP 2000, Cost 3.
//!
//! Printed text (official Bandai DB — data/card_bundles/BT7-080.md):
//!   [On Play] You may play 1 Tamer card with an inherited effect from your hand
//!   without paying its memory cost.
//!   [All Turns][Once Per Turn] When one of your Digimon with a Tamer card in
//!   its digivolution cards is deleted, you may play 1 Tamer card from your
//!   trash without paying its memory cost.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "BT7-080";

fn digimon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Red];
    c.level = Some(level);
    c.play_cost = 4;
    c.dp = Some(5000);
    c
}

fn tamer(id: &str, name: &str, inherited_text: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Red];
    c.level = None;
    c.dp = None;
    c.play_cost = 4;
    c.inherited_text = inherited_text.to_string();
    c
}

fn base_builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT7-080 YAML loads")
        .add_card(tamer("TAMER-INH", "Takuya Kanbara", "[Your Turn] +2000 DP."))
        .add_card(tamer("TAMER-PLAIN", "Tai Kamiya", ""))
        .add_card(digimon("HYBRID", "Agunimon", 4))
        .add_card(digimon("LV3", "Agumon", 3))
        .add_card(digimon("LV4", "Greymon", 4))
        .deck(0, &["LV3"; 8])
        .deck(1, &["LV3"; 8])
        .memory(10)
}

#[test]
fn bt7_080_on_play_may_play_only_tamer_with_inherited_effect_from_hand_free() {
    let mut r = base_builder()
        .hand(0, &[CARD_ID, "TAMER-INH", "TAMER-PLAIN"])
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    let mem_before = r.memory();
    r.play(0, 0).expect("play BT7-080 Neemon");

    assert!(r.pending_is_optional(), "[On Play] Tamer play is optional");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        cands,
        vec!["TAMER-INH".to_string()],
        "only Tamer with inherited effect is eligible"
    );

    r.choose_prompt_card("TAMER-INH", None)
        .expect("play TAMER-INH from hand free");
    let _ = r.auto_resolve();

    // Paid only Neemon's play cost (3); Tamer played free.
    assert_eq!(r.memory(), mem_before - 3);
    assert_eq!(r.battle_area_size(0), 2);
}

#[test]
fn bt7_080_all_turns_opt_plays_tamer_from_trash_when_own_digimon_with_tamer_source_deleted() {
    let mut r = base_builder().start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, CARD_ID, Some(0));
    let hybrid1 = r.place_stack(0, &["TAMER-INH", "HYBRID"]);
    let hybrid2 = r.place_stack(0, &["TAMER-PLAIN", "HYBRID"]);

    // Delete hybrid1: TAMER-INH goes to trash and Neemon triggers!
    r.game
        .delete_permanent_with_cause(hybrid1, ReplacementCause::OpponentEffect);
    assert!(r.pending_is_optional(), "playing Tamer from trash is optional");
    let cands: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(cands, vec!["TAMER-INH".to_string()]);

    let mem_before = r.memory();
    r.choose_prompt_card("TAMER-INH", None)
        .expect("play TAMER-INH from trash free");
    let _ = r.auto_resolve();

    assert_eq!(r.memory(), mem_before, "trash Tamer play must be free");
    assert!(r.game.players[0]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == "TAMER-INH"));

    // Delete hybrid2 same turn: [Once Per Turn] prevents a second trigger.
    r.game
        .delete_permanent_with_cause(hybrid2, ReplacementCause::OpponentEffect);
    assert!(
        r.pending_selection().is_none(),
        "[Once Per Turn] must prevent Neemon from triggering a second time this turn"
    );
}

#[test]
fn bt7_080_does_not_trigger_without_tamer_source_or_on_opponent_digimon_deletion() {
    let mut r = base_builder().start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);

    r.place_on_field(0, CARD_ID, Some(0));
    r.inject_trash(0, "TAMER-PLAIN");

    // Own Digimon with only a Digimon source (no Tamer in sources) -> no trigger.
    let no_tamer_stack = r.place_stack(0, &["LV3", "LV4"]);
    r.game
        .delete_permanent_with_cause(no_tamer_stack, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none());

    // Opponent Digimon with a Tamer source -> no trigger (must be one of YOUR Digimon).
    let opp_stack = r.place_stack(1, &["TAMER-INH", "HYBRID"]);
    r.game
        .delete_permanent_with_cause(opp_stack, ReplacementCause::OpponentEffect);
    assert!(r.pending_selection().is_none());
}
