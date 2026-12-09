//! ST15-08 Greymon behavioral tests (synthetic boards only).
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::build_action_mask;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::TriggerSource;

const ID: &str = "ST15-08";

fn mon(id: &str, name: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.colors = vec![color];
    c.dp = Some(dp);
    c.play_cost = 3;
    c
}

fn tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![CardColor::Black];
    c.play_cost = 4;
    c
}

#[test]
fn st15_08_has_blocker_and_alt_digivolves_over_red_agumon() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-08 loads")
        .add_card(mon("AGU-R", "Agumon", 3, CardColor::Red, 2000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let agu = r.place_on_field(0, "AGU-R", Some(0));
    let act = encode_digivolve(0, agu.index as u16);
    let mask = build_action_mask(&r.game, 0);
    assert!(mask[act as usize] > 0.5, "should alt-digivolve over Red Lv.3 Agumon for 2");
    r.game.decode_action(act, 0);
    assert_eq!(r.game.memory, 3, "alt digivolve cost is 2");
    assert!(r.game.has_keyword(agu, Keyword::Blocker));
}

#[test]
fn st15_08_inherited_gains_1_memory_opt_on_attack_target_switch() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-08 loads")
        .add_card(mon("HOST", "MetalGreymon", 5, CardColor::Black, 8000))
        .add_card(mon("BLK", "Blocker", 4, CardColor::Black, 6000))
        .add_card(mon("ATK", "Attacker", 4, CardColor::Red, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let host = r.place_stack(0, &[ID, "HOST"]);
    let _ = host;
    let mem_before = r.game.memory;
    r.game.enqueue_triggered(
        digimon_engine::enums::EffectTiming::OnAttackTargetChange,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.game.memory, mem_before + 1, "should gain 1 memory on attack target switch");

    // OPT: second trigger same turn should not gain another memory.
    let mem_after_first = r.game.memory;
    r.game.enqueue_triggered(
        digimon_engine::enums::EffectTiming::OnAttackTargetChange,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert_eq!(r.game.memory, mem_after_first, "OPT prevents second memory gain same turn");
}

#[test]
fn st15_08_security_plays_agumon_or_tai_kamiya_from_hand_or_trash() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("ST15-08 loads")
        .add_card(mon("AGU", "Agumon", 3, CardColor::Black, 2000))
        .add_card(tamer("TAI", "Tai Kamiya"))
        .add_card(mon("ATK", "Attacker", 6, CardColor::Red, 12000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .hand(1, &["TAI"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    // P1 receives optional union-zone selection to play Tai Kamiya from trash.
    let v = r.pending_selection_view().expect("security union-zone selection");
    assert_eq!(v.selecting_player, 1);
    let play_act = v.valid_action_ids.iter().copied().find(|&a| a != 62).expect("play Tai");
    r.execute_action(1, play_act).unwrap();
    while let Some(v) = r.pending_selection_view() {
        r.execute_action(v.selecting_player, v.valid_action_ids[0]).unwrap();
    }
    assert!(
        r.game.players[1]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "TAI"),
        "ST15-08 [Security] should play Tai Kamiya from trash free"
    );
}
