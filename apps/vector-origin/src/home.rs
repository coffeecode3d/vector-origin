//! The home's shortcuts, as large as they are used and as small as they are
//! in an empty tab's card, with every size of the zoom between the two.

use std::rc::Rc;

use denial_look::mobile::CONTENT_EDGE;
use denial_look::{Look, mobile::ISLAND_GAP};
use denial_look_gpui::{Icon, control_radius, icon, island, say, solid};
use gpui::{
    AnyElement, AvailableSpace, Bounds, Div, FontWeight, Pixels, canvas, div, img, point, prelude::*,
    px, size,
};

use crate::sites::{MOST, Site};

/// A shortcut's tile.
const TILE: f32 = 56.0;
const COLUMNS: u16 = 4;
/// The home's widest, for a window turned to landscape.
pub const COLUMN: f32 = 560.0;
/// A line of its small text.
const LINE: f32 = 19.0;

/// How many tiles there are: a shortcut's each, and one to add another.
pub fn places(sites: &[Site]) -> usize {
    sites.len() + usize::from(sites.len() < MOST)
}

/// The island of shortcuts at `scale`, its text as clear as `labels` says:
/// text keeps its size, since each size would be drawn anew, and leaves
/// instead. `tile` makes each tile what it is to a finger, the one after the
/// last being to add another.
pub fn shortcuts(
    look: &Look,
    sites: &[Site],
    scale: f32,
    labels: f32,
    mut tile: impl FnMut(Div, usize) -> AnyElement,
) -> Div {
    let at = |side: f32| px(side * scale);
    let radius = control_radius(look) * scale;
    let text = |words: gpui::SharedString| {
        div()
            .h(at(LINE))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .text_size(px(12.))
            .line_height(px(LINE))
            .when(labels > 0.0, |line| line.opacity(labels).child(words))
    };
    let tiles: Vec<_> = (0..places(sites))
        .map(|index| {
            let site = sites.get(index);
            let picture = match site {
                None => div()
                    .size(at(TILE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius)
                    .bg(denial_look_gpui::color(look.palette.foreground, 0.09))
                    .child(icon(
                        Icon::Plus,
                        at(TILE * 0.4),
                        solid(look.palette.secondary),
                    )),
                Some(site) => match &site.icon {
                    Some(own) => {
                        let side = if own.inset { TILE - 18.0 } else { TILE };
                        div()
                            .size(at(TILE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(radius)
                            .bg(gpui::white())
                            .child(img(own.image.clone()).size(at(side)).rounded(radius))
                    }
                    None => {
                        let letter: String = site.name.chars().take(1).collect();
                        div()
                            .size(at(TILE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(radius)
                            .bg(denial_look_gpui::color(look.palette.foreground, 0.16))
                            .text_size(at(TILE * 0.45))
                            .line_height(at(TILE * 0.6))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(gpui::SharedString::from(letter.to_uppercase()))
                    }
                },
            };
            let face = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(at(6.))
                .py(at(8.))
                .rounded(radius)
                .child(picture)
                .child(match site {
                    Some(site) => div()
                        .w_full()
                        .px(at(2.))
                        .child(text(site.name.clone()).truncate().text_center().block()),
                    None => text(say("Add")).justify_center(),
                });
            tile(face, index)
        })
        .collect();
    island(look)
        .w_full()
        .rounded(px(look.group_radius() * scale))
        .p(at(16.))
        .pb(at(10.))
        .flex()
        .flex_col()
        .gap(at(8.))
        .child(
            text(say("Shortcuts").to_uppercase().into())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(solid(look.accent_text)),
        )
        .child(div().grid().grid_cols(COLUMNS).gap(at(4.)).children(tiles))
}

/// The home as it looks where `place` puts it: `page` is its place at full
/// size, below the bar, and it is drawn as much smaller as `place` is
/// narrower.
pub fn small(
    look: Rc<Look>,
    sites: Rc<[Site]>,
    page: gpui::Size<Pixels>,
    labels: f32,
    place: impl FnOnce(Bounds<Pixels>) -> Bounds<Pixels> + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let place = place(bounds);
            let scale = place.size.width / page.width;
            let across = (f32::from(page.width) - 2.0 * CONTENT_EDGE).min(COLUMN) * scale;
            let mut home = div()
                .w(px(across))
                .child(shortcuts(&look, &sites, scale, labels, |tile, _| {
                    tile.into_any_element()
                }))
                .into_any_element();
            let left = (place.size.width - px(across)) / 2.;
            let top = px((ISLAND_GAP - denial_look::INSET) * scale);
            home.prepaint_as_root(
                place.origin + point(left, top),
                size(
                    AvailableSpace::Definite(px(across)),
                    AvailableSpace::MinContent,
                ),
                window,
                cx,
            );
            home
        },
        |_, mut home, window, cx| home.paint(window, cx),
    )
}
