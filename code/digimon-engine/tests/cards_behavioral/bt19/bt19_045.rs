use digimon_dsl::compiled::{CompiledAltPathKind, CompiledCost};
use digimon_engine::action::space::encode_digivolve;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};

const CARD_ID: &str = "BT19-045";

fn digimon(id: &str, name: &str, level: u8, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    let mut rb_lv4 = digimon("RB-LV4", "Waspmon", 4, 5000, &["Cyborg", "Royal Base"]);
    rb_lv4.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 3,
    }];
    let mut plain_lv4 = digimon("PLAIN-LV4", "Kabuterimon", 4, 5000, &["Insectoid"]);
    plain_lv4.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: 3,
        memory_cost: 3,
    }];

    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT19-045 YAML loads")
        .add_card(rb_lv4)
        .add_card(plain_lv4)
        .deck(0, &["PLAIN-LV4"; 6])
        .deck(1, &["PLAIN-LV4"; 6])
        .memory(5)
}

#[test]
fn bt19_045_metadata_and_alt_digivolve_paths() {
    let r = builder().start();
    let compiled = r.compiled_card(CARD_ID).expect("BT19-045 compiled");
    assert_eq!(
        (compiled.level, compiled.dp, compiled.cost),
        (Some(3), Some(1000), Some(3))
    );
    let paths: Vec<_> = compiled
        .alt_paths
        .iter()
        .filter(|p| p.kind == CompiledAltPathKind::Digivolve)
        .collect();
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().any(|p| p.cost == Some(CompiledCost::Literal(0))));
}

#[test]
fn bt19_045_security_aura_buffs_royal_base_only_when_face_up() {
    let mut r = builder().security(0, &[CARD_ID]).start();
    r.skip_mulligan();
    let rb = r.place_on_field(0, "RB-LV4", Some(0));
    let plain = r.place_on_field(0, "PLAIN-LV4", Some(0));

    // Face-down security must NOT apply the aura.
    assert_eq!(r.effective_dp(rb), Some(5000));
    assert_eq!(r.effective_dp(plain), Some(5000));

    // Face-up security buffs Royal Base on both turns.
    let sec_idx = r.game.players[0].security[0].card_index;
    r.game.players[0].face_up_security.insert(sec_idx);
    r.game.tick_declarative_effects();
    assert_eq!(r.effective_dp(rb), Some(6000));
    assert_eq!(r.effective_dp(plain), Some(5000));

    r.end_turn();
    assert_eq!(r.effective_dp(rb), Some(6000));
}

#[test]
fn bt19_045_your_turn_reduces_digivolution_cost_into_royal_base_by_one() {
    let mut r = builder().hand(0, &["RB-LV4"]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);
    let funbee = r.place_on_field(0, CARD_ID, Some(0));
    let mem_before = r.memory();

    let action = encode_digivolve(0, funbee.index as u16);
    r.game.decode_action(action, 0);
    r.auto_resolve().expect("finish digivolve");

    // Printed cost 3 reduced by 1 -> pays 2.
    assert_eq!(r.memory(), mem_before - 2);

    // Non-Royal-Base does NOT get reduced (pays full 3).
    let mut r2 = builder().hand(0, &["PLAIN-LV4"]).start();
    r2.skip_mulligan();
    r2.set_phase(GamePhase::Main);
    let funbee2 = r2.place_on_field(0, CARD_ID, Some(0));
    let mem_before2 = r2.memory();

    let action2 = encode_digivolve(0, funbee2.index as u16);
    r2.game.decode_action(action2, 0);
    r2.auto_resolve().expect("finish digivolve");

    assert_eq!(r2.memory(), mem_before2 - 3);
}

#[test]
fn bt19_045_inherited_grants_plus_1000_dp_all_turns() {
    let mut r = builder().start();
    r.skip_mulligan();
    let stack = r.place_stack(0, &[CARD_ID, "PLAIN-LV4"]);
    assert_eq!(r.effective_dp(stack), Some(6000));
    r.end_turn();
    assert_eq!(r.effective_dp(stack), Some(6000));
}
