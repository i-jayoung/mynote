//! RDP may report client-area animations disabled even on an otherwise animated desktop.
//! Override only GPUI while connected remotely. Never change Windows preferences.
use gpui::App;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_REMOTESESSION, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};

pub(super) fn remote() -> bool {
    // SAFETY: This metric takes no pointers and describes the calling session.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

fn local_reduced() -> Option<bool> {
    let mut enabled = 0i32;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL. This is a read-only query.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
    };
    (ok != 0).then_some(enabled == 0)
}

pub(super) struct Session {
    last: Instant,
    local: bool,
    is_remote: bool,
}

impl Session {
    pub(super) fn init(cx: &mut App) -> Self {
        let local = local_reduced().unwrap_or_else(|| cx.reduce_motion());
        let is_remote = remote();
        cx.set_reduce_motion(!is_remote && local);
        Self {
            last: Instant::now(),
            local,
            is_remote,
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut App) {
        if self.last.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last = Instant::now();
        let now = remote();
        if now == self.is_remote {
            return;
        }
        self.is_remote = now;
        if !now {
            self.local = local_reduced().unwrap_or(self.local);
        }
        cx.set_reduce_motion(!now && self.local);
    }
}
