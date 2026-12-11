//! What the HUD shows and what it asks for: plain data the app fills and applies, and the pure
//! functions that turn it into the prototype's strings (hex-planet.html 2814–2833, 2864–2875,
//! 2994).

use cl_model::world::tile_count;
use cl_model::{Cover, TileId};

use crate::game::{GameAction, MatchInfo};

/// What a tap on a tile does: the prototype's `clickMode`. Declaration order is the order of the
/// debug panel's `Click` segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ClickMode {
    /// `territory`: claim or release a land tile.
    Claim,
    /// `terrain`: raise sea to land or sink land to sea.
    Sculpt,
    /// `fields`: lay or lift farmland.
    Fields,
    /// `forest`: plant or fell a wood.
    Forest,
    /// `houses`: build or raze a village. The prototype opens in this mode.
    #[default]
    Houses,
}

impl ClickMode {
    /// Every mode, in the segment's order.
    pub const ALL: [ClickMode; 5] = [
        ClickMode::Claim,
        ClickMode::Sculpt,
        ClickMode::Fields,
        ClickMode::Forest,
        ClickMode::Houses,
    ];

    /// The modes on the painting rail, top to bottom. Claim and sculpt are instrumentation only.
    pub const RAIL: [ClickMode; 3] = [ClickMode::Fields, ClickMode::Forest, ClickMode::Houses];

    /// Label in the debug panel's `Click` segment.
    pub fn label(self) -> &'static str {
        match self {
            ClickMode::Claim => "Claim",
            ClickMode::Sculpt => "Sculpt",
            ClickMode::Fields => "Fields",
            ClickMode::Forest => "Forest",
            ClickMode::Houses => "Houses",
        }
    }

    /// Tooltip of the mode's button on the painting rail (its `title`).
    pub fn rail_title(self) -> &'static str {
        match self {
            ClickMode::Houses => "Town",
            other => other.label(),
        }
    }

    /// The cover a tap lays, for the three painting modes.
    pub fn cover(self) -> Option<Cover> {
        match self {
            ClickMode::Claim | ClickMode::Sculpt => None,
            ClickMode::Fields => Some(Cover::Field),
            ClickMode::Forest => Some(Cover::Forest),
            ClickMode::Houses => Some(Cover::Town),
        }
    }
}

/// The pixel scales the `Pixel size` segment offers.
pub const PIXEL_SCALES: [u32; 4] = [1, 2, 3, 4];

/// The toggles and modes of the debug panel, owned by the app. Defaults are the prototype's
/// (`hex-planet.html` 2883–2884).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Screen pixels per render texel.
    pub pixel_scale: u32,
    /// Atmosphere shell and halo shown.
    pub air: bool,
    /// Cloud decks shown.
    pub clouds: bool,
    /// Debug edge ribbons shown.
    pub edges: bool,
    /// Slow idle rotation once a flick has died.
    pub drift: bool,
    /// What a tap on a tile does.
    pub mode: ClickMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            pixel_scale: 3,
            air: true,
            clouds: true,
            edges: false,
            drift: false,
            mode: ClickMode::default(),
        }
    }
}

impl Settings {
    /// Applies the actions that only change a setting. Returns `true` when `action` was one of
    /// them; world edits and size changes are the app's to carry out.
    pub fn apply(&mut self, action: HudAction) -> bool {
        match action {
            HudAction::SetPixelScale(s) => self.pixel_scale = s,
            HudAction::SetAir(on) => self.air = on,
            HudAction::SetClouds(on) => self.clouds = on,
            HudAction::SetEdges(on) => self.edges = on,
            HudAction::SetDrift(on) => self.drift = on,
            HudAction::SetMode(m) => self.mode = m,
            HudAction::SetFrequency(_)
            | HudAction::NewContinents
            | HudAction::ClearTerritory
            | HudAction::ClearCover
            | HudAction::Game(_)
            | HudAction::Centre(_) => return false,
        }
        true
    }
}

