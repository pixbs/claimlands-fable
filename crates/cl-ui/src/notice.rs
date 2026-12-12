//! Event notices (R-UI-03): short lines at the top of the game HUD that tell the player what just
//! happened, so nobody has to read a capture or a famine off the map.
//!
//! The rules report changes as `cl_rules::Event`s, which this crate cannot see. The app turns each
//! batch of them — one command of the human's, or one whole computer turn — into [`Fact`]s, the
//! same changes with the factions they concern filled in, and [`group`] makes the batch's notices
//! out of those: it picks what is worth a line and counts what happened more than once. The
//! [`Notices`] stack keeps the last [`MAX_NOTICES`] on screen for [`NOTICE_MS`], timed by the frame
//! clock the app hands to [`Notices::advance`], and fades them out over [`FADE_MS`] (at once under
//! reduced motion). [`notices_ui`] draws them under the status panel; a tap on one that names a
//! tile asks the app to centre the camera on it.

use std::collections::{BTreeMap, VecDeque};

use cl_model::{Faction, TileId};
use egui::{Color32, FontId, Galley, Id, Order, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};

use crate::game::{MIN_TOUCH, faction_tint};
use crate::{BODY_PX, EDGE, GameView, HudAction, theme};

/// The most notices on screen at once; a new one pushes the oldest out.
pub const MAX_NOTICES: usize = 4;
/// How long a notice stays at full strength, in milliseconds of the frame clock.
pub const NOTICE_MS: f64 = 4000.0;
/// How long it then takes to fade out. Under reduced motion it stays at full strength for this
/// long instead and then goes at once, so it is on screen just as long.
pub const FADE_MS: f64 = 600.0;
/// The most one frame advances the notices. A stall — a world being built, a hitch of the
/// browser — then cannot throw notices away unread; the drift of the sky is held to 0.1 s a frame
/// for the same reason (`docs/design/visuals.md`).
pub const MAX_STEP_MS: f64 = 100.0;

/// A change one batch of rule events made, with the factions it concerns: what the app reads off
/// each `cl_rules::Event` and the state around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    /// A tile changed hands (`OwnerChanged`).
    Claimed {
        /// The tile.
        tile: TileId,
        /// Its owner before.
        from: Option<Faction>,
        /// Its owner now.
        to: Option<Faction>,
    },
    /// An enemy unit entered a capital (`OwnerChanged` of a capital tile, R-CAP-01).
    CapitalTaken {
        /// The capital.
        tile: TileId,
        /// The faction that took it.
        by: Faction,
        /// The faction it belonged to.
        from: Faction,
    },
    /// A capital was placed (`CapitalMoved`, R-CAP-02).
    CapitalMoved {
        /// The new capital.
        tile: TileId,
        /// Its faction.
        faction: Faction,
        /// The treasury of a lost capital moved along (`from: Some`); otherwise a new territory
        /// founded its capital (a split part, or a claim outside every territory).
        moved: bool,
    },
    /// A unit was recruited (`UnitCreated`).
    UnitRecruited {
        /// Where.
        tile: TileId,
        /// Its faction.
        faction: Faction,
    },
    /// A unit left the board (`UnitDied`).
    UnitLost {
        /// Where it stood.
        tile: TileId,
        /// Its faction.
        faction: Faction,
        /// Its territory could not pay its upkeep (R-UNIT-03); otherwise it was taken in combat.
        starved: bool,
    },
    /// A town went hungry (`TownUnfed`, R-ECO-04).
    TownUnfed {
        /// The town.
        tile: TileId,
        /// Its faction.
        faction: Faction,
    },
    /// The faction owns no capital any more.
    Eliminated {
        /// The faction.
        faction: Faction,
    },
    /// The faction won (`Victory`).
    Victory {
        /// The winner.
        faction: Faction,
    },
}

/// One notice: a line that starts with the name of `faction`, shown beside its colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The faction the line is about, named first.
    pub faction: Faction,
    /// The line.
    pub text: String,
    /// The tile a tap centres the camera on, when the notice is about one place.
    pub tile: Option<TileId>,
}

impl Notice {
    fn new(faction: Faction, text: String, tile: Option<TileId>) -> Self {
        Self {
            faction,
            text,
            tile,
        }
    }
}

/// `n` and the noun, singular for one.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Per faction: how often something happened and the last tile it happened on.
#[derive(Debug, Default)]
struct Tally(BTreeMap<Faction, (usize, TileId)>);

impl Tally {
    fn add(&mut self, faction: Faction, tile: TileId) {
        let entry = self.0.entry(faction).or_insert((0, tile));
        entry.0 += 1;
        entry.1 = tile;
    }

    fn get(&self, faction: Faction) -> Option<(usize, TileId)> {
        self.0.get(&faction).copied()
    }
}

