//! P-162 Coelamon behavioral tests (synthetic boards only).
//! - [Digivolve] Lv.3 w/[DS] trait: Cost 2
//! - [On Play] [When Digivolving] Until your opponent's turn ends, their
//!   effects can't reduce the DP of 1 of your [DS] trait Digimon or affect it
//!   with <De-Digivolve> effects.
//! - Inherited: <Blocker>

use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::effect_context::EffectContext;
use digimon_engine::enums::{CardColor, CardKind, Expiry, GamePhase, Keyword, PlaySource};
use digimon_engine::enums::ModifierType;

const ID: &str = "P-162";

fn mon(id: &str, level: u8, color: CardColor, dp: i32, traits: &[&str]) -> CardData {
    let mut c = make_test_card(id, id);
    c.card_kind = CardKind::Digimon;
    c.level = Some(level);
    c.dp = Some(dp);
    c.play_cost = 4;
    c.colors = vec![color];
    c.traits = traits.iter().map(|t| t.to_string()).collect();
    c
}

fn base(hand: &[&str]) -> DebugRunner {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("P-162 loads")
        .add_card(mon("DS-BLUE-3", 3, CardColor::Blue, 2000, &["DS"]))
        .add_card(mon("DS-5", 5, CardColor::Black, 7000, &["DS"]))
        .add_card(mon("NON-DS", 4, CardColor::Black, 4000, &["Machine"]))
        .add_card(make_test_card("FILLER", "Filler"))
        .deck(0, &["FILLER"; 10])
        .deck(1, &["FILLER"; 10])
        .hand(0, hand)
        .memory(10)
        .start();
    r.skip_mulligan();
    r.set_first_player(0);
    r.set_phase(GamePhase::Main);
    r
}

#[test]
fn p_162_alt_digivolves_over_off_color_lv3_ds_and_grants_opponent_dp_and_dedigi_immunity() {
    let mut r = base(&[ID]);
    let slot = r.place_on_field(0, "DS-BLUE-3", Some(0)).index as usize;
    r.place_on_field(0, "NON-DS", Some(0));
    let mem = r.memory();

    assert!(r.game.digivolve_from_hand(0, 0, slot, PlaySource::ByHand));
    let v = r.pending_selection_view().expect("select DS Digimon");
    assert_eq!(
        v.valid_action_ids.len(),
        1,
        "only the [DS] Digimon (Coelamon) is selectable, not NON-DS"
    );
    r.execute_action(0, v.valid_action_ids[0]).unwrap();
    r.auto_resolve().unwrap();

    assert_eq!(mem - r.memory(), 2, "alt digivolve over Lv.3 [DS] costs 2");
    let coela = r.perm_handle(0, slot);
    assert!(r.game.modifiers.has(coela, ModifierType::ImmuneFromDPMinus));
    assert!(r
        .game
        .modifiers
        .has(coela, ModifierType::CannotBeDeDigivolved));

    // Opponent DP reduction is blocked, while own DP reduction still applies.
    let src = r.top_card(coela);
    {
        let mut opp_ctx = EffectContext::new(&mut r.game, src, None, 1);
        opp_ctx.add_dp_modifier(coela, -3000, Expiry::EndOfTurn);
    }
    assert_eq!(
        r.effective_dp(coela),
        Some(4000),
        "opponent DP reduction must be blocked"
    );
    {
        let mut own_ctx = EffectContext::new(&mut r.game, src, None, 0);
        own_ctx.add_dp_modifier(coela, -1000, Expiry::EndOfTurn);
    }
    assert_eq!(
        r.effective_dp(coela),
        Some(3000),
        "own DP reduction must still apply"
    );
}

#[test]
fn p_162_inherited_grants_blocker() {
    let mut r = base(&[]);
    let h = r.place_stack(0, &[ID, "DS-5"]);
    assert!(
        r.game.has_keyword(h, Keyword::Blocker),
        "inherited <Blocker> must apply to host Digimon"
    );
}
