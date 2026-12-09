//! BT16-052 Hagurumon (X Antibody) — Digimon, Lv.3, Black, DP 2000, Cost 3.
//!
//! Printed text (data/card_bundles/BT16-052.md):
//!   [Digivolve] [Hagurumon]: Cost 0
//!   [When Digivolving] You may play 1 [KoHagurumon] Token.
//!     (Digimon/Black/1000 DP/<Blocker> <Decoy (Black)> [Your Turn] This
//!     Digimon can't attack.)
//!   Inherited Effect: <Blocker>

#![allow(dead_code, unused_imports)]

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, Keyword, PlaySource};

const CARD_ID: &str = "BT16-052";

fn black_mon(id: &str, name: &str, level: u8) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(2000);
    c.play_cost = 3;
    c
}

fn setup() -> DebugRunner {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("BT16-052 YAML loads")
        .add_card(black_mon("HAGURU", "Hagurumon", 3))
        .add_card(black_mon("HOST4", "BlackFour", 4))
        .add_card(black_mon("FILL", "Filler", 3))
        .deck(0, &["FILL"; 6])
        .deck(1, &["FILL"; 6])
        .memory(5)
        .start()
}

#[test]
fn bt16_052_alt_digivolves_over_hagurumon_for_0_and_plays_kohagurumon_token() {
    let mut r = setup();
    let haguru = r.place_on_field(0, "HAGURU", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);
    let mem_before = r.memory();

    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, haguru.index as usize, PlaySource::ByHand));
    assert_eq!(mem_before - r.memory(), 0, "alt-digivolve over [Hagurumon] costs 0");

    assert!(r.pending_is_optional(), "[When Digivolving] You may play 1 [KoHagurumon] Token");
    r.accept_optional_trigger().expect("accept KoHagurumon Token play");
    r.auto_resolve().unwrap();

    assert_eq!(r.battle_area_size(0), 2, "KoHagurumon Token played");
    let token_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "TOKEN_KOHAGURUMON")
        .expect("TOKEN_KOHAGURUMON must be on battle area");
    let token_handle = r.perm_handle(0, token_idx);

    assert_eq!(r.effective_dp(token_handle), Some(1000));
    assert!(r.game.has_keyword(token_handle, Keyword::Blocker));
    assert!(r
        .game
        .has_keyword(token_handle, Keyword::Decoy(1u8 << CardColor::Black as u8)));

    // [Your Turn] KoHagurumon Token cannot attack even after summoning sickness passes.
    r.game.players[0].battle_area[token_idx].turn_played = 0;
    r.game.turn_count = 2;
    r.set_phase(digimon_engine::enums::GamePhase::Main);
    r.game.tick_declarative_effects();
    let mask = digimon_engine::action::build_action_mask(&r.game, 0);
    let atk_act = digimon_engine::action::space::encode_attack(
        token_handle.index as u16,
        digimon_engine::action::space::SECURITY_TARGET,
    ) as usize;
    assert!(
        mask[atk_act] < 0.5,
        "[Your Turn] KoHagurumon Token can't attack"
    );
}

#[test]
fn bt16_052_when_digivolving_decline_plays_no_token_and_inherited_grants_blocker() {
    let mut r = setup();
    let haguru = r.place_on_field(0, "HAGURU", Some(0));
    let hand_idx = r.add_to_hand(0, CARD_ID);

    assert!(r
        .game
        .digivolve_from_hand(0, hand_idx, haguru.index as usize, PlaySource::ByHand));
    r.decline_optional_trigger().expect("decline token play");
    r.auto_resolve().unwrap();
    assert_eq!(r.battle_area_size(0), 1, "declining plays no token");

    // Inherited <Blocker>.
    let host = r.place_stack(0, &[CARD_ID, "HOST4"]);
    r.game.tick_declarative_effects();
    assert!(
        r.game.has_keyword(host, Keyword::Blocker),
        "BT16-052 inherited effect grants <Blocker>"
    );
}
