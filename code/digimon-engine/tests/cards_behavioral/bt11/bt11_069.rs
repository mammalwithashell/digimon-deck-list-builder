//! BT11-069 MetalGreymon (X Antibody) — Digimon, Lv.5, Black/Red, DP 8000, Cost 8.
//! Alt-digivolve: Black/Red Lv.4 cost 4; [MetalGreymon] cost 1.
//! [When Digivolving] Until end of opp turn, can't have DP reduced by opp effects
//!   and isn't affected by <De-Digivolve>. Then if [MetalGreymon] or [X Antibody]
//!   in sources, delete 1 opp Digimon <= 6000 DP.
//! Inherited: [Opponent's Turn][OPT] When a Digimon becomes unsuspended, if
//!   [Greymon] or [Omnimon] in name, trash opponent's top security card.

use digimon_engine::action::space::PASS;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, make_test_card_with_level, DebugRunner};
use digimon_engine::enums::{CardColor, EffectTiming, ModifierType};
use digimon_engine::selection::TriggerSource;

fn digi(id: &str, name: &str, level: u8, dp: i32) -> CardData {
    let mut c = make_test_card_with_level(id, name, level);
    c.colors = vec![CardColor::Black];
    c.dp = Some(dp);
    c
}

fn builder() -> digimon_engine::debug_runner::DebugRunnerBuilder {
    DebugRunner::builder()
        .dsl_card("BT11-069")
        .expect("BT11-069 YAML loads")
        .add_card(digi("METALGREYMON", "MetalGreymon", 5, 7000))
        .add_card(digi("WARGREYMON", "WarGreymon", 6, 12000))
        .add_card(digi("SMALL-OPP", "Agumon", 3, 6000))
        .add_card(digi("BIG-OPP", "BigMon", 6, 10000))
        .add_card(make_test_card("PAD", "Pad"))
        .deck(0, &["PAD"; 10])
        .deck(1, &["PAD"; 10])
}

#[test]
fn bt11_069_when_digivolving_grants_protection_and_deletes_6000_dp_with_metalgreymon_source() {
    let mut r = builder().start();
    let host = r.place_stack(0, &["METALGREYMON", "BT11-069"]);
    r.place_on_field(1, "SMALL-OPP", Some(0));
    r.place_on_field(1, "BIG-OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();

    let view = r.pending_selection_view().expect("mandatory <=6000 DP delete");
    assert_eq!(view.valid_action_ids.len(), 1, "only SMALL-OPP is <=6000 DP");
    r.execute_action(view.selecting_player, view.valid_action_ids[0])
        .unwrap();
    r.auto_resolve().unwrap();

    assert!(r.game.modifiers.has(host, ModifierType::ImmuneFromDPMinus));
    assert!(r.game.modifiers.has(host, ModifierType::CannotBeDeDigivolved));
    assert_eq!(r.battle_area_size(1), 1);
    assert_eq!(
        r.game.players[1].battle_area[0]
            .top_card()
            .card_id(&r.game.card_data),
        "BIG-OPP"
    );
}

#[test]
fn bt11_069_when_digivolving_skips_delete_without_metalgreymon_or_x_antibody_source() {
    let mut r = builder().start();
    let host = r.place_on_field(0, "BT11-069", Some(0));
    r.place_on_field(1, "SMALL-OPP", Some(0));

    r.game
        .enqueue_triggered(EffectTiming::WhenDigivolving, TriggerSource::Permanent(host));
    r.game.drain_effect_queue();

    assert!(r.pending_selection().is_none());
    assert_eq!(r.battle_area_size(1), 1, "no deletion without qualifying source");
    assert!(r.game.modifiers.has(host, ModifierType::CannotBeDeDigivolved));
}

#[test]
fn bt11_069_inherited_trashes_opp_top_security_when_digimon_unsuspends_on_opp_turn() {
    let mut r = builder().security(1, &["PAD", "PAD"]).start();
    r.set_first_player(0);
    let host = r.place_stack(0, &["BT11-069", "WARGREYMON"]);
    let opp = r.place_on_field(1, "SMALL-OPP", Some(0));

    // Own turn: does not trigger.
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;
    r.game.unsuspend(opp);
    assert_eq!(r.security_count(1), 2);

    // Opponent's turn: triggers once per turn.
    r.pass_turn();
    assert_eq!(r.turn_player(), 1);
    r.game.players[1].battle_area[opp.index as usize].is_suspended = true;
    r.game.unsuspend(opp);
    assert_eq!(r.security_count(1), 1, "trashes 1 opponent security on opp turn");

    // Second unsuspend same turn: OPT blocks it.
    r.game.players[0].battle_area[host.index as usize].is_suspended = true;
    r.game.unsuspend(host);
    let _ = PASS;
    assert_eq!(r.security_count(1), 1, "OPT blocks second trigger on same turn");
}
