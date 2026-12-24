//! UI timings only. Never use these for persistence, security deadlines or network activity.
// GPUI finishes transitions immediately when reduced motion is enabled.
use gpui::{Animation, SpringConfig};
use std::time::Duration;
pub(super) const PRESS: u64 = 80;
pub(super) const HOVER: u64 = 120;
pub(super) const LIST: u64 = 150;
pub(super) const MENU: u64 = 160;
pub(super) const TAB: u64 = 160;
pub(super) const SPLIT: u64 = 220;
pub(super) const MODAL: u64 = 200;
pub(super) const EXIT: u64 = 140;
pub(super) const LOCK: u64 = 260;
pub(super) fn menu() -> Animation {
    Animation::new(Duration::from_millis(MENU)).with_easing(super::ease_out_cubic)
}
pub(super) fn pointer(pressed: bool) -> SpringConfig {
    let seconds = if pressed { PRESS } else { HOVER } as f32 / 1000.;
    let omega = 4.5 / seconds;
    SpringConfig::new(omega * omega, 2. * omega, 1.)
}
