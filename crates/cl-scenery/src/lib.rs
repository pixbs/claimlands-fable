//! Procedural meshes from a world snapshot: the visible planet as plain `MeshData`.
#![forbid(unsafe_code)]

mod border;
mod capitals;
mod castle;
mod fields;
mod forest;
mod houses;
mod pick;
mod poly;
mod shells;
mod space;
mod stars;
mod terrain;
mod units;
mod zones;

pub use border::{
    BARE_LIFT, BORDER_TEXELS, COVER_CLEAR_PX, FIELD_LIFT_PX, FOREST_TOP_PX, HOUSE_TOP_PX,
    HOVER_COLOR, RING_MIN_LIFT, RING_OVER_BORDER, TERRITORY_COLOR, TERRITORY_TINT, build_border,
    cover_lift, hover_ring, paint_territory, paint_tile, territory_tint,
};
pub use capitals::{
    BANNER_TONES, BANNER_UNOWNED, CASTLE_EPS, CASTLE_OPENING, CASTLE_POLE, CASTLE_RECESS,
    CASTLE_STONE, CASTLE_TOP_MAX_WP, CapitalRefresh, Capitals, Castle, DOOR_WP, GATE_HEADROOM,
    MERLON_PITCH, MERLON_WP, PENNANT, POLE_WP, Part, TILE_FIT_TRIES, Tone, WINDOW_DROP,
    WINDOW_SILL_MIN, banner_tone, build_capitals, capital_plan, capital_refresh, capital_seed,
    castle_parts,
};
pub use castle::{
    Block, Building, CASTLE_ATTEMPTS, CASTLE_INSET, CASTLE_R, Family, Flag, GATE_GAP, Gate,
    PATH_END, PATH_W, Plan, Role, Selection, TOWER_WP, Violation, WALL_WP, WING_CHANCE,
    castle_hash, generate, inside, overlap, validate,
};
pub use fields::{
    FARM_SPAN, FIELD_MIN_PX2, FIELD_SALT, FIELD_TRIM, Fields, PARCEL_MAX, PARCEL_MIN, POST_CHANCE,
    POST_SIDE, POST_STEP, POST_TALL, POST_TOP, POST_W, SLIVER_PX2, THIN_PX, build_fields,
};
pub use forest::{
    BUSH_CHANCE, BUSH_MARGIN_PX, CANOPY_BODY, CANOPY_ZONE_F, CANOPY_ZONES, CROWN_JIT, CROWN_PX,
    CROWN_STEP, FLOOR_GROW, FLOOR_LIFT_PX, FLOOR_R_MIN, FLOOR_SHADE, FOREST_SALT, FOREST_SPAN,
    Forest, TREE_H_PX, TREE_MAX, TREE_MIN, TREE_SINK_PX, VIGOUR_F, build_forest,
};
pub use houses::{
    CHIM_ODDS, CHIM_PX, CHIM_RISE_MAX, CHIM_RISE_MIN, DOOR_H, DOOR_W, HOUSE_LEN_MAX, HOUSE_LEN_MIN,
    HOUSE_ODDS, HOUSE_OPEN, HOUSE_ROOF, HOUSE_ROT_JIT, HOUSE_SALT, HOUSE_SINK, HOUSE_SPAN,
    HOUSE_SPAN_MAX, HOUSE_SPAN_MIN, HOUSE_TURNS, HOUSE_WALLS, Houses, L_CHANCE, PLOT_JIT, PLOT_PX,
    RIDGE_CAP_PX, ROOF_LIP, ROOF_OVER, STRIPE_ODDS, STRIPE_PX, VERGE_ODDS, VERGE_PX, WALL_MAX,
    WALL_MIN, WIN_PX, build_houses,
};
pub use pick::{Ray, pick};
pub use poly::{
    Poly, clip_half, clip_to_hull, dedupe, hull_at, mitre_offset, parcel_split, poly_area,
    poly_thickness, trim_convex,
};
pub use shells::{
    Clouds, Deck, HOLE_CORE, HOLE_DEG_FAR, HOLE_DEG_NEAR, HOLE_REST_IN, HOLE_REST_OPEN,
    HOLE_REST_OUT, SEE_FAR, SEE_MIN, SEE_NEAR, Shell, build_atmosphere, build_cloud_shell,
    build_clouds, hole_at, hole_rest,
};
pub use space::{
    ARM_DIM, FLICKER_LEVELS, FLICKER_MS, FLICKER_SHARE, PLUS_SHARE, SKY_CORE, SKY_RIM,
    STAR_DENSITY, STAR_INSET, STAR_TONES, Space, Star, build_space, step_stars,
};
pub use stars::{
    STAR_BACK, STAR_BOSS_WP, STAR_CLIP_WP, STAR_EDGE, STAR_FRONT, STAR_INNER_WP, STAR_PERIOD_S,
    STAR_POINTS, STAR_RADIUS_WP, STAR_RIM_WP, StarClock, StarPlaces, build_stars, star_lift,
    star_spin,
};
pub use terrain::{EDGE_HALF_PX, EDGE_LIFT, FOAM_LIFT, FOAM_V, Terrain, build_terrain};
pub use units::{
    CAPITAL_TOP_WP, FACTION_TINTS, Figure, KNIGHT_TOP_WP, PAWN_A_TOP_WP, PAWN_B_TOP_WP, PawnLook,
    SHIELD_TURN_DEG, Stand, UNIT_CLEARANCE_WP, UNIT_DECAL_WP, UNIT_METAL, UNIT_SKIN, UNIT_WOOD,
    UnitLook, WARRIOR_TOP_WP, build_units, build_units_except, cover_top, subject_top, unit_floor,
    unit_height,
};
pub use zones::{ZoneFrame, Zones, cover_zones, ring_normal, zone_frame};
