//! P-216 WaruMonzaemon — Digimon, Lv.5, Black, DP 6000, Cost 6.
//! Traits: Puppet. Form: Ultimate. Attribute: Virus.
//!
//! Printed text (official Bandai DB & P-216 card image):
//!   <Blocker>
//!   [On Play] You may play 1 [Dark Masters] trait Digimon card from your hand
//!   without paying the cost. The Digimon this effect played can't digivolve and
//!   is deleted at turn end.
//!   [On Deletion] You may play 1 face-up [Dark Masters] trait Digimon card from
//!   your security stack without paying the cost. At the end of your turn, delete
//!   the Digimon this effect played.
//! Inherited Effect:
//!   <Blocker> (This Digimon can block in the blocker timing.)

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card_with_level, DebugRunner, DebugRunnerBuilder};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword, ModifierType};
use digimon_engine::replacement::ReplacementCause;

const CARD_ID: &str = "P-216";

fn digimon(id: &str, name: &str, level: u8, cost: u16, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.card_kind = CardKind::Digimon;
    c.colors = vec![CardColor::Black];
    c.play_cost = cost;
    c.dp = Some(dp);
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn builder() -> DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card(CARD_ID)
        .expect("P-216 YAML loads")
        .add_card(digimon(
            "DM-HAND",
            "Machinedramon",
            6,
            11,
            11000,
            &["Machine", "Dark Masters"],
        ))
        .add_card(digimon(
            "DM-SEC-UP",
            "Piedmon",
            6,
            11,
            11000,
            &["Wizard", "Dark Masters"],
        ))
        .add_card(digimon(
            "DM-SEC-DOWN",
            "Puppetmon",
            6,
            11,
            11000,
            &["Puppet", "Dark Masters"],
        ))
        .add_card(digimon("PLAIN", "Hagurumon", 3, 3, 2000, &["Machine"]))
        .deck(0, &["PLAIN"; 10])
        .deck(1, &["PLAIN"; 10])
        .memory(10)
}

#[test]
fn p_216_has_blocker_and_inherited_blocker() {
    let mut r = builder().start();
    r.skip_mulligan();
    let waru = r.place_on_field(0, CARD_ID, Some(0));
    assert!(r.game.has_keyword(waru, Keyword::Blocker));

    let carrier = r.place_stack(0, &[CARD_ID, "DM-HAND"]);
    assert!(r.game.has_keyword(carrier, Keyword::Blocker));
}

#[test]
fn p_216_on_play_plays_dark_masters_from_hand_cant_digivolve_and_deleted_at_turn_end() {
    let mut r = builder().hand(0, &[CARD_ID, "DM-HAND", "PLAIN"]).start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    r.play(0, 0).expect("play P-216 WaruMonzaemon");
    assert!(r.pending_is_optional(), "[On Play] must be optional");
    r.accept_optional_trigger()
        .expect("accept P-216 [On Play]");

    // Only [Dark Masters] Digimon in hand may be chosen.
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["DM-HAND".to_string()]);
    r.choose_prompt_card("DM-HAND", None)
        .expect("play DM-HAND free");
    r.auto_resolve().expect("finish P-216 [On Play]");

    let dm_idx = r.game.players[0]
        .battle_area
        .iter()
        .position(|p| p.top_card().card_id(&r.game.card_data) == "DM-HAND")
        .expect("DM-HAND entered battle area");
    let dm_handle = r.perm_handle(0, dm_idx);
    assert!(
        r.modifiers().has(dm_handle, ModifierType::CannotDigivolve),
        "Dark Masters played by P-216 [On Play] must not be able to digivolve"
    );

    // At turn end, the played Dark Masters is deleted while WaruMonzaemon stays.
    r.game.enter_main_phase();
    r.end_turn();
    let _ = r.auto_resolve();

    let field_ids: Vec<String> = r.game.players[0]
        .battle_area
        .iter()
        .map(|p| p.top_card().card_id(&r.game.card_data).to_string())
        .collect();
    assert!(field_ids.contains(&CARD_ID.to_string()));
    assert!(
        !field_ids.contains(&"DM-HAND".to_string()),
        "DM-HAND must be deleted at turn end"
    );
}

#[test]
fn p_216_on_deletion_plays_face_up_dark_masters_deleted_at_end_of_controllers_turn() {
    let mut r = builder()
        .security(0, &["DM-SEC-DOWN", "DM-SEC-UP"])
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    // Flip only DM-SEC-UP face up.
    let up_idx = r.game.players[0]
        .security
        .iter()
        .find(|c| c.card_id(&r.game.card_data) == "DM-SEC-UP")
        .expect("DM-SEC-UP in security")
        .card_index;
    r.game.players[0].face_up_security.insert(up_idx);

    let waru = r.place_on_field(0, CARD_ID, Some(0));

    // Advance to P1's (opponent's) turn before deleting P-216.
    r.pass_turn();
    let _ = r.auto_resolve();
    assert_eq!(r.turn_player(), 1);

    r.game
        .delete_permanent_with_cause(waru, ReplacementCause::OpponentEffect);
    r.game.drain_effect_queue();

    assert!(r.pending_is_optional(), "[On Deletion] must be optional");
    r.accept_optional_trigger()
        .expect("accept P-216 [On Deletion]");

    // Only face-up [Dark Masters] in security may be chosen.
    let offered: Vec<String> = r
        .prompt_card_candidates()
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(offered, vec!["DM-SEC-UP".to_string()]);
    r.choose_prompt_card("DM-SEC-UP", None)
        .expect("play face-up DM-SEC-UP free");
    r.auto_resolve().expect("finish P-216 [On Deletion]");

    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "DM-SEC-UP"),
        "DM-SEC-UP must enter battle area"
    );
    assert_eq!(r.security_count(0), 1, "face-down DM-SEC-DOWN stays");

    // End P1's turn -> DM-SEC-UP must SURVIVE opponent's turn end ("At the end of YOUR turn").
    r.game.enter_main_phase();
    r.end_turn();
    let _ = r.auto_resolve();
    assert_eq!(r.turn_player(), 0);
    assert!(
        r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "DM-SEC-UP"),
        "DM-SEC-UP must survive opponent's turn end and wait for controller's own turn end"
    );

    // End P0's (controller's) turn -> DM-SEC-UP is now deleted.
    r.game.enter_main_phase();
    r.end_turn();
    let _ = r.auto_resolve();
    assert!(
        !r.game.players[0]
            .battle_area
            .iter()
            .any(|p| p.top_card().card_id(&r.game.card_data) == "DM-SEC-UP"),
        "DM-SEC-UP must be deleted at the end of P0's turn"
    );
}