/// What the app should do after a HUD interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudAction {
    /// Show the world of this frequency, building it if no cached one exists.
    SetFrequency(u8),
    /// Change the pixel scale.
    SetPixelScale(u32),
    /// Show or hide the atmosphere and its halo.
    SetAir(bool),
    /// Show or hide the cloud decks.
    SetClouds(bool),
    /// Show or hide the debug edge ribbons.
    SetEdges(bool),
    /// Turn the idle drift on or off.
    SetDrift(bool),
    /// Change what a tap on a tile does.
    SetMode(ClickMode),
    /// Reroll the current size's continents; territory does not survive it.
    NewContinents,
    /// Release every claimed tile.
    ClearTerritory,
    /// Strip every tile of its cover.
    ClearCover,
    /// A game button: a command for the current faction, or undo.
    Game(GameAction),
    /// A tap on a notice that names this tile: centre the camera on it (R-UI-03).
    Centre(TileId),
}

/// Farmland counts, present when any field grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldCount {
    /// Tiles under farmland.
    pub tiles: usize,
    /// Parcels the zones were cut into.
    pub parcels: usize,
    /// Parcels that carry a fence.
    pub fences: usize,
}

/// Forest counts, present when any wood grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WoodCount {
    /// Tiles under forest.
    pub tiles: usize,
    /// Tree crowns standing on them.
    pub crowns: usize,
}

/// Village counts, present when any village stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TownCount {
    /// Tiles under villages.
    pub tiles: usize,
    /// Houses standing on them.
    pub houses: usize,
}

/// The readout's statistics: the prototype's `updateStats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Readout {
    /// Tiles on the planet.
    pub tiles: usize,
    /// Pentagons among them, always twelve.
    pub pentagons: usize,
    /// Tiles a pawn crosses to circle the planet.
    pub around: u32,
    /// Land tiles.
    pub land: usize,
    /// Farmland, `None` when nothing grows.
    pub fields: Option<FieldCount>,
    /// Woods, `None` when nothing grows.
    pub wood: Option<WoodCount>,
    /// Villages, `None` when none stand.
    pub town: Option<TownCount>,
    /// Claimed tiles.
    pub territory: usize,
}

impl Readout {
    /// The rows of the stats grid as `(label, value)`, in the prototype's order and wording.
    pub fn rows(&self) -> [(&'static str, String); 9] {
        let sea = self.tiles.saturating_sub(self.land);
        let hexes = self.tiles.saturating_sub(self.pentagons);
        [
            ("Tiles", self.tiles.to_string()),
            ("Hex / Pent", format!("{hexes} / {}", self.pentagons)),
            ("Around", self.around.to_string()),
            ("Land / Sea", format!("{} / {sea}", self.land)),
            (
                "Field tiles",
                self.fields.map_or(0, |f| f.tiles).to_string(),
            ),
            (
                "Parcels",
                self.fields.map_or_else(
                    || "0".to_owned(),
                    |f| format!("{} / {} fenced", f.parcels, f.fences),
                ),
            ),
            (
                "Wood tiles",
                self.wood.map_or_else(
                    || "0".to_owned(),
                    |w| format!("{} / {} trees", w.tiles, w.crowns),
                ),
            ),
            (
                "Town tiles",
                self.town.map_or_else(
                    || "0".to_owned(),
                    |t| format!("{} / {} houses", t.tiles, t.houses),
                ),
            ),
            ("Territory", self.territory.to_string()),
        ]
    }
}

/// The tile the readout describes: the hovered one, else the last one tapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileLine {
    /// Its id.
    pub id: TileId,
    /// Land rather than sea.
    pub land: bool,
    /// One of the twelve pentagons.
    pub pentagon: bool,
    /// What stands on it.
    pub cover: Cover,
    /// Inside a territory.
    pub claimed: bool,
}

/// A run of the tile line: the prototype's plain text is teal, its `<em>` muted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The text.
    pub text: String,
    /// Drawn in the muted colour.
    pub muted: bool,
}

impl Span {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            muted: false,
        }
    }

    fn muted(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            muted: true,
        }
    }
}

