//! EX3-039 Coredramon — Digimon, Lv.4, Green, DP 6000, Cost 5.
//! Traits: Dragon. Form: Champion. Attribute: Virus.
//!
//! Printed text (official Bandai DB):
//!   [Digivolve] 2 if name contains [Dracomon]
//!   <Blocker>
//!   Inherited Effect:
//!   [All Turns] While this Digimon has [Dramon] or [Examon] in its name, it
//!     gains <Blocker>.

use crate::alt_digivolve_support::*;
use digimon_engine::card_data::CardData;
use digimon_engine::debug_runner::{make_test_card, DebugRunner};
use digimon_engine::enums::{CardColor, CardKind, GamePhase, Keyword};

const ID: &str = "EX3-039";

fn named_digi(id: &str, name: &str) -> CardData {
    let mut c = make_test_card(id, name);
    c.card_kind = CardKind::Digimon;
    c.level = Some(5);
    c.dp = Some(7000);
    c.colors = vec![CardColor::Green];
    c
}

#[test]
fn ex3_039_digivolve_routes_and_dracomon_in_name_cost_2() {
    assert_single_route(ID, base("G3", "Green Rookie", 3, &[CardColor::Green], &[]), 3);
    assert_single_route(ID, base("B3", "Blue Rookie", 3, &[CardColor::Blue], &[]), 3);
    assert_single_route(ID, base("DR3", "Dracomon", 3, &[CardColor::Red], &[]), 2);
    assert_single_route(ID, base("DRX", "Dracomon (X Antibody)", 3, &[CardColor::Red], &[]), 2);
    assert_cost_choice(ID, base("DRG", "Dracomon", 3, &[CardColor::Green], &[]), 2, 3);
    assert_not_offered(ID, base("R3", "Agumon", 3, &[CardColor::Red], &[]));
}

#[test]
fn ex3_039_has_innate_blocker_and_inherited_blocker_for_dramon_or_examon_only() {
    let mut r = DebugRunner::builder()
        .dsl_card(ID)
        .expect("EX3-039 YAML loads")
        .add_card(named_digi("DRAMON", "Wingdramon"))
        .add_card(named_digi("EXAMON", "Examon"))
        .add_card(named_digi("OTHER", "Terriermon"))
        .start();
    r.skip_mulligan();
    r.set_phase(GamePhase::Main);

    let solo = r.place_on_field(0, ID, Some(0));
    let dramon = r.place_stack(0, &[ID, "DRAMON"]);
    let examon = r.place_stack(0, &[ID, "EXAMON"]);
    let other = r.place_stack(0, &[ID, "OTHER"]);
    r.game.tick_declarative_effects();

    assert!(r.game.has_keyword(solo, Keyword::Blocker), "innate Blocker");
    assert!(
        r.game.has_keyword(dramon, Keyword::Blocker),
        "Dramon host gains Blocker"
    );
    assert!(
        r.game.has_keyword(examon, Keyword::Blocker),
        "Examon host gains Blocker"
    );
    assert!(
        !r.game.has_keyword(other, Keyword::Blocker),
        "non-Dramon/Examon host does NOT gain Blocker"
    );

    // [All Turns]: still active on opponent's turn.
    r.end_turn();
    r.game.tick_declarative_effects();
    assert!(r.game.has_keyword(dramon, Keyword::Blocker));
    assert!(r.game.has_keyword(examon, Keyword::Blocker));
}
