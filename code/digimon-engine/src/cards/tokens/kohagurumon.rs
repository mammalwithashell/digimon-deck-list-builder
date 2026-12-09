//! KoHagurumon Token — printed on BT16-052 Hagurumon (X Antibody):
//!   (Digimon/Black/1000 DP/<Blocker> <Decoy (Black)> [Your Turn] This Digimon can't attack.)

use crate::card_source::CardHandle;
use crate::effect::{CardEffect, Effect};
use crate::enums::{Expiry, ModifierType};

pub struct KoHagurumonToken;

impl CardEffect for KoHagurumonToken {
    fn effects(&self, card: CardHandle) -> Vec<Effect> {
        vec![Effect::declarative(card)
            .name("[Your Turn] This Digimon can't attack")
            .condition(|ctx| ctx.game.turn_player() == ctx.player)
            .materializes_declarative_state()
            .process(|ctx| {
                let Some(token) = ctx.source_permanent else {
                    return;
                };
                ctx.add_declarative_modifier(
                    token,
                    ModifierType::CannotAttack,
                    0,
                    Expiry::Permanent,
                );
            })
            .build()]
    }
}