/// The notices of one batch of facts: a command of the human's, or a whole turn of the computer's.
/// `mover` is the faction that played it; `summary` asks for the turn summary, which the app wants
/// for each opponent's turn.
///
/// Within the batch every kind is grouped per faction, and factions come in turn order:
///
/// | Kind | Line | Tile |
/// |---|---|---|
/// | turn summary | `Blue: +4 tiles, 2 units recruited` (net tiles and recruits; `no change` for neither) | — |
/// | starvation | `Red cannot feed 2 towns`, `… 1 unit`, `… 2 towns and 1 unit` | the last one |
/// | units lost in combat | `Green lost 3 units` | the last one |
/// | territory split | `Yellow's territory split`: a part of a faction other than the mover founded a capital | the last new capital |
/// | capital moved | `Red's capital moved` | the new capital |
/// | capital taken | `Blue took Red's capital` | the captured tile |
/// | faction out | `Green is out` | — |
/// | victory | `Blue wins` | — |
///
/// Treasury changes, cover changes, moves and upgrades make no notice. The batch's notices come
/// in the order of the table, least telling first, so when the stack overflows the summary goes
/// before a capture does.
pub fn group(mover: Faction, summary: bool, facts: &[Fact]) -> Vec<Notice> {
    let mut net = 0i64;
    let mut recruits = 0usize;
    let mut unfed = Tally::default();
    let mut starved = Tally::default();
    let mut killed = Tally::default();
    let mut split = Tally::default();
    let mut moved: BTreeMap<Faction, TileId> = BTreeMap::new();
    let mut taken: BTreeMap<(Faction, Faction), TileId> = BTreeMap::new();
    let mut out: Vec<Faction> = Vec::new();
    let mut won: Vec<Faction> = Vec::new();
    for fact in facts {
        match *fact {
            Fact::Claimed { from, to, .. } => {
                net += i64::from(to == Some(mover)) - i64::from(from == Some(mover));
            }
            Fact::CapitalTaken { tile, by, from } => {
                taken.insert((by, from), tile);
            }
            Fact::CapitalMoved {
                tile,
                faction,
                moved: true,
            } => {
                moved.insert(faction, tile);
            }
            Fact::CapitalMoved {
                tile,
                faction,
                moved: false,
            } => {
                // The mover's own claims never split it; a capital it founds is a new territory.
                if faction != mover {
                    split.add(faction, tile);
                }
            }
            Fact::UnitRecruited { faction, .. } => recruits += usize::from(faction == mover),
            Fact::UnitLost {
                tile,
                faction,
                starved: true,
            } => starved.add(faction, tile),
            Fact::UnitLost {
                tile,
                faction,
                starved: false,
            } => killed.add(faction, tile),
            Fact::TownUnfed { tile, faction } => unfed.add(faction, tile),
            Fact::Eliminated { faction } => {
                if !out.contains(&faction) {
                    out.push(faction);
                }
            }
            Fact::Victory { faction } => {
                if !won.contains(&faction) {
                    won.push(faction);
                }
            }
        }
    }

    let mut notices = Vec::new();
    if summary {
        notices.push(Notice::new(mover, summary_text(mover, net, recruits), None));
    }
    for faction in Faction::ALL {
        let towns = unfed.get(faction);
        let units = starved.get(faction);
        let what = match (towns, units) {
            (Some((t, _)), Some((u, _))) => {
                format!(
                    "{} and {}",
                    count(t, "town", "towns"),
                    count(u, "unit", "units")
                )
            }
            (Some((t, _)), None) => count(t, "town", "towns"),
            (None, Some((u, _))) => count(u, "unit", "units"),
            (None, None) => continue,
        };
        let tile = units.or(towns).map(|(_, tile)| tile);
        notices.push(Notice::new(
            faction,
            format!("{} cannot feed {what}", faction.name()),
            tile,
        ));
    }
    for (&faction, &(n, tile)) in &killed.0 {
        notices.push(Notice::new(
            faction,
            format!("{} lost {}", faction.name(), count(n, "unit", "units")),
            Some(tile),
        ));
    }
    for (&faction, &(_, tile)) in &split.0 {
        notices.push(Notice::new(
            faction,
            format!("{}'s territory split", faction.name()),
            Some(tile),
        ));
    }
    for (&faction, &tile) in &moved {
        notices.push(Notice::new(
            faction,
            format!("{}'s capital moved", faction.name()),
            Some(tile),
        ));
    }
    for (&(by, from), &tile) in &taken {
        notices.push(Notice::new(
            by,
            format!("{} took {}'s capital", by.name(), from.name()),
            Some(tile),
        ));
    }
    out.sort();
    for faction in out {
        notices.push(Notice::new(
            faction,
            format!("{} is out", faction.name()),
            None,
        ));
    }
    for faction in won {
        notices.push(Notice::new(
            faction,
            format!("{} wins", faction.name()),
            None,
        ));
    }
    notices
}

