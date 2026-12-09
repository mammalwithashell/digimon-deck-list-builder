//! P-183 Gaiomon behavioral tests (synthetic boards only).
//! - (Rule) Name: Also treated as having [Greymon].
//! - <Reboot>, <Blocker>
//! - [When Digivolving] Until your opponent's turn ends, 1 of your opponent's
//!   Digimon gains "[Start of Your Main Phase] This Digimon attacks." Then,
//!   this Digimon may attack.
//! - [All Turns] [Once Per Turn] When attack targets change, trash your
//!   opponent's top security card.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::selection::TriggerSource;

const ID: &str = "P-183";

fn mon(id: &str, level: u8, color: CardColor, dp: i32) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.colors = vec![color];
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-183 loads")
        .add_card(mon("BLK-5", 5, CardColor::Black, 7000))
        .add_card(mon("OPP-4", 4, CardColor::Blue, 5000))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .security(0, &["FILLER"; 3])
        .security(1, &["FILLER"; 3])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_183_rule_name_greymon_and_keywords() {
    let mut r = base(&[]);
    let h = r.place_on_field(0, ID, Some(0));
    let data = r.game.card_data.iter().find(|d| d.card_id == ID).unwrap();
    assert!(
        data.also_treated_as.iter().any(|n| n.contains("Greymon")),
        "rule name must include Greymon"
    );
    assert!(
        !data.also_treated_as.iter().any(|n| n == "Greymon"),
        "rule name is 'having [Greymon]', not exact [Greymon]"
    );
    assert!(r.game.has_keyword(h, Keyword::Reboot));
    assert!(r.game.has_keyword(h, Keyword::Blocker));
}

#[test]
fn p_183_when_digivolving_grants_taunt_and_offers_optional_attack() {
    let mut r = base(&[ID]);
    let slot = r.place_on_field(0, "BLK-5", Some(0)).index as usize;
    let opp = r.place_on_field(1, "OPP-4", Some(0));

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    // Step 1: mandatory select opponent Digimon to gain "[Start of Your Main Phase] This Digimon attacks."
    let v1 = r.pending_selection_view().expect("taunt target prompt");
    assert!(!v1.is_optional);
    r.execute_action(0, v1.valid_action_ids[0]).unwrap();

    // Step 2: optional attack now ("Then, this Digimon may attack."). Decline it.
    let v2 = r.pending_selection_view().expect("may attack prompt");
    assert!(v2.is_optional);
    r.execute_action(0, PASS).unwrap();
    r.auto_resolve().unwrap();

    let _ = opp;
    // Pass to opponent's turn; Start of Opponent's Main Phase forces OPP-4 to attack.
    r.end_turn();
    r.game.enter_main_phase();
    let v_force = r
        .pending_selection_view()
        .expect("opponent Digimon must be forced to attack at Start of Main Phase");
    assert_eq!(v_force.selecting_player, 1);
    assert!(!v_force.is_optional);
}

#[test]
fn p_183_all_turns_opt_trashes_opponent_top_security_when_attack_target_changes() {
    let mut r = base(&[]);
    let gaio = r.place_on_field(0, ID, Some(0));
    let opp = r.place_on_field(1, "OPP-4", Some(0));
    let opp_card = r.top_card(opp);
    let _ = gaio;
    let sec_before = r.security_count(1);

    let trigger = TriggerSource::EventObserved {
        player: 1,
        permanent: opp,
        card: opp_card,
        effect_initiated: false,
    };
    r.game
        .enqueue_triggered(EffectTiming::OnAttackTargetChange, trigger.clone());
    r.game.drain_effect_queue();
    assert_eq!(
        r.security_count(1),
        sec_before - 1,
        "opponent's top security card trashed"
    );

    // Second trigger same turn must be blocked by OPT.
    r.game
        .enqueue_triggered(EffectTiming::OnAttackTargetChange, trigger);
    r.game.drain_effect_queue();
    assert_eq!(
        r.security_count(1),
        sec_before - 1,
        "OPT blocks second security trash in same turn"
    );
}
