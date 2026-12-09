//! BT24-048 Deramon — Digimon, Lv.5, Green, DP 6000, Cost 6.
//! Traits: Avian. Form: Ultimate. Attribute: Data.
//!
//! Printed text (data/card_bundles/BT24-048.md):
//!   ＜Blocker＞
//!   [On Play] [When Digivolving] You may hatch in your breeding area. Then, 1
//!     of your Digimon with [Avian] or [Bird] in any of its traits in the
//!     breeding area may digivolve into a level 5 or lower Digimon card with
//!     [Avian] or [Bird] in any of its traits in the hand without paying the
//!     cost.
//!   Inherited: [All Turns] [Once Per Turn] When this Digimon deletes your
//!     opponent's Digimon in battle, it may unsuspend.

#![allow(dead_code, unused_imports)]

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::{CardData, EvoCost};
use digimon_engine::debug_runner::{
    make_test_card_with_level, make_test_egg, DebugRunner, DebugRunnerBuilder,
};
use digimon_engine::enums::{CardColor, CardKind, Keyword};
use digimon_engine::selection::SelectionKind;

const CARD_ID: &str = "BT24-048";

fn green_bird(id: &str, level: u8, dp: i32, traits: &[&str], from_lv: u8, evo_cost: u16) -> CardData {
    let mut c = make_test_card_with_level(id, id, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Green];
    c.dp = Some(dp);
    c.play_cost = level as u16;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c.evo_costs = vec![EvoCost {
        card_color: CardColor::Green as u8,
        level: from_lv,
        memory_cost: evo_cost,
    }];
    c
}

fn bird_egg() -> CardData {
    let mut e = make_test_egg("EGG-BIRD", "Fluffymon");
    e.colors = vec![CardColor::Green];
    e.level = Some(2);
    e.traits = vec!["Bird".to_string()];
    e
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT24-048 compiles")
        .add_card(bird_egg())
        .add_card(green_bird("BIRD-LV3", 3, 2000, &["Avian"], 2, 0))
        .add_card(green_bird("BIRD-LV6", 6, 11000, &["Avian"], 5, 3))
        .add_card(green_bird("HOST-LV6", 6, 11000, &["Avian"], 5, 3))
        .add_card(green_bird("OPP-WEAK", 3, 1000, &[], 2, 0))
        .add_card(green_bird("FILLER", 3, 2000, &[], 2, 0))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt24_048_has_blocker() {
    let mut r = base().memory(5).start();
    let d = r.place_on_field(0, CARD_ID, Some(0));
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(d, Keyword::Blocker));
}

#[test]
fn bt24_048_on_play_hatches_and_digivolves_bird_in_breeding_free() {
    let mut r = base()
        .digitama(0, &["EGG-BIRD"])
        .hand(0, &["BIRD-LV3"])
        .memory(3)
        .start();
    let deramon = r.place_on_field(0, CARD_ID, Some(0));
    r.fire_on_play(0, deramon.index as usize);

    // Choice 1: Hatch vs Don't hatch
    assert_eq!(r.pending_kind(), Some(SelectionKind::EffectChoice));
    r.execute_branch(0).expect("choose Hatch");
    assert!(
        r.game.players[0].breeding_area.is_some(),
        "egg hatched into breeding area"
    );

    // Choice 2: Select breeding Digimon to digivolve
    let breed_view = r.pending_selection_view().expect("breeding digivolve pick");
    let breed_act = *breed_view
        .valid_action_ids
        .iter()
        .find(|&&a| a != PASS)
        .expect("breeding Bird eligible");
    r.execute_action(0, breed_act).unwrap();

    // Choice 3: Choose Lv.3 Avian from hand
    r.choose_prompt_card("BIRD-LV3", None).unwrap();
    let _ = r.auto_resolve();

    let breeding = r.game.players[0]
        .breeding_area
        .as_ref()
        .expect("breeding still occupied");
    assert_eq!(
        breeding.top_card().card_id(&r.game.card_data),
        "BIRD-LV3",
        "breeding Bird digivolved into BIRD-LV3"
    );
    assert_eq!(r.memory(), 3, "digivolve was free");
}

#[test]
fn bt24_048_inherited_battle_deletion_unsuspends_host() {
    let mut r = base().memory(5).start();
    let host = r.place_stack(0, &[CARD_ID, "HOST-LV6"]);
    let opp = r.place_on_field(1, "OPP-WEAK", Some(0));
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;

    r.battle_digimon(host, opp);
    // Optional unsuspend trigger: accept it.
    if r.pending_selection().is_some() {
        let _ = r.accept_optional_trigger();
    }
    let _ = r.auto_resolve();
    assert!(
        !r.game.players[0].battle_area[host.index as usize].is_suspended,
        "inherited effect unsuspends host after deleting opponent Digimon in battle"
    );
}
