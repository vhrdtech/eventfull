//! The follow button of the ruler's head (TL-140, TL-334): a button of its own, as large as those at the top of the
//! window, below the three ruler styles; where the head is too short for that, beside them.

use egui::{Painter, Pos2, Rect, Ui, Vec2, pos2, vec2};
use ve_theme::segments::{Segment, SegmentSize, Segments, picture};

use super::{FOLLOW_LABEL, FollowButton, HEAD_PAD_PX};
use crate::theme::Theme;

/// The button with its outline: inside it is as large as the buttons at the top of the window.
const HEIGHT_PX: f32 = 29.0;
/// The gaps between the style switch and the button below it, least and most, and to the button beside it.
const GAP_PX: (f32, f32) = (1.0, 4.0);
const BESIDE_PX: f32 = 3.0;
/// Kept free under the button: the head's line.
const FOOT_PX: f32 = 1.0;

/// Where the button stands, from the head's top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placed {
    pub(super) rect: Rect,
    /// The head's texts end before it.
    pub(super) beside_texts: bool,
}

/// The button's size.
pub(super) fn size(painter: &Painter, theme: &Theme) -> Vec2 {
    control(theme, FollowButton::Off, (Pos2::ZERO, HEIGHT_PX)).measure(painter)
}

/// The button of `size` below the styles at `styles` in the top right corner of a head `height` high; in a head too
/// short for that, in the corner itself, the styles moved before it.
pub(super) fn under_or_after(styles: Rect, size: Vec2, height: f32) -> (Rect, Placed) {
    let spare = height - FOOT_PX - styles.bottom() - size.y;
    if spare >= GAP_PX.0 {
        let gap = (spare / 2.0).round().clamp(GAP_PX.0, GAP_PX.1);
        let min = pos2(styles.right() - size.x, styles.bottom() + gap);
        return (styles, Placed { rect: Rect::from_min_size(min, size), beside_texts: true });
    }
    let min = pos2(styles.right() - size.x, ((height - FOOT_PX - size.y) / 2.0).round());
    let moved = styles.translate(vec2(-size.x - BESIDE_PX, 0.0));
    (moved, Placed { rect: Rect::from_min_size(min, size), beside_texts: true })
}

/// The button of `size` below the styles at `styles`, at the left of a head's foot.
///
/// The styles move up for it where the head's texts, which end at `texts`, leave the room. Else it stands at the right
/// end of the foot, and in a head too narrow for that right after the styles, as high as they are.
pub(super) fn at_foot(styles: Rect, size: Vec2, head: Vec2, texts: f32) -> (Rect, Placed) {
    let top = head.y - FOOT_PX - size.y;
    let raised = styles.translate(vec2(0.0, top - GAP_PX.0 - styles.bottom()));
    if raised.top() >= texts {
        let rect = Rect::from_min_size(pos2(styles.left(), top), size);
        return (raised, Placed { rect, beside_texts: false });
    }
    let right = head.x - HEAD_PAD_PX - size.x;
    if right >= styles.right() + BESIDE_PX && top >= 0.0 {
        return (
            styles,
            Placed {
                rect: Rect::from_min_size(pos2(right, top), size),
                beside_texts: true,
            },
        );
    }
    // the lines between the two controls fall together
    let min = pos2(styles.right() - 1.0, styles.top());
    let rect = Rect::from_min_size(min, vec2(styles.height() + 2.0, styles.height()));
    // one piece for the texts beside them
    (styles.union(rect), Placed { rect, beside_texts: false })
}

/// The button at `placed` in a head at `head`, in state `state`; whether it was clicked.
pub(super) fn show(ui: &Ui, (painter, head, theme): (&Painter, Pos2, &Theme), placed: Placed, state: FollowButton) -> bool {
    let at = head + placed.rect.min.to_vec2();
    control(theme, state, (head, placed.rect.height())).show_at(ui, painter, at).picked.is_some()
}

/// The button `height` high for a head at `head`: several heads may share one ui.
fn control(theme: &Theme, state: FollowButton, (head, height): (Pos2, f32)) -> Segments<()> {
    let size = if height < HEIGHT_PX {
        SegmentSize::Small
    } else {
        SegmentSize::Medium
    };
    let follow = Segment::picture(picture::FOLLOW, FOLLOW_LABEL, state.tip()).held_back(state == FollowButton::LetGo);
    Segments::new(("eventfull-follow", head.x.to_bits(), head.y.to_bits()))
        .toggles([((), follow, state == FollowButton::On)])
        .size(size)
        .height(height)
        .look(theme.segment_look())
}
