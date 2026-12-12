//! EX9-047 Eyesmon — Digimon, Lv.4, Black, DP 7000, Cost 7.
//! <Rush> <Collision>
//! [On Deletion] You may return 1 Digimon card with [Negamon] in its text from your trash to the hand.
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword};

#[test]
fn ex9_047_has_rush_collision_and_on_deletion_returns_negamon_text_digimon() {
    let mut neg = make_test_card_with_level("NEG", "Abbadomon", 5);
    neg.colors = vec![CardColor::Black];
    neg.effect_text = "[On Play] Play 1 [Negamon] token.".into();
    neg.dp = Some(7000);

    let mut r = DebugRunner::builder()
        .dsl_card("EX9-047")
        .expect("EX9-047 in DSL pack")
        .add_card(neg)
        .memory(0)
        .start();
    r.skip_mulligan();
    r.inject_trash(0, "NEG");
    let eyes = r.place_on_field(0, "EX9-047", Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(eyes, Keyword::Rush), "EX9-047 has <Rush>");
    assert!(
        r.game.has_keyword(eyes, Keyword::Collision),
        "EX9-047 has <Collision>"
    );

    r.game.delete_permanent_with_effects(eyes);
    r.game.drain_effect_queue();
    for _ in 0..3 {
        let Some(p) = r.pending_selection() else {
            break;
        };
        let pick = p.valid_action_ids[0];
        r.game.decode_action(pick, 0);
        r.game.drain_effect_queue();
    }
    assert!(
        r.game.players[0]
            .hand
            .iter()
            .any(|c| c.card_id(&r.game.card_data) == "NEG"),
        "EX9-047 [On Deletion] must return a Digimon with [Negamon] in its text from trash to hand"
    );
}
