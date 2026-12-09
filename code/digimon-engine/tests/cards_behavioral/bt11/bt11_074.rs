//! BT11-074 BlackWarGreymon (X Antibody) — Digimon, Lv.6, Black/Red, DP 13000, Cost 13.
//! <Reboot>
//! [Opponent's Turn][OPT] When opponent's highest-DP Digimon attacks, may switch
//!   attack target to this Digimon.
//! [Opponent's Turn][OPT] When a Digimon becomes unsuspended, if [BlackWarGreymon]
//!   or [X Antibody] in sources, may delete 1 opponent Digimon with lowest play cost.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, dp: i32, cost: u16) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c.play_cost = cost;
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-074")
        .expect("BT11-074 YAML loads")
        .add_card(digi("BWG", "BlackWarGreymon", 6, 12000, 12))
        .add_card(digi("OPP-LOW", "CheapMon", 3, 3000, 3))
        .add_card(digi("OPP-HIGH", "BigMon", 6, 14000, 12))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
        .security(0, &["PAD", "PAD"])
        .security(1, &["PAD", "PAD"])
}

#[test]
fn bt11_074_has_reboot_and_redirects_highest_dp_opponent_attack() {
    let mut r = builder().start();
    r.set_first_player(1);
    let bwgx = r.place_on_field(0, "BT11-074", Some(0));
    assert!(r.game.has_keyword(bwgx, Keyword::Reboot));

    let _opp_low = r.place_on_field(1, "OPP-LOW", Some(0));
    let opp_high = r.place_on_field(1, "OPP-HIGH", Some(0));

    // Opponent's highest-DP Digimon attacks player 0 -> BT11-074 offers redirect.
    let _ = r.attack_player(opp_high, 0, false);
    let view = r
        .pending_selection_view()
        .expect("optional redirect offered on highest-DP attack");
    assert_eq!(view.selecting_player, 0);
    assert!(view.is_optional);
    let accept = view
        .valid_action_ids
        .iter()
        .copied()
        .find(|&a| a != PASS)
        .expect("accept redirect");
    r.execute_action(0, accept).unwrap();
    r.auto_resolve().unwrap();

    // Attack was redirected to BT11-074 (13000 DP vs 14000 DP), so player 0's security was untouched.
    assert_eq!(r.security_count(0), 2, "redirect protected player 0 security");
}

#[test]
fn bt11_074_does_not_redirect_non_highest_dp_attacker() {
    let mut r = builder().start();
    r.set_first_player(1);
    r.place_on_field(0, "BT11-074", Some(0));
    let opp_low = r.place_on_field(1, "OPP-LOW", Some(0));
    r.place_on_field(1, "OPP-HIGH", Some(0));

    let _ = r.attack_player(opp_low, 0, false);
    assert!(
        r.pending_selection().is_none(),
        "non-highest-DP attacker must not trigger BT11-074 redirect"
    );
    assert_eq!(r.security_count(0), 1, "attack hit security");
}

#[test]
fn bt11_074_on_unsuspend_deletes_lowest_play_cost_opponent_digimon() {
    let mut r = builder().start();
    r.set_first_player(1);
    let host = r.place_stack(0, &["BWG", "BT11-074"]);
    r.place_on_field(1, "OPP-LOW", Some(0));
    r.place_on_field(1, "OPP-HIGH", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnUnsuspend, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();

    // Accept optional trigger and pick the lowest play-cost Digimon.
    while let Some(view) = r.pending_selection_view() {
        let pick = view
            .valid_action_ids
            .iter()
            .copied()
            .find(|&a| a != PASS)
            .expect("legal pick");
        r.execute_action(view.selecting_player, pick).unwrap();
    }

    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "OPP-HIGH",
        "only the lowest play-cost Digimon (cost 3) was deleted"
    );
}
