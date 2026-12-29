//! The tile that stands for the airline, see `ugot_core::calendar::flights::badge`.

use super::*;
use gpui_kit::{img, Image, ImageFormat, ObjectFit, StyledImage};
use std::sync::Arc;
use ugot_core::calendar::flights::badge::tile;
pub use ugot_core::calendar::flights::Logo;

/// `high` before the size of the text is counted in. With the name of the airline for a screen reader, or without one where it is
/// said beside it.
pub(in crate::views::calendar) fn badge(number: &str, logo: &Logo, high: f32, cx: &App) -> Option<Div> {
    let t = tile(number)?;
    let d = div().flex_none().h(px(high)).flex().items_center().justify_center().overflow_hidden().rounded(px(high * 0.24)).border_1().border_color(cx.theme().colors.border);
    if !logo.is_empty() {
        return Some(d.w(px(high)).child(img(Arc::new(Image::from_bytes(ImageFormat::Png, logo.png().to_vec()))).size_full().object_fit(ObjectFit::Contain)))
    }
    Some(d.w(px(high * 1.4)).bg(rgb(t.back)).text_color(rgb(t.text)).text_size(px(high * 0.56)).line_height(px(high)).font_weight(FontWeight::BOLD).child(t.code))
}
/// On its own, so it has to say what it is.
pub(super) fn named(number: &str, logo: &Logo, high: f32, cx: &App) -> Option<AnyElement> {
    let name = number.get(..2).map(|c| airports::airline(c).unwrap_or(c).to_string())?;
    Some(badge(number, logo, high, cx)?.id(if logo.is_empty() { "airline" } else { "airline-picture" }).role(Role::Image).aria_label(name).test_support().into_any_element())
}
