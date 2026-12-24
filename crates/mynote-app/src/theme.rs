use gpui::{Hsla, rgb, rgba};

/// Warm dark charcoal + amber/teal design tokens (matching MyNote aesthetic)
pub fn bg0() -> Hsla {
    rgb(0x15161b).into()
}
pub fn bg1() -> Hsla {
    rgb(0x1a1c22).into()
}
pub fn bg2() -> Hsla {
    rgb(0x1f2128).into()
}
pub fn bg3() -> Hsla {
    rgb(0x292c36).into()
}
pub fn bg4() -> Hsla {
    rgb(0x323643).into()
}
pub fn line() -> Hsla {
    rgb(0x272a34).into()
}
pub fn line2() -> Hsla {
    rgb(0x373b49).into()
}
pub fn fg() -> Hsla {
    rgb(0xe7e4dd).into()
}
pub fn fg2() -> Hsla {
    rgb(0xa8abb6).into()
}
pub fn fg3() -> Hsla {
    rgb(0x707482).into()
}
pub fn amber() -> Hsla {
    rgb(0xe3b25f).into()
}
pub fn amber_hover() -> Hsla {
    rgb(0xedc072).into()
}
pub fn amber_active() -> Hsla {
    rgb(0xcf9d4a).into()
}
pub fn amber_bg() -> Hsla {
    rgba(0xe3b25f24).into()
}
pub fn amber_bg_hover() -> Hsla {
    rgba(0xe3b25f3a).into()
}
/// Temporary access to an encrypted note, distinct from violet API/MCP provenance.
pub fn unlocked() -> Hsla {
    rgb(0x91cd78).into()
}
pub fn unlocked_bg() -> Hsla {
    unlocked().opacity(0.14)
}
pub fn unlocked_bg_hover() -> Hsla {
    unlocked().opacity(0.23)
}
pub fn archive_green() -> Hsla {
    rgb(0x76ce98).into()
}
pub fn teal() -> Hsla {
    rgb(0x6fc3b2).into()
}
pub fn teal_bg() -> Hsla {
    rgba(0x6fc3b224).into()
}
pub fn teal_bg_hover() -> Hsla {
    rgba(0x6fc3b23a).into()
}
pub fn violet() -> Hsla {
    rgb(0xa99cf0).into()
}
pub fn violet_bg() -> Hsla {
    rgba(0xa99cf024).into()
}
pub fn red() -> Hsla {
    rgb(0xe0736a).into()
}
pub fn red_hover() -> Hsla {
    rgb(0xec8279).into()
}
pub fn red_active() -> Hsla {
    rgb(0xc85c53).into()
}
pub fn red_bg() -> Hsla {
    rgba(0xe0736a20).into()
}
pub fn red_bg_hover() -> Hsla {
    rgba(0xe0736a38).into()
}
/// Warm selection stands out against the quieter, neutral hover surface.
pub fn list_selected() -> Hsla {
    rgb(0x393126).into()
}
pub fn list_selected_text() -> Hsla {
    rgb(0xf7e0b8).into()
}
pub fn list_selected_count() -> Hsla {
    rgb(0xd0b994).into()
}
pub fn list_selected_meta() -> Hsla {
    rgb(0xb2b4bf).into()
}
pub fn list_hover() -> Hsla {
    rgb(0x22242b).into()
}
pub fn hover_subtle() -> Hsla {
    rgba(0xffffff0a).into()
}
pub fn backdrop() -> Hsla {
    rgba(0x06070a9e).into()
}
