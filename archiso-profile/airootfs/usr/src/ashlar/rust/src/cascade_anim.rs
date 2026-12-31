//! Where the cards of Cascade 3D are, at every moment of a flip. Free of GTK, so that it can be tested.

/// The front card, as a part of the screen. The stack is in the middle.
const CARD: f64 = 0.62;
/// Room for the title above the cards
const TOP: f64 = 46.0;
/// This many cards show behind the front one. The next fades out.
const BEHIND: f64 = 3.0;
const MAX_BACK_DEPTH: f64 = 4.0;
// What changes for every card further back: how far it sticks out, as a part of the screen, and how much smaller it is
const DEPTH_DX: f64 = 0.038;
const DEPTH_DY: f64 = 0.031;
const DEPTH_SHRINK: f64 = 0.055;
// The front card leaving to the right, towards the viewer, as a part of its size
const EXIT_DX: f64 = 0.46;
const EXIT_DY: f64 = 0.02;
const EXIT_GROW: f64 = 0.06;
pub const OPEN_MS: f64 = 240.0;
pub const FLIP_MS: f64 = 300.0;
pub const CLOSE_MS: f64 = 200.0;
const OPEN_SCALE: f64 = 0.88;
/// A finger that lets go moves the stack on as if it had gone on for this many seconds.
const GLIDE_S: f64 = 0.16;
/// Momentum adds at most this many cards. A fast flick must not skip a row of windows.
const GLIDE_CARDS: f64 = 0.45;
/// A swipe of this length always goes to another card.
const SWIPE: f64 = 26.0;
/// A finger flips a card for each such part of the screen's long side, about 35 mm. The cards run ahead of the finger:
/// when they stayed under it, one card took 7 cm.
const TRAVEL: f64 = 0.165;
/// Up closes a window, so that has to be meant.
const CLOSE_SWIPE: f64 = 55.0;

/// How big the cards are, and where the front one is. The stack fills most of the screen.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub card_w: f64,
    pub card_h: f64,
    front_x: f64,
    front_y: f64,
    back_dx: f64,
    back_dy: f64,
    /// How far a finger moves for one card
    travel: f64,
}

impl Layout {
    pub fn of_screen(width: f64, height: f64) -> Layout {
        let (back_dx, back_dy) = (width * DEPTH_DX, height * DEPTH_DY);
        let (card_w, card_h) = ((width * CARD).floor(), (height * CARD).floor());
        Layout {
            card_w,
            card_h,
            front_x: ((width - card_w + BEHIND * back_dx) / 2.0).floor(),
            front_y: ((height + TOP - card_h + BEHIND * back_dy) / 2.0).floor(),
            back_dx,
            back_dy,
            travel: width.max(height) * TRAVEL,
        }
    }

    /// How many cards a finger flips that moves this far
    pub fn flips(&self, distance: f64) -> f64 {
        distance / self.travel
    }

    /// The card at rest after a swipe that began at `start` and has come to `position`. `distance` and `speed` are those
    /// of the finger, in points and points a second.
    pub fn settle(&self, start: f64, position: f64, distance: f64, speed: f64) -> f64 {
        let glide = self.flips(speed * GLIDE_S).clamp(-GLIDE_CARDS, GLIDE_CARDS);
        let target = (position + glide).round();
        // Not when the finger went back at the end
        if target == start.round() && distance.abs() > SWIPE && speed * distance >= 0.0 {
            return target + distance.signum();
        }
        target
    }
}

/// How far a finger must move before Cascade treats it as a swipe rather than a tap.
pub const FINGER_SLOP: f64 = 12.0;

/// What a finger on the cards is doing. Left, right and down move through the windows.
/// Up closes the front one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    /// Sideways. Positive is to the right, which goes to the next card.
    Across,
    /// Down through the open windows. Positive is downward, which goes to the next card.
    Browse,
    /// Up on the front window, which closes it once the finger has gone far enough.
    Close,
}

/// The direction of a finger, once one way is clearly ahead of the other. `across` and `down`
/// are how far it is from where it touched, in points. Down is positive. A direction already
/// chosen stays chosen, so a small wobble does not jump from browsing to closing.
pub fn finger_kind(across: f64, down: f64, chosen: Option<Finger>) -> Option<Finger> {
    if chosen.is_some() {
        return chosen;
    }
    let (ax, ay) = (across.abs(), down.abs());
    let lead = ax.max(ay);
    if lead < FINGER_SLOP || lead < ax.min(ay) * 1.5 {
        return None;
    }
    Some(if ay > ax {
        if down > 0.0 { Finger::Browse } else { Finger::Close }
    } else {
        Finger::Across
    })
}