/// `Blue: +4 tiles, 2 units recruited`: the mover's net change of tiles and its recruits.
fn summary_text(mover: Faction, net: i64, recruits: usize) -> String {
    let mut parts = Vec::new();
    if net != 0 {
        let sign = if net > 0 { "+" } else { "\u{2212}" };
        parts.push(format!(
            "{sign}{}",
            count(
                usize::try_from(net.unsigned_abs()).unwrap_or(usize::MAX),
                "tile",
                "tiles"
            )
        ));
    }
    if recruits > 0 {
        parts.push(format!("{} recruited", count(recruits, "unit", "units")));
    }
    if parts.is_empty() {
        parts.push("no change".to_owned());
    }
    format!("{}: {}", mover.name(), parts.join(", "))
}

/// How strongly a notice `age_ms` old is drawn: 1 until [`NOTICE_MS`], then down to 0 over
/// [`FADE_MS`]; under `reduced` motion 1 until it goes. 0 once it is gone.
pub fn opacity(age_ms: f64, reduced: bool) -> f32 {
    let life = NOTICE_MS + FADE_MS;
    if age_ms.is_nan() || age_ms >= life {
        0.0
    } else if reduced || age_ms <= NOTICE_MS {
        1.0
    } else {
        ((life - age_ms) / FADE_MS) as f32
    }
}

/// A notice on screen and how strongly it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownNotice {
    /// The notice.
    pub notice: Notice,
    /// 1 at full strength, down to 0 as it fades.
    pub opacity: f32,
}

/// A notice in the stack.
#[derive(Debug, Clone, PartialEq)]
struct Live {
    notice: Notice,
    /// Milliseconds of the frame clock since it was pushed.
    age_ms: f64,
    /// The command of the human's it came from, so an undo can take it back.
    tag: Option<u64>,
}

/// The notices on screen, newest last: at most [`MAX_NOTICES`], each for [`NOTICE_MS`] and
/// [`FADE_MS`] of the clock [`Notices::advance`] is driven by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Notices {
    live: VecDeque<Live>,
}

impl Notices {
    /// Adds `notices`, the last one newest, dropping the oldest beyond [`MAX_NOTICES`]. `tag`
    /// names the command of the human's they came from, for [`Notices::retract`].
    pub fn push(&mut self, notices: Vec<Notice>, tag: Option<u64>) {
        for notice in notices {
            self.live.push_back(Live {
                notice,
                age_ms: 0.0,
                tag,
            });
        }
        while self.live.len() > MAX_NOTICES {
            self.live.pop_front();
        }
    }

    /// Ages every notice by one frame of `dt_ms` milliseconds, at most [`MAX_STEP_MS`] (a clock
    /// that went back or stood still ages nothing), and drops those that are over.
    pub fn advance(&mut self, dt_ms: f64) {
        let step = if dt_ms.is_nan() {
            0.0
        } else {
            dt_ms.clamp(0.0, MAX_STEP_MS)
        };
        for live in &mut self.live {
            live.age_ms += step;
        }
        self.live.retain(|l| l.age_ms < NOTICE_MS + FADE_MS);
    }

    /// Takes back the notices of the command `tag` names: an undo made them untrue.
    pub fn retract(&mut self, tag: u64) {
        self.live.retain(|l| l.tag != Some(tag));
    }

    /// The notices on screen, newest first, with the strength each is drawn at.
    pub fn shown(&self, reduced: bool) -> Vec<ShownNotice> {
        self.live
            .iter()
            .rev()
            .map(|l| ShownNotice {
                notice: l.notice.clone(),
                opacity: opacity(l.age_ms, reduced),
            })
            .collect()
    }

    /// How many notices are on screen.
    pub fn len(&self) -> usize {
        self.live.len()
    }

    /// Whether none is.
    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }
}

/// Inner margin of a notice, left and right.
const PAD_X: f32 = 8.0;
/// Inner margin of a notice, top and bottom, for a line wrapped over several rows.
const PAD_Y: f32 = 6.0;
/// Gap between the colour chip and the line.
const CHIP_GAP: f32 = 6.0;
/// Side of the colour chip, as the status panel's.
const CHIP: f32 = 9.0;
/// Gap between two notices, and between the stack and the panels around it.
const GAP: f32 = 6.0;

/// The type of a notice's line.
fn font() -> FontId {
    FontId::monospace(BODY_PX)
}

