//! Where the cards of Cascade 3D are, at every moment of a flip. Free of GTK, so that it can be tested.

pub const CARD_W: f64 = 430.0;
pub const CARD_H: f64 = 285.0;
pub const STAGE_W: f64 = 760.0;
pub const STAGE_H: f64 = 440.0;
const FRONT_X: f64 = 255.0;
const FRONT_Y: f64 = 128.0;
// What changes for every card further back
const DEPTH_DX: f64 = 56.0;
const DEPTH_DY: f64 = 28.0;
const DEPTH_DW: f64 = 34.0;
const DEPTH_DH: f64 = 22.0;
const MAX_BACK_DEPTH: f64 = 4.0;
// The front card leaving towards the viewer
const EXIT_DX: f64 = 145.0;
const EXIT_DY: f64 = 68.0;
const EXIT_DW: f64 = 48.0;
const EXIT_DH: f64 = 32.0;
pub const OPEN_MS: f64 = 240.0;
pub const FLIP_MS: f64 = 380.0;
pub const CLOSE_MS: f64 = 200.0;
const OPEN_SCALE: f64 = 0.88;
const OPEN_DX: f64 = 38.0;
const OPEN_DY: f64 = 20.0;

pub fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn ease_in_cubic(t: f64) -> f64 {
    t.clamp(0.0, 1.0).powi(3)
}

/// 0 is the front, more is further back, less than 0 is leaving. A card that has just passed the
/// front stays on the leaving side until it has faded, and then comes back at the end of the stack.
fn depth(card: usize, position: f64, cards: usize) -> f64 {
    if cards <= 1 {
        return 0.0;
    }
    let cards = cards as f64;
    let depth = (card as f64 - position).rem_euclid(cards);
    if depth > cards - 1.0 { depth - cards } else { depth }
}

pub fn front_card(position: f64, cards: usize) -> usize {
    if cards == 0 { 0 } else { (position.round_ties_even() as i64).rem_euclid(cards as i64) as usize }
}

/// How many flips bring a card to the front, the short way round
pub fn flips_to(card: usize, position: f64, cards: usize) -> i64 {
    let flips = (card as i64 - front_card(position, cards) as i64).rem_euclid(cards.max(1) as i64);
    if flips > cards as i64 / 2 { flips - cards as i64 } else { flips }
}

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub opacity: f64,
    pub visible: bool,
    pub front: bool,
    pub depth: f64,
}

/// `open` goes from 0 to 1 while Cascade opens, and `shown` from 1 to 0 while it closes.
fn pose(depth: f64, open: f64, shown: f64) -> Pose {
    let life = open * shown;
    let (mut width, mut height, mut x, mut y, opacity, in_reach);
    if depth >= 0.0 {
        let size = OPEN_SCALE + (1.0 - OPEN_SCALE) * open;
        width = (CARD_W - depth * DEPTH_DW) * size;
        height = (CARD_H - depth * DEPTH_DH) * size;
        x = FRONT_X - depth * DEPTH_DX - (1.0 - open) * OPEN_DX;
        y = FRONT_Y - depth * DEPTH_DY - (1.0 - open) * OPEN_DY;
        opacity = ((MAX_BACK_DEPTH - depth) / MAX_BACK_DEPTH).clamp(0.0, 1.0) * life;
        in_reach = depth < MAX_BACK_DEPTH;
    } else {
        let exit = -depth;
        width = CARD_W + exit * EXIT_DW;
        height = CARD_H + exit * EXIT_DH;
        x = FRONT_X + exit * EXIT_DX;
        y = FRONT_Y + exit * EXIT_DY;
        opacity = (1.0 - exit * 1.08).clamp(0.0, 1.0) * life;
        in_reach = exit < 1.02;
    }
    // Closing moves everything back a little, so that it does not just vanish.
    x += (1.0 - shown) * 28.0;
    y += (1.0 - shown) * 18.0;
    width *= 0.92 + 0.08 * shown;
    height *= 0.92 + 0.08 * shown;

    let visible = in_reach && opacity > 0.004;
    Pose {
        x,
        y,
        scale_x: (width / CARD_W).max(0.05),
        scale_y: (height / CARD_H).max(0.05),
        opacity,
        visible,
        front: visible && (-0.18..=0.42).contains(&depth),
        depth,
    }
}

pub fn poses(position: f64, cards: usize, open: f64, shown: f64) -> Vec<Pose> {
    (0..cards).map(|card| pose(depth(card, position, cards), open.clamp(0.0, 1.0), shown.clamp(0.0, 1.0))).collect()
}

/// The cards from back to front, in which order they have to be drawn
pub fn paint_order(poses: &[Pose]) -> Vec<usize> {
    let mut order: Vec<_> = (0..poses.len()).collect();
    order.sort_by(|a, b| poses[*b].depth.total_cmp(&poses[*a].depth));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_rest() {
        let poses = poses(0.0, 5, 1.0, 1.0);
        assert_eq!((poses[0].x, poses[0].y, poses[0].scale_x, poses[0].opacity), (FRONT_X, FRONT_Y, 1.0, 1.0));
        assert!(poses[0].front && !poses[1].front && poses[1].x < poses[0].x && poses[1].y < poses[0].y);
        assert_eq!(paint_order(&poses), [4, 3, 2, 1, 0]);
    }

    #[test]
    fn a_passed_card_leaves_before_it_joins_the_back() {
        for (card, position, wanted) in [(0, 0.0, 0.0), (4, 0.0, 4.0), (0, 0.25, -0.25), (1, 0.25, 0.75), (0, 1.0, 4.0)] {
            assert!((depth(card, position, 5) - wanted).abs() < 1e-9);
        }
    }

    #[test]
    fn a_flip_never_jumps() {
        for (cards, direction) in [(5, 1.0), (5, -1.0), (9, 1.0)] {
            let mut before = poses(0.0, cards, 1.0, 1.0);
            for frame in 1..=24 {
                let now = poses(ease_out_cubic(frame as f64 / 24.0) * direction, cards, 1.0, 1.0);
                for (a, b) in before.iter().zip(&now) {
                    if a.visible && b.visible {
                        assert!((a.x - b.x).abs() < 30.0 && (a.y - b.y).abs() < 30.0, "{a:?} {b:?}");
                    } else {
                        assert!(a.opacity.max(b.opacity) < 0.25, "{a:?} {b:?}");
                    }
                }
                before = now;
            }
        }
    }

    #[test]
    fn the_front_and_the_short_way_round() {
        assert_eq!([front_card(-1.0, 5), front_card(5.0, 5), front_card(2.4, 5), front_card(0.0, 0)], [4, 0, 2, 0]);
        assert_eq!([flips_to(4, 0.0, 5), flips_to(2, 0.0, 5), flips_to(0, 4.0, 5), flips_to(1, 1.0, 5)], [-1, 2, 1, 0]);
    }

    #[test]
    fn closing_fades_everything() {
        assert!(poses(0.0, 4, 1.0, 0.0).iter().all(|pose| !pose.visible));
        assert!(poses(0.0, 4, 0.0, 1.0).iter().all(|pose| !pose.visible));
    }
}