/// Where the front card sits while a finger closes it, and how solid it still looks.
/// `up` is how far the finger has moved up, in points. The card stays under the finger.
pub fn closing_card(up: f64, card_h: f64) -> (f64, f64) {
    let up = up.max(0.0);
    let fade = (1.0 - up / (card_h * 0.65)).clamp(0.2, 1.0);
    (-up, fade)
}

/// A swipe up closes the front window when it has travelled this far, or when it was a flick
/// that had already left the card.
pub fn should_close(up: f64, speed_up: f64) -> bool {
    up >= CLOSE_SWIPE || (up >= 24.0 && speed_up >= 700.0)
}

/// Which card is in front after the one at `front` is removed. The card that was behind it takes its place.
pub fn after_dismiss(front: usize, cards: usize) -> usize {
    if cards <= 1 {
        return 0;
    }
    let next = (front + 1) % cards;
    if next > front { next - 1 } else { next }
}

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
    pub scale: f64,
    pub opacity: f64,
    pub visible: bool,
    pub front: bool,
    pub depth: f64,
}

/// `open` goes from 0 to 1 while Cascade opens, and `shown` from 1 to 0 while it closes.
fn pose(layout: &Layout, depth: f64, open: f64, shown: f64) -> Pose {
    let life = open * shown;
    let (scale, x, y, opacity, in_reach);
    if depth >= 0.0 {
        // The left edge sticks out by the same amount for every card.
        let size = 1.0 - depth * DEPTH_SHRINK;
        x = layout.front_x - depth * layout.back_dx;
        y = layout.front_y - depth * layout.back_dy;
        scale = size;
        opacity = ((MAX_BACK_DEPTH - depth) / MAX_BACK_DEPTH).clamp(0.0, 1.0) * life;
        in_reach = depth < MAX_BACK_DEPTH;
    } else {
        let exit = -depth;
        x = layout.front_x + exit * EXIT_DX * layout.card_w;
        y = layout.front_y + exit * EXIT_DY * layout.card_h;
        scale = 1.0 + exit * EXIT_GROW;
        opacity = (1.0 - exit * 1.08).clamp(0.0, 1.0) * life;
        in_reach = exit < 1.02;
    }
    // Opening and closing change the size a little around the middle, so that nothing just appears or vanishes.
    let zoom = (OPEN_SCALE + (1.0 - OPEN_SCALE) * open) * (0.92 + 0.08 * shown);
    let visible = in_reach && opacity > 0.004;
    Pose {
        x: x + layout.card_w * scale * (1.0 - zoom) / 2.0,
        y: y + layout.card_h * scale * (1.0 - zoom) / 2.0,
        scale: (scale * zoom).max(0.05),
        opacity,
        visible,
        front: visible && (-0.18..=0.42).contains(&depth),
        depth,
    }
}

pub fn poses(layout: &Layout, position: f64, cards: usize, open: f64, shown: f64) -> Vec<Pose> {
    let (open, shown) = (open.clamp(0.0, 1.0), shown.clamp(0.0, 1.0));
    (0..cards).map(|card| pose(layout, depth(card, position, cards), open, shown)).collect()
}

