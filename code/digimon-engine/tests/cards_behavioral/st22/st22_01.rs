//! ST22-01 Viximon — Digi-Egg, Lv.2, Yellow, Cost 0.
//!
//! Printed text (official Bandai DB — data/card_bundles/ST22-01.md):
//!   Inherited Effect:
//!   [Your Turn] [Once Per Turn] When you use Option cards with the
//!   [Onmyōjutsu] or [Plug-In] trait, this Digimon may digivolve into a
//!   Digimon card with [Kyubimon], [Taomon] or [Sakuyamon] in its name in the
//!   hand with the digivolution cost reduced by 3.

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase};
use digimon_engine::selection::OptionPlayResult;

fn digimon(id: &str, name: &str, color: CardColor, level: u8) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![color];
    c.level = Some(level);
    c.play_cost = 3;
    c.dp = Some(2000);
    c
}

fn tamer(id: &str, color: CardColor) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Tamer;
    c.colors = vec![color];
    c.level = None;
    c.dp = None;
    c.play_cost = 3;
    c
}

#[test]
fn st22_01_inherited_digivolves_into_kyubimon_on_plugin_use_with_cost_minus_3() {
    let mut r = DebugRunner::builder()
        .dsl_card("ST22-01")
        .expect("ST22-01 YAML compiles")
        .dsl_card("ST22-03")
        .expect("ST22-03 Kyubimon compiles")
        .dsl_card("ST22-09")
        .expect("ST22-09 High-Speed Plug-In H compiles")
        .add_card(digimon("RENA", "Renamon", CardColor::Yellow, 3))
        .add_card(tamer("TAMER", CardColor::Yellow))
        .add_card(digimon("PAD", "Pad", CardColor::Yellow, 3))
        .hand(0, &["ST22-09", "ST22-03"])
        .deck(0, &["PAD"; 8])
        .deck(1, &["PAD"; 8])
        .memory(6)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r.set_turn(3);

    let stack = r.place_stack(0, &["ST22-01", "RENA"]);
    r.place_on_field(0, "TAMER", Some(0));

    // Use ST22-09 (cost 3, Plug-In trait); decline link (no opp Digimon so lock skips).
    assert_eq!(r.game.play_option_from_hand(0, 0), OptionPlayResult::Pending);
    r.decline_prompt().expect("decline ST22-09 free link");

    // Memory is now 6 - 3 = 3. Viximon inherited triggers on Plug-In use.
    r.choose_prompt_card("ST22-03", None)
        .expect("digivolve into ST22-03 Kyubimon for max(0, 2 - 3) = 0");
    let _ = r.auto_resolve();

    assert_eq!(
        r.game.players[0].battle_area[stack.index as usize]
            .top_card()
            .card_id(&r.game.card_data),
        "ST22-03",
        "stack must have digivolved into ST22-03 Kyubimon"
    );
    assert_eq!(r.memory(), 3, "digivolution cost (2 - 3) must be 0");
}