/// The size of a notice whose line is `text` points large: the chip and the line inside the
/// margins, at least [`MIN_TOUCH`] on each side so a finger can tap it, and no wider than
/// `max_width`. A line wrapped to fit makes the notice taller.
pub(crate) fn notice_size(text: Vec2, max_width: f32) -> Vec2 {
    let width = (2.0 * PAD_X + CHIP + CHIP_GAP + text.x).clamp(MIN_TOUCH, max_width.max(MIN_TOUCH));
    vec2(width, (text.y + 2.0 * PAD_Y).max(MIN_TOUCH))
}

/// Lays the notices of `sizes` (newest first) out from `top` down, centred on `screen`, each
/// [`GAP`] under the last. A notice that would end below `limit` or meet one of `avoid` is left
/// out, and so is every older one after it: the stack never jumps over a panel.
pub(crate) fn stack(
    screen: Rect,
    top: f32,
    limit: f32,
    sizes: &[Vec2],
    avoid: &[Rect],
) -> Vec<Rect> {
    let mut rects = Vec::with_capacity(sizes.len());
    let mut y = top;
    for &size in sizes {
        let rect = Rect::from_min_size(pos2(screen.center().x - size.x / 2.0, y), size);
        if rect.bottom() > limit || avoid.iter().any(|a| a.intersects(rect)) {
            break;
        }
        rects.push(rect);
        y = rect.bottom() + GAP;
    }
    rects
}

/// The widest a notice may be on `screen` with the stack starting at `top`: `max_width`, narrowed
/// so a notice centred on the screen keeps [`GAP`] from each of `beside` that reaches below `top`
/// and stands wholly to one side of the centre (the MENU button under the corner toggle, whose
/// label can be wider than the toggle). Never below [`MIN_TOUCH`].
pub(crate) fn clear_width(screen: Rect, max_width: f32, top: f32, beside: &[Rect]) -> f32 {
    let centre = screen.center().x;
    let half = beside
        .iter()
        .filter(|r| r.bottom() > top)
        .fold(max_width / 2.0, |half, r| {
            if r.left() >= centre {
                half.min(r.left() - centre - GAP)
            } else if r.right() <= centre {
                half.min(centre - r.right() - GAP)
            } else {
                half
            }
        });
    (2.0 * half).max(MIN_TOUCH)
}

/// Where the stack may go this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Room {
    /// The top of the first notice.
    pub(crate) top: f32,
    /// The lowest a notice may reach.
    pub(crate) limit: f32,
}

impl Room {
    /// Under the status panel, or where it would stand when it has no room, and above the action
    /// bar, the open controls or the bottom of the safe area, [`GAP`] from each.
    pub(crate) fn between(
        screen: Rect,
        status: Option<Rect>,
        bar: Option<Rect>,
        above: Option<f32>,
    ) -> Room {
        let top = status.map_or(screen.top() + EDGE, |s| s.bottom() + GAP);
        let floor = above.map_or(screen.bottom() - EDGE, |a| {
            (a - GAP).min(screen.bottom() - EDGE)
        });
        let limit = bar.map_or(floor, |b| (b.top() - GAP).min(floor));
        Room { top, limit }
    }
}

/// The area of the notice in place `slot`, newest first. One per place rather than per notice,
/// so egui's memory of areas holds at most [`MAX_NOTICES`] of them over a whole match.
pub(crate) fn slot_id(slot: usize) -> Id {
    Id::unique("notice").with(slot)
}

/// Draws `shown` (newest first) in `room`, clear of `avoid` and narrow enough to pass `beside`
/// ([`clear_width`]), in the colours of `view`. A tap on a notice that names a tile reports
/// [`HudAction::Centre`]; a tap on any notice is the notice's, never the planet's.
pub(crate) fn notices_ui(
    ctx: &egui::Context,
    view: &GameView,
    shown: &[ShownNotice],
    room: Room,
    avoid: &[Rect],
    beside: &[Rect],
    actions: &mut Vec<HudAction>,
) {
    let screen = ctx.content_rect();
    let max_width = clear_width(
        screen,
        crate::game::status_max_width(screen),
        room.top,
        beside,
    );
    let shown = &shown[..shown.len().min(MAX_NOTICES)];
    let galleys: Vec<std::sync::Arc<Galley>> = shown
        .iter()
        .map(|s| {
            ctx.fonts_mut(|f| {
                f.layout(
                    s.notice.text.clone(),
                    font(),
                    theme::TEXT,
                    (max_width - 2.0 * PAD_X - CHIP - CHIP_GAP).max(CHIP),
                )
            })
        })
        .collect();
    let sizes: Vec<Vec2> = galleys
        .iter()
        .map(|g| notice_size(g.size(), max_width))
        .collect();
    let rects = stack(screen, room.top, room.limit, &sizes, avoid);
    for (slot, ((s, galley), rect)) in shown.iter().zip(galleys).zip(rects).enumerate() {
        let fade = s.opacity.clamp(0.0, 1.0);
        let tint = faction_tint(view, s.notice.faction);
        let tile = s.notice.tile;
        crate::hud_area_with(slot_id(slot))
            .order(Order::Foreground)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                let sense = if tile.is_some() {
                    Sense::click()
                } else {
                    // Still the notice's, so a tap on it never reaches the planet.
                    Sense::hover()
                };
                let (rect, response) = ui.allocate_exact_size(rect.size(), sense);
                let response = if tile.is_some() {
                    response.on_hover_text("Show on the planet")
                } else {
                    response
                };
                let painter = ui.painter();
                let line = if tile.is_some() && response.hovered() {
                    theme::MUTED
                } else {
                    theme::LINE
                };
                painter.rect(
                    rect,
                    0.0,
                    faded(theme::PANEL, fade),
                    Stroke::new(1.0, faded(line, fade)),
                    egui::StrokeKind::Inside,
                );
                let chip = Rect::from_center_size(
                    pos2(rect.left() + PAD_X + CHIP / 2.0, rect.center().y),
                    vec2(CHIP, CHIP),
                );
                painter.rect(
                    chip,
                    0.0,
                    faded(tint, fade),
                    Stroke::new(1.0, faded(theme::LINE, fade)),
                    egui::StrokeKind::Inside,
                );
                let at = Pos2::new(
                    chip.right() + CHIP_GAP,
                    rect.center().y - galley.size().y / 2.0,
                );
                painter.galley_with_override_text_color(at, galley, faded(theme::TEXT, fade));
                if let Some(tile) = tile
                    && response.clicked()
                {
                    actions.push(HudAction::Centre(tile));
                }
            });
    }
}