/// The tile line under the stats: the prototype's `writeTileLine`.
pub fn tile_line(tile: Option<&TileLine>) -> Vec<Span> {
    let Some(t) = tile else {
        return vec![Span::muted("Click a land tile to claim it")];
    };
    let shape = if t.pentagon { "pentagon" } else { "hexagon" };
    if !t.land {
        return vec![
            Span::plain(format!("#{} · sea · {shape} · ", t.id.0)),
            Span::muted("not claimable"),
        ];
    }
    let mut spans = vec![Span::plain(format!("#{} · land · {shape} · ", t.id.0))];
    spans.push(match cover_label(t.cover) {
        Some(c) => Span::plain(c),
        None => Span::muted("bare"),
    });
    spans.push(Span::plain(if t.claimed {
        " · claimed"
    } else {
        " · unclaimed"
    }));
    spans
}

/// How the tile line names a cover; `None` for bare ground. The prototype knows only the three
/// painted covers; a capital, which only a match places, is named as such.
pub fn cover_label(cover: Cover) -> Option<&'static str> {
    match cover {
        Cover::None => None,
        Cover::Field => Some("fields"),
        Cover::Forest => Some("forest"),
        Cover::Town => Some("houses"),
        Cover::Capital => Some("capital"),
    }
}

/// The number beside the size slider: tiles on a sphere of frequency `n` (`labelFor`).
pub fn tiles_label(n: u8) -> String {
    tile_count(n).to_string()
}

/// Everything the HUD displays; the app fills it each frame.
#[derive(Debug, Clone, PartialEq)]
pub struct HudInfo {
    /// The stats grid.
    pub readout: Readout,
    /// The tile under the pointer, else the last one tapped.
    pub tile: Option<TileLine>,
    /// Hex-sphere frequency of the world on show.
    pub frequency: u8,
    /// Its seed.
    pub seed: u32,
    /// Low-resolution target size in texels.
    pub target: (u32, u32),
    /// Build identifier shown in the readout's title.
    pub build: &'static str,
    /// The panel's toggles and modes.
    pub settings: Settings,
    /// The game HUD's content: nothing, the offer to start a match, or the match.
    pub game: MatchInfo,
    /// The match's notices on screen, newest first (R-UI-03); drawn only with a match.
    pub notices: Vec<crate::ShownNotice>,
}

