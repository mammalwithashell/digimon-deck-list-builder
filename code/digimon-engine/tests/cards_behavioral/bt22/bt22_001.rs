//! BT22-001 Puyoyomon — Digi-Egg, Lv.2, Blue, Cost 0 (Lesser, LIBERATOR).
//!
//! Printed text (official Bandai DB bundle data/card_bundles/BT22-001.md):
//!   Inherited Effect: [Your Turn] [Once Per Turn] When effects place Digimon
//!   cards with [Aqua] or [Sea Animal] in any of their traits in this
//!   Digimon's digivolution cards, <Draw 1>.

#![allow(dead_code, unused_imports, unused_variables, unused_mut)]

use std::sync::Arc;

use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardHandle;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, CardSourceRef, PlayerId};
use digimon_engine::permanent::PermanentHandle;

const ID: &str = "BT22-001";

fn digimon(id: &str, level: u8, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Blue];
    c.level = Some(level);
    c.dp = Some(3000);
    c.play_cost = 3;
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn aqua_option(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Option;
    c.colors = vec![CardColor::Blue];
    c.level = None;
    c.dp = None;
    c.play_cost = 2;
    c.traits = vec!["Aquatic".to_string()];
    c
}

struct PlaceHandUnder {
    target: PermanentHandle,
}
impl CardEffect for PlaceHandUnder {
    fn effects(&self, card: CardHandle) -> Vec<Effect> {
        let target = self.target;
        vec![Effect::on_play(card)
            .name("test placer: tuck hand[0] under target")
            .process(move |ctx| {
                let ok = ctx.place_as_bottom_source(CardSourceRef::Hand(ctx.player, 0), target, false);
                assert!(ok, "placement must succeed");
            })
            .build()]
    }
}

fn base() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("BT22-001 YAML loads from embedded pack")
        .add_card(digimon("HOST", 3, &["Aquatic"]))
        .add_card(digimon("OTHER-HOST", 3, &["Aquatic"]))
        .add_card(digimon("PLACER", 3, &["Beast"]))
        .add_card(digimon("AQUATIC-DIGI", 3, &["Aquatic"]))
        .add_card(digimon("SEA-ANIMAL-DIGI", 3, &["Sea Animal"]))
        .add_card(digimon("PLAIN-DIGI", 3, &["Beast"]))
        .add_card(aqua_option("AQUA-OPT"))
        .add_card(digimon("FILL", 3, &["Beast"]))
        .deck(0, &["FILL"; 10])
        .deck(1, &["FILL"; 10])
        .memory(5)
}

fn tuck(r: &mut DebugRunner, player: PlayerId, target: PermanentHandle) {
    r.register_effect("PLACER", Arc::new(PlaceHandUnder { target }));
    let placer = r.place_on_field(player, "PLACER", Some(0));
    r.game.fire_on_play(player, placer.index as usize);
}

#[test]
fn bt22_001_aqua_or_sea_animal_digimon_placed_draws_1_and_respects_opt() {
    for placed in ["AQUATIC-DIGI", "SEA-ANIMAL-DIGI"] {
        let mut r = base().hand(0, &[placed, placed]).start();
        r.game.turn_count = 1;
        r.game.turn_player_idx = 0;
        let host = r.place_stack(0, &[ID, "HOST"]);
        let deck_before = r.deck_size(0);

        tuck(&mut r, 0, host);
        assert_eq!(
            r.deck_size(0),
            deck_before - 1,
            "{placed}: placing Aqua/Sea Animal Digimon under host must draw 1"
        );

        // Second placement same turn must be blocked by [Once Per Turn].
        tuck(&mut r, 0, host);
        assert_eq!(
            r.deck_size(0),
            deck_before - 1,
            "{placed}: OPT must prevent drawing a second time in the same turn"
        );
    }
}

#[test]
fn bt22_001_non_matching_card_or_other_host_or_opponents_turn_does_not_draw() {
    // Non-matching trait Digimon and Aquatic Option must not trigger.
    for placed in ["PLAIN-DIGI", "AQUA-OPT"] {
        let mut r = base().hand(0, &[placed]).start();
        r.game.turn_count = 1;
        r.game.turn_player_idx = 0;
        let host = r.place_stack(0, &[ID, "HOST"]);
        let deck_before = r.deck_size(0);
        tuck(&mut r, 0, host);
        assert_eq!(r.deck_size(0), deck_before, "{placed} must not trigger Draw 1");
    }

    // Placement under a DIFFERENT Digimon must not trigger.
    let mut r = base().hand(0, &["AQUATIC-DIGI"]).start();
    r.game.turn_count = 1;
    r.game.turn_player_idx = 0;
    let _host = r.place_stack(0, &[ID, "HOST"]);
    let other = r.place_on_field(0, "OTHER-HOST", Some(0));
    let deck_before = r.deck_size(0);
    tuck(&mut r, 0, other);
    assert_eq!(r.deck_size(0), deck_before, "other Digimon must not trigger");

    // Opponent's turn must not trigger ([Your Turn]).
    let mut r = base().hand(0, &["AQUATIC-DIGI"]).start();
    r.game.turn_count = 1;
    r.game.turn_player_idx = 1;
    let host = r.place_stack(0, &[ID, "HOST"]);
    let deck_before = r.deck_size(0);
    tuck(&mut r, 0, host);
    assert_eq!(r.deck_size(0), deck_before, "inactive on opponent's turn");
}
