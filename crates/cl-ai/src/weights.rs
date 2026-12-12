//! The tier-2 scoring weights (`docs/design/ai.md`, "Tier 2 in detail").
//!
//! Every weight is in points; ten points are worth one gold in a treasury, so the economy terms
//! read in gold and the others are priced against it. Scores are integers, so equal positions tie
//! exactly on every platform and ties go to the policy's own generator.

use cl_model::UnitKind;

/// One gold in a treasury, up to [`RESERVE`]. The unit every other weight is priced in.
pub const GOLD: i64 = 10;

/// Gold per territory worth its full [`GOLD`]: enough for a pawn and an upgrade when a rival
/// threatens. Gold beyond it is worth only [`SURPLUS_GOLD`], so a rich territory spends on
/// anything that returns more than that.
pub const RESERVE: i64 = 10;

/// One gold in a treasury beyond [`RESERVE`].
pub const SURPLUS_GOLD: i64 = GOLD / 5;

/// What a treasury's gold is worth: [`GOLD`] per gold up to [`RESERVE`], [`SURPLUS_GOLD`] per
/// gold beyond it, and a debt at full price.
pub const fn treasury_gold(gold: i64) -> i64 {
    if gold <= RESERVE {
        GOLD * gold
    } else {
        GOLD * RESERVE + SURPLUS_GOLD * (gold - RESERVE)
    }
}

/// Turns of income a purchase is expected to pay back in: a gold of income per turn is worth
/// this many gold of [`RESERVE`].
pub const INCOME_HORIZON: i64 = 8;

/// One gold of projected income per turn (R-ECO-02, R-ECO-04, less knight upkeep).
pub const GOLD_INCOME: i64 = GOLD * INCOME_HORIZON;

/// One wheat of projected surplus per turn (R-ECO-01..04, less unit upkeep and fed towns). A
/// quarter of a gold of income: surplus wheat turns into gold only through a town that also costs
/// gold, and the forecast already counts the towns it feeds.
pub const WHEAT_INCOME: i64 = GOLD_INCOME / 4;

/// One wheat of projected shortfall per turn: the stock drains and units or towns go hungry
/// later. As much as a gold of income, so the policy does not build towns it cannot feed for
/// good.
pub const WHEAT_DRAIN: i64 = GOLD_INCOME;

/// One wheat in a treasury. A tenth of a gold: stored wheat only buffers upkeep and feeding.
pub const WHEAT: i64 = GOLD / 10;

/// One land tile owned. As much as a wheat of income again: every tile counts towards the land
/// majority (R-VIC-02), so a claim is worth more than the wheat an empty tile yields.
pub const TILE: i64 = WHEAT_INCOME;

/// Per wheat or gold a territory's next upkeep would lack (R-UNIT-03 starves units then). Above
/// the value of any unit's turn, so the policy never buys a unit it cannot feed.
pub const DEFICIT: i64 = 10 * GOLD;

/// What a unit on the board is worth, own or rival. A pawn: two turns of the claims it makes (a
/// tile and its wheat, `TILE + WHEAT_INCOME`, a turn). A warrior adds taking pawns, towns and
/// capitals and standing safe from rival warriors (R-UNIT-06); a knight takes every unit
/// (R-UNIT-07). Prices rise with every unit in the territory (R-UNIT-01, R-UNIT-08, R-UNIT-09),
/// so a territory paying from its [`RESERVE`] stops after a few units and one paying from surplus
/// gold goes on until the upkeep would drain its wheat. The warrior and knight values are tuned
/// on the strength test against tier 1 (`cl-session/tests/ai_strength.rs`).
pub const fn unit(kind: UnitKind) -> i64 {
    match kind {
        UnitKind::Pawn => 2 * (TILE + WHEAT_INCOME),
        UnitKind::Warrior => 16 * GOLD,
        UnitKind::Knight => 28 * GOLD,
    }
}

/// Share, in percent, of an own unit's value lost while an enemy unit can take it on its next
/// turn: the enemy may or may not take it.
pub const THREATENED_PERCENT: i64 = 50;

/// An own capital an enemy unit can enter on its next turn (R-CAP-01): the capital tile, the
/// relocation and the treasury share the attacker takes, which [`capital_exposed`] adds.
pub const CAPITAL_EXPOSED: i64 = 15 * GOLD;

/// Every capital a rival still owns. Eliminating a rival (its last territory dissolves, R-CAP-02)
/// is the way to R-VIC-01; a capture that only moves the capital leaves the count as it is.
pub const RIVAL_CAPITAL: i64 = 30 * GOLD;

/// Per step a unit stands beyond the reach of any tile it could claim next turn (more than
/// `MOVE_RANGE_OWN` steps through its territory from a border tile, R-UNIT-04). A unit that can
/// claim nothing earns nothing, so walking it four steps closer is worth four of these.
pub const IDLE_STEP: i64 = GOLD;

/// The hostility at which a rival's losses weigh exactly as much as the policy's own gains.
/// Hostility 0 ignores them, 100 counts them twice.
pub const NEUTRAL_HOSTILITY: i64 = 50;

/// [`CAPITAL_EXPOSED`] plus the share of the treasury's gold an attacker would take
/// (`CAPTURE_GOLD_PERCENT`, R-CAP-01), never less than nothing for a treasury in debt.
pub fn capital_exposed(gold: i64) -> i64 {
    CAPITAL_EXPOSED + GOLD * (gold.max(0) * cl_rules::constants::CAPTURE_GOLD_PERCENT / 100)
}

/// Tier 3 only: a turn end that wins the match, as the outlook values it (R-VIC-01, R-VIC-02).
/// Above any value a position can have (a board of a few thousand tiles is worth well under a
/// billion points), and far enough below `i64::MAX` that the difference of two outlooks never
/// overflows.
pub const MATCH_WON: i64 = 1 << 40;

/// Tier 3 only: each land tile counted once more in the outlook, own tiles at
/// [`NEUTRAL_HOSTILITY`] and rival tiles against at the policy's hostility. The land majority
/// decides the match (R-VIC-02); counting land twice where a command's result is known after the
/// rival's reply lets tier 3 press claims tier 2 weighs against units and gold. Tuned on the
/// tier-3 strength test (`cl-session/tests/ai_strength.rs`): at the tier-2 weight alone tier 3
/// won 87 and lost 40 of 200 matches, at twice the weight 94 and 38.
pub const OUTLOOK_TILE: i64 = TILE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn treasury_gold_is_full_price_up_to_the_reserve_and_cheap_beyond() {
        assert_eq!(treasury_gold(-3), -3 * GOLD);
        assert_eq!(treasury_gold(RESERVE), RESERVE * GOLD);
        assert_eq!(
            treasury_gold(RESERVE + 5),
            RESERVE * GOLD + 5 * SURPLUS_GOLD
        );
    }

    #[test]
    fn an_exposed_capital_costs_its_tile_and_the_gold_share_but_no_share_of_a_debt() {
        // R-CAP-01: an attacker takes a quarter of the gold (floor) and nothing from a debt.
        assert_eq!(capital_exposed(8), CAPITAL_EXPOSED + 2 * GOLD);
        assert_eq!(capital_exposed(0), CAPITAL_EXPOSED);
        assert_eq!(capital_exposed(-12), CAPITAL_EXPOSED);
    }
}
