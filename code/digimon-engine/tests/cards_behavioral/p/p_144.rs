//! P-144 Gotsumon (X Antibody) behavioral tests (synthetic boards only).
use digimon_engine::action::space::{encode_attack, encode_digivolve, SECURITY_TARGET};
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-144";

fn mon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![CardColor::Black];
    c.play_cost = 3;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|s| s.to_string()).collect();
    c
}

#[test]
fn p_144_cannot_attack_without_gotsumon_or_x_antibody_in_sources() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-144 loads")
        .add_card(mon("GOTSU", "Gotsumon", 3, 2000, &["Rock"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // Standalone P-144 has no Gotsumon or X Antibody in sources -> cannot attack.
    let solo = r.place_on_field(0, ID, Some(0));
    r.game.tick_declarative_effects();
    let mask = build_action_mask(&r.game, 0);
    assert!(
        mask[encode_attack(solo.index as u16, SECURITY_TARGET) as usize] < 0.5,
        "standalone P-144 cannot attack on your turn"
    );

    // Alt-digivolve over Gotsumon for 0 -> now has Gotsumon in sources -> CAN attack!
    let gotsu = r.place_on_field(0, "GOTSU", Some(0));
    let evo = encode_digivolve(0, gotsu.index as u16);
    let mask = build_action_mask(&r.game, 0);
    assert!(mask[evo as usize] > 0.5, "alt digivolve over Gotsumon for 0");
    r.game.decode_action(evo, 0);
    r.game.tick_declarative_effects();
    assert_eq!(r.game.memory, 5, "cost 0");
    let mask = build_action_mask(&r.game, 0);
    assert!(
        mask[encode_attack(gotsu.index as u16, SECURITY_TARGET) as usize] > 0.5,
        "P-144 with Gotsumon in sources CAN attack"
    );
}

#[test]
fn p_144_opp_turn_unsuspends_blocker_and_inherited_buffs_blockers_1000() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-144 loads")
        .dsl_card("BT13-071")
        .expect("BT13-071 loads")
        .add_card(mon("NON-BLK", "Vanilla", 4, 5000, &[]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // P1 has P-144 on field (suspended) and a stack with P-144 inherited under BT13-071 (<Blocker>, 8000 DP).
    let gotsux = r.place_on_field(1, ID, Some(0));
    let blocker_host = r.place_stack(1, &[ID, "BT13-071"]);
    let vanilla = r.place_on_field(1, "NON-BLK", Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(blocker_host, Keyword::Blocker));
    assert_eq!(r.game.effective_dp(blocker_host), Some(9000), "inherited +1000 DP to <Blocker>");
    assert_eq!(r.game.effective_dp(gotsux), Some(5000), "inherited +1000 DP to other <Blocker>");
    assert_eq!(r.game.effective_dp(vanilla), Some(5000), "non-blocker unaffected");

    r.game.suspend(gotsux);
    assert!(r.game.players[1].battle_area[gotsux.index as usize].is_suspended);

    // It's P0's turn (opponent's turn for P1); attack target switches -> P1 may unsuspend gotsux.
    r.game.enqueue_triggered(EffectTiming::OnAttackTargetChange, TriggerSource::PlayerBattleArea(1));
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        let pick = v.valid_action_ids.iter().copied().find(|&a| a != 62).unwrap_or(v.valid_action_ids[0]);
        r.execute_action(v.selecting_player, pick).unwrap();
    }
    assert!(
        !r.game.players[1].battle_area[gotsux.index as usize].is_suspended,
        "P-144 should unsuspend a Blocker on opponent's turn attack target change"
    );
}