/// The card at this point, the one furthest in front. `sizes` are those of the windows' pictures, which are in the middle
/// of their cards: what is around them cannot be seen, and what is behind that can.
pub fn card_at(layout: &Layout, poses: &[Pose], sizes: &[(f64, f64)], x: f64, y: f64) -> Option<usize> {
    let hit = |card: usize| {
        let (pose, (width, height)) = (&poses[card], sizes[card]);
        let from_middle = |at: f64, start: f64, whole: f64| (at - start - whole * pose.scale / 2.0).abs();
        pose.visible
            && from_middle(x, pose.x, layout.card_w) <= width * pose.scale / 2.0
            && from_middle(y, pose.y, layout.card_h) <= height * pose.scale / 2.0
    };
    paint_order(poses).into_iter().rev().find(|card| hit(*card))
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

    fn wide() -> Layout {
        Layout::of_screen(1280.0, 853.0)
    }

    #[test]
    fn at_rest() {
        let layout = wide();
        let poses = poses(&layout, 0.0, 5, 1.0, 1.0);
        assert_eq!((poses[0].x, poses[0].y, poses[0].scale, poses[0].opacity), (layout.front_x, layout.front_y, 1.0, 1.0));
        assert!(poses[0].front && !poses[1].front && poses[1].x < poses[0].x && poses[1].y < poses[0].y);
        assert_eq!(paint_order(&poses), [4, 3, 2, 1, 0]);
    }

    #[test]
    fn is_large_and_in_the_middle() {
        for (width, height) in [(1280.0, 853.0), (853.0, 1280.0)] {
            let layout = Layout::of_screen(width, height);
            assert!(layout.card_w > width * 0.6 && layout.card_h > height * 0.6, "{layout:?}");
            let back = &poses(&layout, 0.0, 4, 1.0, 1.0)[3];
            let (left, right) = (back.x, width - layout.front_x - layout.card_w);
            assert!((left - right).abs() < width * 0.03, "{left} {right}");
            for pose in &poses(&layout, 0.0, 4, 1.0, 1.0) {
                let (right, bottom) = (pose.x + layout.card_w * pose.scale, pose.y + layout.card_h * pose.scale);
                assert!(pose.x >= 40.0 && pose.y >= TOP + 20.0 && right <= width - 40.0 && bottom <= height - 40.0, "{pose:?}");
            }
        }
    }

    #[test]
    fn a_swipe_follows_the_finger_and_goes_on() {
        let layout = wide();
        // Never less than the finger moves, held either way
        for layout in [layout, Layout::of_screen(853.0, 1280.0)] {
            let moved = poses(&layout, layout.flips(100.0), 4, 1.0, 1.0);
            assert!((100.0..200.0).contains(&(moved[0].x - layout.front_x)), "{moved:?}");
        }
        let settle = |distance: f64, speed| layout.settle(0.0, layout.flips(distance), distance, speed);
        assert_eq!([settle(60.0, 10.0), settle(-60.0, -10.0), settle(20.0, 0.0), settle(30.0, 2500.0)], [1.0, -1.0, 0.0, 1.0]);
        assert_eq!([settle(90.0, -400.0), settle(420.0, 100.0)], [0.0, 2.0]); // taken back; two cards on
        // A very fast flick goes one card on, also when it is a longer one. It does not run through the stack.
        assert_eq!([settle(200.0, 20_000.0), settle(-220.0, -20_000.0)], [1.0, -1.0]);
        assert_eq!([settle(30.0, 20_000.0), settle(-40.0, -20_000.0)], [1.0, -1.0]);
    }

    #[test]
    fn down_browses_and_up_closes() {
        assert_eq!([finger_kind(8.0, 4.0, None), finger_kind(40.0, 40.0, None)], [None, None]);
        assert_eq!(finger_kind(90.0, 10.0, None), Some(Finger::Across));
        assert_eq!(finger_kind(-90.0, 12.0, None), Some(Finger::Across));
        assert_eq!(finger_kind(8.0, 70.0, None), Some(Finger::Browse));
        assert_eq!(finger_kind(8.0, -70.0, None), Some(Finger::Close));
        // A chosen direction stays, even when the finger then moves the other way.
        assert_eq!(finger_kind(200.0, -40.0, Some(Finger::Close)), Some(Finger::Close));
        assert_eq!(finger_kind(4.0, 200.0, Some(Finger::Across)), Some(Finger::Across));
        assert!(closing_card(0.0, 800.0) == (0.0, 1.0));
        let (y, fade) = closing_card(130.0, 800.0);
        assert_eq!(y, -130.0);
        assert!(fade < 1.0 && fade > 0.2, "{fade}");
        assert!(should_close(60.0, 0.0) && !should_close(40.0, 0.0));
        assert!(should_close(30.0, 900.0) && !should_close(10.0, 2000.0));
        assert_eq!([after_dismiss(0, 4), after_dismiss(2, 4), after_dismiss(3, 4), after_dismiss(0, 1)], [0, 2, 0, 0]);
    }

    #[test]
    fn finds_the_card_under_the_finger() {
        let layout = wide();
        let poses = poses(&layout, 0.0, 4, 1.0, 1.0);
        let whole = (layout.card_w, layout.card_h);
        let at = |x, y| card_at(&layout, &poses, &[whole; 4], x, y);
        assert_eq!([at(600.0, 500.0), at(poses[1].x + 5.0, 500.0), at(600.0, poses[1].y + 5.0), at(5.0, 5.0)], [Some(0), Some(1), Some(1), None]);
        // The front window is wide and low: above and below it, the one behind it is what can be seen.
        let at = |x, y| card_at(&layout, &poses, &[(whole.0, 300.0), whole, whole, whole], x, y);
        assert_eq!([at(600.0, 500.0), at(600.0, 250.0), at(600.0, poses[1].y + layout.card_h * poses[1].scale - 5.0)], [Some(0), Some(1), Some(1)]);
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
            let mut before = poses(&wide(), 0.0, cards, 1.0, 1.0);
            for frame in 1..=24 {
                let now = poses(&wide(), ease_out_cubic(frame as f64 / 24.0) * direction, cards, 1.0, 1.0);
                for (a, b) in before.iter().zip(&now) {
                    if a.visible && b.visible {
                        assert!((a.x - b.x).abs() < 75.0 && (a.y - b.y).abs() < 30.0, "{a:?} {b:?}");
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
        assert!(poses(&wide(), 0.0, 4, 1.0, 0.0).iter().all(|pose| !pose.visible));
        assert!(poses(&wide(), 0.0, 4, 0.0, 1.0).iter().all(|pose| !pose.visible));
    }
}
