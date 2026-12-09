//! EX10-008 MetalGreymon — Digimon, Lv.5, Red/Black, 7000 DP, Cost 7.
//!
//! <Reboot>
//! [On Play] [When Digivolving] Give 1 of your opponent's Digimon <Collision>
//! and "[Start of Your Main Phase] This Digimon attacks." until their turn ends.
//! Inherited: [Opponent's Turn] [Once Per Turn] When attack targets change, if
//! this Digimon has [Greymon] in its name, trash your opponent's top security card.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, EffectTiming, GamePhase, Keyword, PlaySource};
use digimon_engine::permanent::PermanentHandle;
use digimon_engine::selection::{AttackTarget, TriggerSource};
use digimon_engine::AttackTargetChangeReason;

fn make_mon(id: &str, name: &str, level: u8, color: CardColor) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(6000);
    c.play_cost = 5;
    c.colors = vec![color];
    c
}

fn setup() -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card("EX10-008")
        .expect("EX10-008 YAML compiles")
        .add_card(make_mon("GREY4", "Greymon", 4, CardColor::Blue))
        .add_card(make_mon("RED4", "Red4", 4, CardColor::Red))
        .add_card(make_mon("BLK4", "Black4", 4, CardColor::Black))
        .add_card(make_mon("WARGREY", "WarGreymon", 6, CardColor::Red))
        .add_card(make_mon("NON-GREY", "Garurumon", 6, CardColor::Blue))
        .add_card(make_mon("OPP-A", "OppA", 4, CardColor::Yellow))
        .add_card(make_mon("PAD", "Pad", 3, CardColor::Red))
        .deck(0, &["PAD"; 15])
        .deck(1, &["PAD"; 15])
        .security(1, &["PAD"; 4])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);
    r
}

fn fire_target_change(
    r: &mut DebugRunner,
    attacker: PermanentHandle,
    old_target: AttackTarget,
    new_target: AttackTarget,
) {
    let card = r.game.players[attacker.player as usize].battle_area[attacker.index as usize]
        .top_card()
        .handle();
    r.game.enqueue_triggered(
        EffectTiming::OnAttackTargetChange,
        TriggerSource::AttackTargetChanged {
            player: attacker.player,
            attacker,
            card,
            old_target,
            new_target,
            reason: AttackTargetChangeReason::EffectRedirect(None),
        },
    );
    r.game.drain_effect_queue();
}

#[test]
fn ex10_008_has_reboot_and_alt_digivolve_from_lv4_greymon_for_3() {
    let mut r = setup();
    let base = r.place_on_field(0, "GREY4", Some(0));
    let idx = r.add_to_hand(0, "EX10-008");
    assert!(r
        .game
        .digivolve_from_hand(0, idx, base.index as usize, PlaySource::ByDigivolve));
    assert_eq!(r.memory(), 7, "Lv.4 Greymon alt-path costs 3");
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(base, Keyword::Reboot));
}

#[test]
fn ex10_008_on_play_grants_collision_and_start_of_main_forced_attack() {
    let mut r = setup();
    let opp = r.place_on_field(1, "OPP-A", Some(0));
    let me = r.place_on_field(0, "EX10-008", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::OnPlay, TriggerSource::Permanent(me));
    r.game.drain_effect_queue();
    let v = r.pending_selection_view().expect("select opp Digimon");
    r.execute_action(v.selecting_player, v.valid_action_ids[0])
        .expect("select target");

    assert!(r.game.has_keyword(opp, Keyword::Collision));
    assert!(
        !r.game
            .modifiers
            .granted_triggered_for_timing(opp, EffectTiming::StartOfYourMainPhase)
            .is_empty(),
        "opponent Digimon must receive StartOfYourMainPhase forced-attack effect"
    );
}

#[test]
fn ex10_008_inherited_trashes_opp_top_security_on_opp_turn_when_greymon() {
    let mut r = setup();
    let carrier = r.place_stack(0, &["EX10-008", "WARGREY"]);
    let attacker = r.place_on_field(1, "OPP-A", Some(0));
    let sec_before = r.security_count(1);

    // Your turn: must not fire.
    fire_target_change(
        &mut r,
        attacker,
        AttackTarget::Player(0),
        AttackTarget::Digimon(carrier),
    );
    assert_eq!(r.security_count(1), sec_before, "inactive on your turn");

    // Opponent's turn: fires once, OPT blocks second.
    r.end_turn();
    fire_target_change(
        &mut r,
        attacker,
        AttackTarget::Player(0),
        AttackTarget::Digimon(carrier),
    );
    assert_eq!(r.security_count(1), sec_before - 1);

    fire_target_change(
        &mut r,
        attacker,
        AttackTarget::Digimon(carrier),
        AttackTarget::Player(0),
    );
    assert_eq!(r.security_count(1), sec_before - 1, "OPT blocks second");
}

#[test]
fn ex10_008_inherited_does_not_fire_if_carrier_not_greymon() {
    let mut r = setup();
    let carrier = r.place_stack(0, &["EX10-008", "NON-GREY"]);
    let attacker = r.place_on_field(1, "OPP-A", Some(0));
    let sec_before = r.security_count(1);

    r.end_turn();
    fire_target_change(
        &mut r,
        attacker,
        AttackTarget::Player(0),
        AttackTarget::Digimon(carrier),
    );
    assert_eq!(r.security_count(1), sec_before);
}
