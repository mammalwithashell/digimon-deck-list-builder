//! EX11-004 Kapurimon — Digi-Egg, Lv.2, Black, Cost 0 (Lesser, LIBERATOR).
//!
//! Printed (official Bandai DB bundle + DCGO EX11_004.cs):
//! Inherited Effect [Your Turn] [Once Per Turn] When face-up cards are added
//! to your opponent's security stack, <Draw 1>.
//!
//! Official Q&A: triggers both when a face-up card is placed in the opponent's
//! security stack AND when a face-down card in the opponent's security stack
//! is flipped face up.

use std::sync::Arc;

use digimon_engine::card_data::CardData;
use digimon_engine::card_source::CardHandle;
use digimon_engine::debug_runner::{make_test_card, DebugRunner, DebugRunnerBuilder};
use digimon_engine::effect::{CardEffect, Effect};
use digimon_engine::enums::{CardColor, CardKind, CardSourceRef, GamePhase, StackPosition};

const ID: &str = "EX11-004";

fn digimon(id: &str) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.level = Some(3);
    c.dp = Some(3000);
    c.play_cost = 3;
    c
}

/// Test effect that places the first card of `target_player`'s hand on the
/// bottom of `target_player`'s security stack with the chosen orientation.
struct PlaceInTargetSecurity {
    target_player: u8,
    face_up: bool,
}
impl CardEffect for PlaceInTargetSecurity {
    fn effects(&self, card: CardHandle) -> Vec<Effect> {
        let target_player = self.target_player;
        let face_up = self.face_up;
        vec![Effect::on_play(card)
            .name("test placer: place hand card into target player's security")
            .process(move |ctx| {
                assert!(ctx.place_on_security(
                    target_player,
                    CardSourceRef::Hand(target_player, 0),
                    StackPosition::Bottom,
                    face_up,
                ));
            })
            .build()]
    }
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-004 YAML loads")
        .add_card(digimon("HOST"))
        .add_card(digimon("PLACER"))
        .add_card(digimon("SEC-CARD"))
        .add_card(digimon("F"))
        .deck(0, &["F"; 12])
        .deck(1, &["F"; 12])
        .memory(10)
}

#[test]
fn ex11_004_draws_1_when_opponent_security_flipped_face_up_on_your_turn() {
    // Pair EX11-004 with EX11-037 Espimon: Espimon flips opponent's top
    // face-down security card face up, triggering Kapurimon's inherited draw.
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX11-004 YAML loads")
        .dsl_card("EX11-037")
        .expect("EX11-037 YAML loads")
        .add_card(digimon("HOST"))
        .add_card(digimon("SEC-1"))
        .add_card(digimon("F"))
        .security(1, &["SEC-1"])
        .hand(0, &["EX11-037"])
        .deck(0, &["F"; 10])
        .deck(1, &["F"; 10])
        .memory(10)
        .start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.turn_player_idx = 0;
    r.game.current_phase = GamePhase::Main;

    r.place_stack(0, &[ID, "HOST"]);
    r.play(0, 0).expect("Espimon plays");
    r.auto_resolve().expect("resolve flip + Kapurimon draw");

    let sec_idx = r.game.players[1].security[0].card_index;
    assert!(r.game.players[1].face_up_security.contains(&sec_idx));
    assert_eq!(
        r.hand_size(0),
        1,
        "Kapurimon must draw 1 when opponent's security is flipped face up on your turn"
    );
}

#[test]
fn ex11_004_draws_1_on_opponent_face_up_placement_and_respects_opt() {
    let mut r = builder().hand(1, &["SEC-CARD", "SEC-CARD"]).start();
    r.skip_mulligan();
    r.game.turn_count = 1;
    r.game.turn_player_idx = 0;

    r.place_stack(0, &[ID, "HOST"]);
    r.register_effect(
        "PLACER",
        Arc::new(PlaceInTargetSecurity {
            target_player: 1,
            face_up: true,
        }),
    );

    let p1 = r.place_on_field(0, "PLACER", Some(0));
    r.game.fire_on_play(0, p1.index as usize);
    assert_eq!(r.hand_size(0), 1, "first face-up placement in opponent security draws 1");

    // Second face-up placement in opponent security same turn -> OPT blocks second draw.
    let p2 = r.place_on_field(0, "PLACER", Some(0));
    r.game.fire_on_play(0, p2.index as usize);
    assert_eq!(r.hand_size(0), 1, "OPT prevents a second draw in the same turn");
}

#[test]
fn ex11_004_ignores_face_down_placement_own_security_and_opponents_turn() {
    // 1. Face-down placement into opponent's security does NOT trigger.
    let mut r_down = builder().hand(1, &["SEC-CARD"]).start();
    r_down.skip_mulligan();
    r_down.game.turn_count = 1;
    r_down.game.turn_player_idx = 0;
    r_down.place_stack(0, &[ID, "HOST"]);
    r_down.register_effect(
        "PLACER",
        Arc::new(PlaceInTargetSecurity {
            target_player: 1,
            face_up: false,
        }),
    );
    let p_down = r_down.place_on_field(0, "PLACER", Some(0));
    r_down.game.fire_on_play(0, p_down.index as usize);
    assert_eq!(r_down.hand_size(0), 0, "face-down placement must not trigger Kapurimon");

    // 2. Face-up placement into YOUR OWN security does NOT trigger.
    let mut r_own = builder().hand(0, &["SEC-CARD"]).start();
    r_own.skip_mulligan();
    r_own.game.turn_count = 1;
    r_own.game.turn_player_idx = 0;
    r_own.place_stack(0, &[ID, "HOST"]);
    r_own.register_effect(
        "PLACER",
        Arc::new(PlaceInTargetSecurity {
            target_player: 0,
            face_up: true,
        }),
    );
    let p_own = r_own.place_on_field(0, "PLACER", Some(0));
    r_own.game.fire_on_play(0, p_own.index as usize);
    assert_eq!(r_own.hand_size(0), 0, "own security face-up placement must not trigger Kapurimon");

    // 3. Face-up placement into opponent's security on OPPONENT'S turn does NOT trigger.
    let mut r_opp_turn = builder().hand(1, &["SEC-CARD"]).start();
    r_opp_turn.skip_mulligan();
    r_opp_turn.game.turn_count = 1;
    r_opp_turn.game.turn_player_idx = 1;
    r_opp_turn.place_stack(0, &[ID, "HOST"]);
    r_opp_turn.register_effect(
        "PLACER",
        Arc::new(PlaceInTargetSecurity {
            target_player: 1,
            face_up: true,
        }),
    );
    let p_opp = r_opp_turn.place_on_field(1, "PLACER", Some(0));
    r_opp_turn.game.fire_on_play(1, p_opp.index as usize);
    assert_eq!(
        r_opp_turn.hand_size(0),
        0,
        "[Your Turn] gate must block triggers on opponent's turn"
    );
}