/// `color` at `fade` of its strength; at 1 exactly the colour itself, so a notice on a clock that
/// stands still is painted in the theme's own colours.
fn faded(color: Color32, fade: f32) -> Color32 {
    if fade >= 1.0 {
        color
    } else {
        color.gamma_multiply(fade)
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;
    use Faction::{Blue, Green, Red, Yellow};

    fn t(id: u32) -> TileId {
        TileId(id)
    }

    fn texts(notices: &[Notice]) -> Vec<&str> {
        notices.iter().map(|n| n.text.as_str()).collect()
    }

    fn claim(tile: u32, from: Option<Faction>, to: Option<Faction>) -> Fact {
        Fact::Claimed {
            tile: t(tile),
            from,
            to,
        }
    }

    #[test]
    fn r_ui_03_a_capture_names_taker_and_victim_and_where_the_capital_went() {
        let facts = [
            Fact::CapitalTaken {
                tile: t(7),
                by: Blue,
                from: Red,
            },
            claim(7, Some(Red), Some(Blue)),
            Fact::CapitalMoved {
                tile: t(9),
                faction: Red,
                moved: true,
            },
        ];
        assert_eq!(
            group(Blue, false, &facts),
            vec![
                Notice {
                    faction: Red,
                    text: "Red's capital moved".to_owned(),
                    tile: Some(t(9)),
                },
                Notice {
                    faction: Blue,
                    text: "Blue took Red's capital".to_owned(),
                    tile: Some(t(7)),
                },
            ],
            "the captured tile, and where the victim's capital went"
        );
        // Taken twice in one turn: one line, on the last capital taken.
        let again = [
            facts[0],
            Fact::CapitalTaken {
                tile: t(9),
                by: Blue,
                from: Red,
            },
        ];
        let notices = group(Blue, false, &again);
        assert_eq!(texts(&notices), ["Blue took Red's capital"]);
        assert_eq!(notices[0].tile, Some(t(9)));
    }

    #[test]
    fn r_ui_03_a_capital_move_names_the_new_capital() {
        let facts = [Fact::CapitalMoved {
            tile: t(9),
            faction: Red,
            moved: true,
        }];
        let notices = group(Blue, false, &facts);
        assert_eq!(texts(&notices), ["Red's capital moved"]);
        assert_eq!(notices[0].faction, Red);
        assert_eq!(notices[0].tile, Some(t(9)));
        // Beside a capture of another faction's capital.
        let facts = [
            facts[0],
            Fact::CapitalTaken {
                tile: t(3),
                by: Blue,
                from: Green,
            },
        ];
        assert_eq!(
            texts(&group(Blue, false, &facts)),
            ["Red's capital moved", "Blue took Green's capital"]
        );
    }

    #[test]
    fn r_ui_03_a_split_is_a_capital_founded_by_another_faction_than_the_mover() {
        let split = |faction, tile| Fact::CapitalMoved {
            tile: t(tile),
            faction,
            moved: false,
        };
        let notices = group(Blue, false, &[split(Yellow, 4), split(Yellow, 6)]);
        assert_eq!(texts(&notices), ["Yellow's territory split"]);
        assert_eq!(notices[0].tile, Some(t(6)), "the last new capital");
        assert_eq!(notices[0].faction, Yellow);
        // The mover's own new territory (a claim outside its lands) is no split.
        assert!(group(Blue, false, &[split(Blue, 2)]).is_empty());
    }

    #[test]
    fn r_ui_03_units_lost_in_combat_are_counted_per_faction_within_a_turn() {
        let lost = |faction, tile| Fact::UnitLost {
            tile: t(tile),
            faction,
            starved: false,
        };
        let notices = group(
            Blue,
            false,
            &[lost(Green, 1), lost(Red, 2), lost(Green, 3), lost(Green, 4)],
        );
        assert_eq!(texts(&notices), ["Red lost 1 unit", "Green lost 3 units"]);
        assert_eq!(notices[1].tile, Some(t(4)), "the last loss");
        assert_eq!(
            notices.iter().map(|n| n.faction).collect::<Vec<_>>(),
            [Red, Green]
        );
    }

    #[test]
    fn r_ui_03_starvation_counts_hungry_towns_and_starved_units() {
        let unfed = |tile| Fact::TownUnfed {
            tile: t(tile),
            faction: Red,
        };
        let starved = |faction, tile| Fact::UnitLost {
            tile: t(tile),
            faction,
            starved: true,
        };
        let notices = group(Red, false, &[unfed(1), unfed(2)]);
        assert_eq!(texts(&notices), ["Red cannot feed 2 towns"]);
        assert_eq!(notices[0].tile, Some(t(2)));
        assert_eq!(
            texts(&group(Red, false, &[unfed(1)])),
            ["Red cannot feed 1 town"]
        );
        assert_eq!(
            texts(&group(Red, false, &[starved(Red, 5)])),
            ["Red cannot feed 1 unit"]
        );
        let notices = group(
            Red,
            false,
            &[unfed(1), starved(Red, 5), starved(Red, 6), unfed(2)],
        );
        assert_eq!(texts(&notices), ["Red cannot feed 2 towns and 2 units"]);
        assert_eq!(notices[0].tile, Some(t(6)), "a starved unit before a town");
        // Starvation is never a combat loss.
        assert!(!texts(&notices).iter().any(|s| s.contains("lost")));
    }

    #[test]
    fn r_ui_03_the_end_of_a_faction_and_the_winner() {
        let facts = [
            Fact::Eliminated { faction: Green },
            Fact::Victory { faction: Blue },
            Fact::Eliminated { faction: Green },
        ];
        let notices = group(Blue, false, &facts);
        assert_eq!(texts(&notices), ["Green is out", "Blue wins"]);
        assert!(notices.iter().all(|n| n.tile.is_none()));
    }

    #[test]
    fn r_ui_03_an_opponent_turn_ends_with_its_summary() {
        let recruit = |faction, tile| Fact::UnitRecruited {
            tile: t(tile),
            faction,
        };
        let mut facts: Vec<Fact> = (0..5).map(|i| claim(i, None, Some(Blue))).collect();
        facts.push(claim(9, Some(Blue), Some(Red)));
        facts.extend([recruit(Blue, 1), recruit(Blue, 2), recruit(Red, 3)]);
        let notices = group(Blue, true, &facts);
        assert_eq!(texts(&notices), ["Blue: +4 tiles, 2 units recruited"]);
        assert_eq!((notices[0].faction, notices[0].tile), (Blue, None));
        assert_eq!(
            texts(&group(Blue, true, &[claim(1, Some(Blue), Some(Red))])),
            ["Blue: \u{2212}1 tile"]
        );
        assert_eq!(
            texts(&group(Blue, true, &[recruit(Blue, 1)])),
            ["Blue: 1 unit recruited"]
        );
        assert_eq!(texts(&group(Blue, true, &[])), ["Blue: no change"]);
        assert!(
            group(Blue, false, &facts).is_empty(),
            "the human's own commands have no summary, and claims alone no notice"
        );
    }

    #[test]
    fn r_ui_03_a_busy_turn_lists_its_notices_least_telling_first() {
        let facts = [
            Fact::Victory { faction: Blue },
            Fact::CapitalTaken {
                tile: t(7),
                by: Blue,
                from: Red,
            },
            Fact::Eliminated { faction: Red },
            Fact::UnitLost {
                tile: t(2),
                faction: Red,
                starved: false,
            },
            Fact::TownUnfed {
                tile: t(3),
                faction: Blue,
            },
            Fact::CapitalMoved {
                tile: t(8),
                faction: Green,
                moved: false,
            },
            Fact::CapitalMoved {
                tile: t(9),
                faction: Yellow,
                moved: true,
            },
            claim(7, Some(Red), Some(Blue)),
        ];
        assert_eq!(
            texts(&group(Blue, true, &facts)),
            [
                "Blue: +1 tile",
                "Blue cannot feed 1 town",
                "Red lost 1 unit",
                "Green's territory split",
                "Yellow's capital moved",
                "Blue took Red's capital",
                "Red is out",
                "Blue wins",
            ]
        );
        // Every line starts with the name of the faction it is coloured in.
        for n in group(Blue, true, &facts) {
            assert!(n.text.starts_with(n.faction.name()), "{n:?}");
        }
    }

    fn notice(text: &str) -> Notice {
        Notice::new(Red, text.to_owned(), None)
    }

    fn shown_texts(stack: &Notices) -> Vec<String> {
        stack
            .shown(false)
            .into_iter()
            .map(|s| s.notice.text)
            .collect()
    }

    #[test]
    fn r_ui_03_at_most_four_notices_and_the_oldest_go_first() {
        let mut stack = Notices::default();
        stack.push(vec![notice("a"), notice("b"), notice("c")], None);
        stack.push(vec![notice("d"), notice("e")], None);
        assert_eq!(stack.len(), MAX_NOTICES);
        assert_eq!(shown_texts(&stack), ["e", "d", "c", "b"], "newest first");
        stack.push(vec![], None);
        assert_eq!(stack.len(), MAX_NOTICES);
    }

    #[test]
    fn r_ui_03_a_long_match_never_grows_the_stack() {
        let mut stack = Notices::default();
        for i in 0..10_000 {
            stack.push(vec![notice(&i.to_string()); 3], Some(i));
            assert!(stack.len() <= MAX_NOTICES);
            if i % 7 == 0 {
                stack.advance(16.0);
            }
        }
        assert_eq!(stack.len(), MAX_NOTICES);
    }

    #[test]
    fn r_ui_03_on_a_frozen_clock_notices_stay_at_full_strength() {
        let mut stack = Notices::default();
        stack.push(vec![notice("a")], None);
        for _ in 0..100_000 {
            stack.advance(0.0);
        }
        let shown = stack.shown(false);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].opacity, 1.0);
        // A clock that runs back ages nothing either.
        stack.advance(-500.0);
        stack.advance(f64::NAN);
        assert_eq!(stack.shown(false)[0].opacity, 1.0);
    }

    #[test]
    fn r_ui_03_a_big_frame_gap_ages_a_notice_by_one_step_only() {
        let mut stack = Notices::default();
        stack.push(vec![notice("a")], None);
        stack.advance(1.0e9);
        stack.advance(f64::INFINITY);
        assert_eq!(stack.len(), 1, "a stall never eats a notice unread");
        // It is over after its full life in steps of at most `MAX_STEP_MS`, however big.
        let steps = ((NOTICE_MS + FADE_MS) / MAX_STEP_MS).ceil() as usize;
        for _ in 2..steps - 1 {
            stack.advance(60_000.0);
        }
        assert_eq!(stack.len(), 1);
        stack.advance(60_000.0);
        assert!(stack.is_empty());
    }

    #[test]
    fn r_ui_03_a_notice_holds_then_fades_on_the_frame_clock() {
        let mut stack = Notices::default();
        stack.push(vec![notice("a")], None);
        let frame = 1000.0 / 60.0;
        let mut t = 0.0;
        while t + frame < NOTICE_MS {
            stack.advance(frame);
            t += frame;
            assert_eq!(stack.shown(false)[0].opacity, 1.0, "at {t}");
        }
        let mut last = 1.0;
        while !stack.is_empty() {
            let now = stack.shown(false)[0].opacity;
            assert!(now <= last && now > 0.0, "{now} after {last}");
            assert_eq!(stack.shown(true)[0].opacity, 1.0, "reduced motion: no fade");
            last = now;
            stack.advance(frame);
            t += frame;
        }
        assert!(t >= NOTICE_MS + FADE_MS - frame && t < NOTICE_MS + FADE_MS + frame);
    }

    #[test]
    fn r_ui_03_opacity_holds_fades_and_ends() {
        assert_eq!(opacity(0.0, false), 1.0);
        assert_eq!(opacity(NOTICE_MS, false), 1.0);
        assert!((opacity(NOTICE_MS + FADE_MS / 2.0, false) - 0.5).abs() < 1e-6);
        assert_eq!(opacity(NOTICE_MS + FADE_MS, false), 0.0);
        assert_eq!(opacity(NOTICE_MS + FADE_MS - 1.0, true), 1.0);
        assert_eq!(opacity(NOTICE_MS + FADE_MS, true), 0.0);
        assert_eq!(opacity(f64::NAN, false), 0.0);
    }

    #[test]
    fn r_ui_03_an_undo_takes_back_the_notices_of_its_command_only() {
        let mut stack = Notices::default();
        stack.push(vec![notice("turn")], None);
        stack.push(vec![notice("first")], Some(1));
        stack.push(vec![notice("second"), notice("second too")], Some(2));
        stack.retract(2);
        assert_eq!(shown_texts(&stack), ["first", "turn"]);
        stack.retract(7);
        assert_eq!(stack.len(), 2);
    }

    #[test]
    fn notices_are_touch_sized_and_never_wider_than_allowed() {
        let line = 13.0;
        assert_eq!(
            notice_size(vec2(0.0, line), 300.0),
            vec2(MIN_TOUCH, MIN_TOUCH)
        );
        let s = notice_size(vec2(100.0, line), 300.0);
        assert_eq!(s, vec2(2.0 * PAD_X + CHIP + CHIP_GAP + 100.0, MIN_TOUCH));
        assert_eq!(notice_size(vec2(1000.0, line), 300.0).x, 300.0);
        assert_eq!(
            notice_size(vec2(1000.0, line), 10.0).x,
            MIN_TOUCH,
            "never below a touch"
        );
        assert_eq!(
            notice_size(vec2(200.0, 3.0 * line), 300.0).y,
            3.0 * line + 2.0 * PAD_Y,
            "a wrapped line grows the notice"
        );
    }

    #[test]
    fn the_stack_runs_down_from_the_top_and_stops_at_the_first_obstacle() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0));
        let sizes = [vec2(100.0, 40.0), vec2(200.0, 40.0), vec2(60.0, 40.0)];
        let rects = stack(screen, 50.0, 300.0, &sizes, &[]);
        assert_eq!(rects.len(), 3);
        for (r, s) in rects.iter().zip(sizes) {
            assert_eq!(r.size(), s);
            assert_eq!(r.center().x, 200.0, "centred");
        }
        assert_eq!(rects[0].top(), 50.0);
        assert_eq!(rects[1].top(), 50.0 + 40.0 + GAP);
        // The limit cuts the stack: the third would end below it.
        let rects = stack(screen, 50.0, 50.0 + 80.0 + GAP + 1.0, &sizes, &[]);
        assert_eq!(rects.len(), 2);
        // A panel in the way stops it, older notices included.
        let panel = Rect::from_min_size(pos2(250.0, 95.0), vec2(40.0, 10.0));
        let rects = stack(screen, 50.0, 300.0, &sizes, &[panel]);
        assert_eq!(rects.len(), 1, "the wide second notice meets the panel");
        assert!(stack(screen, 50.0, 60.0, &sizes, &[]).is_empty());
    }

    #[test]
    fn notices_narrow_to_pass_a_button_at_the_side() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 740.0));
        // The MENU button on a phone: 42 wide, 12 from the right edge.
        let menu = Rect::from_min_size(pos2(306.0, 48.0), vec2(42.0, 42.0));
        let width = clear_width(screen, 256.0, 66.0, &[menu]);
        assert_eq!(width, 2.0 * (306.0 - 180.0 - GAP));
        let notice = Rect::from_center_size(pos2(180.0, 86.0), vec2(width, 40.0));
        assert!(notice.right() + GAP <= menu.left());
        // A button above the stack, or one across the centre, narrows nothing.
        assert_eq!(clear_width(screen, 256.0, 100.0, &[menu]), 256.0);
        let wide = Rect::from_min_size(pos2(100.0, 48.0), vec2(200.0, 42.0));
        assert_eq!(clear_width(screen, 256.0, 66.0, &[wide]), 256.0);
        // On its left too, and never below a touch.
        let left = Rect::from_min_size(pos2(12.0, 48.0), vec2(42.0, 42.0));
        assert_eq!(
            clear_width(screen, 256.0, 66.0, &[left]),
            2.0 * (180.0 - 54.0 - GAP)
        );
        let huge = Rect::from_min_size(pos2(181.0, 48.0), vec2(170.0, 42.0));
        assert_eq!(clear_width(screen, 256.0, 66.0, &[huge]), MIN_TOUCH);
    }

    #[test]
    fn the_room_is_between_the_status_panel_and_the_bar() {
        let screen = Rect::from_min_size(pos2(0.0, 40.0), vec2(400.0, 700.0));
        let status = Rect::from_min_size(pos2(100.0, 52.0), vec2(200.0, 60.0));
        let bar = Rect::from_min_size(pos2(50.0, 600.0), vec2(300.0, 60.0));
        let room = Room::between(screen, Some(status), Some(bar), None);
        assert_eq!(room.top, status.bottom() + GAP);
        assert_eq!(room.limit, bar.top() - GAP);
        let room = Room::between(screen, None, None, None);
        assert_eq!(room.top, screen.top() + EDGE);
        assert_eq!(room.limit, screen.bottom() - EDGE);
        let room = Room::between(screen, None, None, Some(500.0));
        assert_eq!(room.limit, 500.0 - GAP);
    }
}
