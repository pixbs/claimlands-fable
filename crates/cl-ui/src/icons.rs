//! The prototype's pixel icons (hex-planet.html 122–135): `<svg viewBox="0 0 12 12">` paths made
//! only of whole-unit rectangles, drawn with `shape-rendering: crispEdges`.

use egui::{Color32, Painter, Rect, pos2, vec2};

/// Side of every icon's view box, in icon units.
pub const GRID: f32 = 12.0;

/// One `M x y h w v h H x z` subpath: a rectangle in icon units with the `opacity` of its path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    /// Left edge.
    pub x: u8,
    /// Top edge.
    pub y: u8,
    /// Width.
    pub w: u8,
    /// Height.
    pub h: u8,
    /// The path's `opacity`.
    pub alpha: f32,
}

/// Opacity of the back rows of the fields icon.
pub(crate) const FIELD_BACK: f32 = 0.55;
/// Opacity of the second tree and of the house body.
pub(crate) const SECOND: f32 = 0.62;

const fn block(x: u8, y: u8, w: u8, h: u8, alpha: f32) -> Block {
    Block { x, y, w, h, alpha }
}

/// Three bars: the debug toggle.
pub const MENU: [Block; 3] = [
    block(1, 2, 10, 1, 1.0),
    block(1, 5, 10, 1, 1.0),
    block(1, 8, 10, 1, 1.0),
];

/// Three furrowed strips, the middle one in front.
pub const FIELDS: [Block; 3] = [
    block(1, 2, 10, 2, FIELD_BACK),
    block(1, 5, 10, 2, 1.0),
    block(1, 8, 10, 2, FIELD_BACK),
];

/// Two stepped conifers, the second one behind.
pub const FOREST: [Block; 9] = [
    block(4, 1, 1, 1, 1.0),
    block(3, 2, 3, 1, 1.0),
    block(2, 3, 5, 1, 1.0),
    block(1, 4, 7, 1, 1.0),
    block(4, 5, 1, 5, 1.0),
    block(9, 4, 1, 1, SECOND),
    block(8, 5, 3, 1, SECOND),
    block(7, 6, 5, 1, SECOND),
    block(9, 7, 1, 3, SECOND),
];

/// A stepped roof over a house body.
pub const TOWN: [Block; 6] = [
    block(6, 1, 1, 1, 1.0),
    block(5, 2, 3, 1, 1.0),
    block(4, 3, 5, 1, 1.0),
    block(3, 4, 7, 1, 1.0),
    block(2, 5, 9, 1, 1.0),
    block(3, 6, 7, 5, SECOND),
];

/// Paints `icon` filling `rect`, which should be square, in `color`.
pub fn paint(painter: &Painter, rect: Rect, icon: &[Block], color: Color32) {
    let unit = rect.width() / GRID;
    for b in icon {
        let min = rect.min + vec2(f32::from(b.x) * unit, f32::from(b.y) * unit);
        let r = Rect::from_min_size(
            pos2(min.x, min.y),
            vec2(f32::from(b.w) * unit, f32::from(b.h) * unit),
        );
        painter.rect_filled(r, 0.0, color.gamma_multiply(b.alpha));
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn every_block_stays_inside_the_view_box() {
        for (name, icon) in [
            ("menu", &MENU[..]),
            ("fields", &FIELDS[..]),
            ("forest", &FOREST[..]),
            ("town", &TOWN[..]),
        ] {
            for b in icon {
                assert!(
                    f32::from(b.x + b.w) <= GRID && f32::from(b.y + b.h) <= GRID,
                    "{name}: {b:?} leaves the 12×12 box"
                );
                assert!(b.w > 0 && b.h > 0, "{name}: {b:?} is empty");
                assert!((0.0..=1.0).contains(&b.alpha), "{name}: {b:?}");
            }
        }
    }

    #[test]
    fn blocks_of_one_icon_never_overlap() {
        // A path's subpaths are disjoint in the prototype, so no texel is painted twice and the
        // translucent rows keep their exact opacity.
        for icon in [&MENU[..], &FIELDS[..], &FOREST[..], &TOWN[..]] {
            for (i, a) in icon.iter().enumerate() {
                for b in &icon[i + 1..] {
                    let apart = a.x + a.w <= b.x
                        || b.x + b.w <= a.x
                        || a.y + a.h <= b.y
                        || b.y + b.h <= a.y;
                    assert!(apart, "{a:?} overlaps {b:?}");
                }
            }
        }
    }
}
