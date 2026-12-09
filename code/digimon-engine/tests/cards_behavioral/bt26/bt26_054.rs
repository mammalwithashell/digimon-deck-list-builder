//! BT26-054 Andromon — Digimon, Lv.5, Black/Yellow, DP 7000, Cost 7.
//! Traits: Cyborg, CS. Form: Ultimate. Attribute: Vaccine.
//!
//! Printed text (data/card_bundles/BT26-054.md):
//!   [Digivolve] Lv.4 w/[CS] trait: Cost 3.
//!   [On Play] [When Digivolving] You may play 1 [CS] trait Tamer card from your
//!     hand without paying the cost. This effect can't play cards with the same
//!     name as any of your Tamers.
//!   [All Turns] [Once Per Turn] When effects place [CS] trait Digimon cards in
//!     this Digimon's digivolution cards, this Digimon may digivolve into a [CS]
//!     trait Digimon card in the hand without paying the cost.
//!   Inherited: [Opponent's Turn] [Once Per Turn] When one of your opponent's
//!     Digimon attacks, you may change the attack target to this Digimon.

#![allow(dead_code, unused_imports)]

use super::support::*;
use digimon_engine::debug_runner::{DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, EffectTiming};
use digimon_engine::selection::AttackTarget;

const CARD_ID: &str = "BT26-054";

const PLACE_UNDER_YAML: &str = r#"
card: T-PLACECS
name: PlaceCs
kind: digimon
level: 3
color: [black]
cost: 3
dp: 3000
traits: [CS]
effects:
  - when: on_play
    summary: "[On Play] Place 1 [CS] Digimon from hand under 1 of your Digimon"
    process:
      - select_hand:
          of: you
          bind_as: card
          optional: false
          filter: { kind: digimon, trait_has: CS }
          prompt: "Pick CS card"
      - select_own_permanent:
          optional: false
          bind_as: host
          filter: { kind: digimon }
          prompt: "Pick host"
      - place_as_bottom_source:
          source: card
          target: host
"#;

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT26-054 compiles")
        .from_dsl_yaml(PLACE_UNDER_YAML)
        .expect("T-PLACECS compiles")
        .add_card(tamer("CS-TAMER-A", "Ami Aiba", CardColor::Black, &["CS"]))
        .add_card(tamer("CS-TAMER-B", "Takumi Aiba", CardColor::Yellow, &["CS"]))
        .add_card(digimon("CS-FUEL", "CsFuel", CardColor::Black, 3, 3, &["CS"]))
        .add_card(digimon_evo(
            "CS-LV6",
            "HiAndromon",
            CardColor::Black,
            6,
            12,
            &["CS"],
            5,
            4,
        ))
        .add_card(digimon("OPP-ATK", "OppAtk", CardColor::Red, 5, 7, &[]))
        .add_card(filler("FILLER"))
        .deck(0, &["FILLER"; 6])
        .deck(1, &["FILLER"; 6])
}

#[test]
fn bt26_054_on_play_plays_cs_tamer_free_excluding_duplicate_names() {
    let mut r = base()
        .hand(0, &["CS-TAMER-A", "CS-TAMER-B"])
        .memory(2)
        .start();
    r.place_on_field(0, "CS-TAMER-A", Some(0));
    let andro = r.place_on_field(0, CARD_ID, Some(0));

    r.fire_on_play(0, andro.index as usize);
    let candidates: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(
        candidates,
        vec!["CS-TAMER-B".to_string()],
        "duplicate Tamer name CS-TAMER-A must be excluded"
    );
    pick_hand(&mut r, 0, "CS-TAMER-B");
    drain_first(&mut r);

    assert!(field_ids(&r, 0).contains(&"CS-TAMER-B".to_string()));
    assert_eq!(r.memory(), 2);
}

#[test]
fn bt26_054_all_turns_digivolves_free_when_effect_places_cs_digimon_under_it() {
    let mut r = base()
        .hand(0, &["CS-FUEL", "CS-LV6"])
        .memory(1)
        .start();
    let andro = r.place_on_field(0, CARD_ID, Some(0));
    let placer = r.place_on_field(0, "T-PLACECS", Some(0));

    r.fire_on_play(0, placer.index as usize);
    pick_hand(&mut r, 0, "CS-FUEL");
    pick_side_field(&mut r, 0, andro);
    // Andromon's [All Turns] triggers and offers CS-LV6 from hand.
    pick_hand(&mut r, 0, "CS-LV6");
    drain_first(&mut r);

    assert_eq!(top_id(&r, andro), "CS-LV6");
    assert_eq!(r.memory(), 1, "digivolved without paying the cost");
}

#[test]
fn bt26_054_inherited_opponent_attack_redirects_to_this_digimon() {
    let mut r = base().security(0, &["FILLER"]).memory(5).start();
    r.set_first_player(1);
    let host = r.place_stack(0, &[CARD_ID, "CS-LV6"]);
    let opp = r.place_on_field(1, "OPP-ATK", Some(0));

    r.attack_player(opp, 0, false);
    // Defender (P0) receives optional redirect trigger; accepting redirects 7000 DP OPP-ATK into 12000 DP host.
    assert!(r.pending_selection().is_some());
    r.accept_optional_trigger().expect("accept redirect to this Digimon");
    let _ = r.auto_resolve();
    let _ = host;
    assert_eq!(r.security_count(0), 1, "redirected attack never checked P0 security");
    assert_eq!(r.battle_area_size(1), 0, "7000 DP OPP-ATK deleted by 12000 DP host");
}
