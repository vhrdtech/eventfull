//! The gear on a lane's head (TL-187) and the hover line (TL-188).

use egui::{Event, PointerButton, pos2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_view::{LayerRef, Orientation, OverlayDefOwned};

use crate::widget::{State, drag, harness, harness_of, settle, state_of};

/// The width and height of one orientation's heads in the board of heads.
const HEADS: (u32, u32) = (480, 260);

/// A click on a lane's gear opens the lane's menu, as the secondary click on its head does.
#[test]
fn a_click_on_the_gear_opens_the_lane_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let gear = h.state().timeline.as_ref().and_then(|t| t.gear(phase)).expect("the gear on the lane's head");
    assert!(h.query_by_label("range span").is_none(), "the menu is closed");
    drag(&mut h, gear.center(), egui::Vec2::ZERO, PointerButton::Primary);
    h.run_steps(2);
    assert!(h.query_by_label("range span").is_some(), "the menu is open");
}

/// The right click on the head opens the same menu.
#[test]
fn the_right_click_still_opens_the_lane_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    crate::widget::open_menu(&mut h, phase);
    assert!(h.query_by_label("range span").is_some(), "the menu is open");
}

/// The hover line follows the pointer over the lanes and goes with it; the cursor stays where it was.
#[test]
fn the_hover_line_follows_the_pointer_and_moves_no_cursor() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("lane on screen");
    let cursor = h.state().view.cursor();
    let selection = h.state().view.selection().range();
    assert_eq!(h.state().timeline.as_ref().and_then(|t| t.hover_line()), None, "no pointer, no line");
    for share in [0.25, 0.6] {
        let at = pos2(body.min.x + body.width() * share, body.center().y);
        h.event(Event::PointerMoved(at));
        h.step();
        let line = h.state().timeline.as_ref().and_then(|t| t.hover_line()).expect("the line under the pointer");
        assert!((line - (at.x - body.min.x)).abs() <= 1.0, "at the pointer: {line} for {at:?}");
    }
    assert_eq!(h.state().view.cursor(), cursor, "the cursor stayed");
    assert_eq!(h.state().view.selection().range(), selection, "the selection stayed");
    h.event(Event::PointerGone);
    h.step();
    assert_eq!(h.state().timeline.as_ref().and_then(|t| t.hover_line()), None, "gone with the pointer");
}

/// No chip of a lane with layers covers its gear or its i button, and the two stay apart inside the head: with time
/// across and down, from the lowest lane up (TL-187).
#[test]
fn nothing_in_a_head_covers_its_buttons() {
    let mut board = image::RgbaImage::new(2 * HEADS.0, HEADS.1);
    for (column, orientation) in (0u32..).zip([Orientation::Horizontal, Orientation::Vertical]) {
        for px in [24_u16, 40, 64, 120, 240] {
            let mut st = state_of(SampleStore::with_more_series(11).expect("sample store"));
            let [frames, errors, phase] = st.sample.tracks;
            let over = [(frames, vec![errors]), (phase, st.sample.more.clone())];
            st.layout.arrangement.orientation = orientation;
            for (host, layers) in &over {
                st.layout.lane_mut(*host).set_size_px(orientation, Some(px));
                st.layout.overlays.push(OverlayDefOwned {
                    host: *host,
                    layers: layers.iter().copied().map(LayerRef::current).collect(),
                });
            }
            let mut h = harness_of(st);
            settle(&mut h, 8);
            if px == 64 {
                let cut = heads_of(&mut h, [frames, phase]);
                image::imageops::replace(&mut board, &cut, i64::from(column * HEADS.0), 0);
            }
            let t = h.state().timeline.as_ref().expect("timeline");
            for (host, layers) in &over {
                let (Some(head), Some(info)) = (t.head_rect(*host), t.info_button(*host)) else {
                    continue;
                };
                let gear = t.gear(*host);
                let at = format!("{orientation:?} {px} {host:?}");
                if let Some(g) = gear {
                    assert!(!g.intersects(info), "{at}: the gear {g:?} over the i button {info:?}");
                    assert!(head.x_range().contains(g.left()), "{at}: the gear {g:?} outside the head {head:?}");
                }
                for chip in core::iter::once(*host).chain(layers.iter().copied()) {
                    let Some(c) = t.chip_rect(*host, chip) else { continue };
                    for button in gear.into_iter().chain([info]) {
                        assert!(!c.intersects(button), "{at}: the chip {c:?} over the button {button:?}");
                    }
                }
            }
        }
    }
    egui_kittest::image_snapshot_options(&board, "lane_heads", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
}

/// The part of the frame the heads of an event lane and a series lane take, at most [HEADS].
fn heads_of(h: &mut Harness<'_, State>, tracks: [TrackId; 2]) -> image::RgbaImage {
    let t = h.state().timeline.as_ref().expect("timeline");
    let [a, b] = tracks.map(|k| t.head_rect(k).expect("the head on screen"));
    let r = a.union(b);
    let frame = h.render().expect("render");
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
    let (x, y, w, tall) = (r.min.x as u32, r.min.y as u32, r.width() as u32, r.height() as u32);
    image::imageops::crop_imm(&frame, x, y, w.min(HEADS.0), tall.min(HEADS.1)).to_image()
}
