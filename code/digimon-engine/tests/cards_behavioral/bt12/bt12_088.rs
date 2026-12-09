//! BT12-088 Takuya Kanbara — Red Tamer, Cost 4.
//!
//! Printed:
//! - [Security] Play this card without paying the cost.
//! - [Start of Your Turn] If you have 2 memory or less, set your memory to 3.
//! - Inherited: [Your Turn] This Digimon gets +2000 DP. While this Digimon has
//!   10000 DP or more, it gains "[Your Turn] [Once Per Turn] When this Digimon
//!   checks an opponent's security, gain 2 memory."

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming};
use digimon_engine::selection::TriggerSource;

const ID: &str = "BT12-088";

fn mon(id: &str, name: &str, dp: i32) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.colors = vec![CardColor::Red];
    c.dp = Some(dp);
    c.play_cost = 7;
    c
}

fn sec_tamer(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Tamer;
    c.level = None;
    c.dp = None;
    c.colors = vec![CardColor::Red];
    c.play_cost = 3;
    c
}

#[test]
fn bt12_088_start_of_turn_sets_memory_to_3_when_2_or_less() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-088 loads")
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .memory(1)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    r.place_on_field(0, ID, Some(0));
    r.game.enqueue_triggered(
        EffectTiming::StartOfYourTurn,
        TriggerSource::PlayerBattleArea(0),
    );
    r.game.drain_effect_queue();
    assert_eq!(r.memory(), 3, "memory 1 -> set to 3");
}

#[test]
fn bt12_088_inherited_gives_2000_dp_and_gains_2_memory_on_security_check_at_10000_dp() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-088 loads")
        .add_card(mon("ALDA", "Aldamon", 8000))
        .add_card(mon("AGUNI", "Agunimon", 5000))
        .add_card(sec_tamer("SEC", "BlankTamer"))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &["SEC", "SEC"])
        .memory(3)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    // 8000 + 2000 (Takuya inherited) = 10000 DP -> gains 2 memory on security check!
    let alda = r.place_stack(0, &[ID, "ALDA"]);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(alda), Some(10000));

    let mem_before = r.memory();
    r.attack_player(alda, 1, false);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.memory(),
        mem_before + 2,
        "10000+ DP carrier gains 2 memory when checking opponent's security"
    );

    // 5000 + 2000 = 7000 DP (< 10000) -> does NOT gain 2 memory.
    let aguni = r.place_stack(0, &[ID, "AGUNI"]);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(aguni), Some(7000));

    let mem_before_low = r.memory();
    r.attack_player(aguni, 1, false);
    r.auto_resolve().unwrap();
    assert_eq!(
        r.memory(),
        mem_before_low,
        "carrier below 10000 DP must NOT gain 2 memory"
    );
}

#[test]
fn bt12_088_security_plays_self_free() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT12-088 loads")
        .add_card(mon("ATK", "Attacker", 6000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(1, &[ID])
        .memory(5)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);

    let atk = r.place_on_field(0, "ATK", Some(0));
    r.attack_player(atk, 1, false);
    r.auto_resolve().unwrap();

    assert!(r.game.players[1]
        .battle_area
        .iter()
        .any(|p| p.top_card().card_id(&r.game.card_data) == ID));
}