impl Default for HudInfo {
    fn default() -> Self {
        Self {
            readout: Readout::default(),
            tile: None,
            frequency: cl_model::world::MIN_FREQUENCY,
            seed: 0,
            target: (0, 0),
            build: "",
            settings: Settings::default(),
            game: MatchInfo::None,
            notices: Vec::new(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn defaults_are_the_prototypes() {
        // `drift=false, showEdges=false, showAir=true, showClouds=true, pixelScale=3,
        // clickMode='houses'`.
        let s = Settings::default();
        assert_eq!(s.pixel_scale, 3);
        assert!(s.air && s.clouds && !s.edges && !s.drift);
        assert_eq!(s.mode, ClickMode::Houses);
        assert_eq!(PIXEL_SCALES, [1, 2, 3, 4]);
    }

    #[test]
    fn modes_keep_the_segment_order_and_labels() {
        let labels: Vec<_> = ClickMode::ALL.iter().map(|m| m.label()).collect();
        assert_eq!(labels, ["Claim", "Sculpt", "Fields", "Forest", "Houses"]);
        let titles: Vec<_> = ClickMode::RAIL.iter().map(|m| m.rail_title()).collect();
        assert_eq!(titles, ["Fields", "Forest", "Town"]);
        assert_eq!(ClickMode::Claim.cover(), None);
        assert_eq!(ClickMode::Sculpt.cover(), None);
        assert_eq!(ClickMode::Fields.cover(), Some(Cover::Field));
        assert_eq!(ClickMode::Forest.cover(), Some(Cover::Forest));
        assert_eq!(ClickMode::Houses.cover(), Some(Cover::Town));
    }

    #[test]
    fn settings_apply_only_the_setting_actions() {
        let mut s = Settings::default();
        assert!(s.apply(HudAction::SetPixelScale(1)));
        assert!(s.apply(HudAction::SetAir(false)));
        assert!(s.apply(HudAction::SetClouds(false)));
        assert!(s.apply(HudAction::SetEdges(true)));
        assert!(s.apply(HudAction::SetDrift(true)));
        assert!(s.apply(HudAction::SetMode(ClickMode::Sculpt)));
        let expected = Settings {
            pixel_scale: 1,
            air: false,
            clouds: false,
            edges: true,
            drift: true,
            mode: ClickMode::Sculpt,
        };
        assert_eq!(s, expected);
        for a in [
            HudAction::SetFrequency(4),
            HudAction::NewContinents,
            HudAction::ClearTerritory,
            HudAction::ClearCover,
            HudAction::Game(GameAction::EndTurn),
        ] {
            assert!(!s.apply(a), "{a:?} is not a setting");
            assert_eq!(s, expected, "{a:?} changed a setting");
        }
    }

    #[test]
    fn readout_rows_follow_update_stats() {
        let r = Readout {
            tiles: 642,
            pentagons: 12,
            around: 25,
            land: 260,
            fields: Some(FieldCount {
                tiles: 31,
                parcels: 80,
                fences: 12,
            }),
            wood: Some(WoodCount {
                tiles: 40,
                crowns: 700,
            }),
            town: Some(TownCount {
                tiles: 9,
                houses: 52,
            }),
            territory: 3,
        };
        let rows = r.rows();
        let expect = [
            ("Tiles", "642"),
            ("Hex / Pent", "630 / 12"),
            ("Around", "25"),
            ("Land / Sea", "260 / 382"),
            ("Field tiles", "31"),
            ("Parcels", "80 / 12 fenced"),
            ("Wood tiles", "40 / 700 trees"),
            ("Town tiles", "9 / 52 houses"),
            ("Territory", "3"),
        ];
        for ((k, v), (ek, ev)) in rows.iter().zip(expect) {
            assert_eq!((*k, v.as_str()), (ek, ev));
        }
    }

    #[test]
    fn missing_cover_reads_as_zero() {
        // `f?f.tiles:0`, `f?…:'0'`: a world with nothing growing shows bare zeros, no "/ …".
        let rows = Readout::default().rows();
        for (k, v) in &rows[4..8] {
            assert_eq!(v, "0", "{k}");
        }
    }

    #[test]
    fn tile_line_matches_write_tile_line() {
        assert_eq!(text(&tile_line(None)), "Click a land tile to claim it");
        assert!(tile_line(None)[0].muted);

        let sea = TileLine {
            id: TileId(7),
            land: false,
            pentagon: true,
            cover: Cover::None,
            claimed: false,
        };
        let spans = tile_line(Some(&sea));
        assert_eq!(text(&spans), "#7 · sea · pentagon · not claimable");
        assert!(!spans[0].muted && spans[1].muted);

        let mut land = TileLine {
            id: TileId(300),
            land: true,
            pentagon: false,
            cover: Cover::None,
            claimed: false,
        };
        let spans = tile_line(Some(&land));
        assert_eq!(text(&spans), "#300 · land · hexagon · bare · unclaimed");
        assert!(spans[1].muted, "bare is the em");
        land.cover = Cover::Town;
        land.claimed = true;
        let spans = tile_line(Some(&land));
        assert_eq!(text(&spans), "#300 · land · hexagon · houses · claimed");
        assert!(spans.iter().all(|s| !s.muted));
        assert_eq!(cover_label(Cover::Field), Some("fields"));
        assert_eq!(cover_label(Cover::Forest), Some("forest"));
    }

    #[test]
    fn slider_label_is_the_tile_count() {
        assert_eq!(tiles_label(2), "42");
        assert_eq!(tiles_label(8), "642");
        assert_eq!(tiles_label(12), "1442");
    }
}
