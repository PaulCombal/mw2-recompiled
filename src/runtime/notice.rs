// A notice along the bottom of the screen for a few seconds, as the console's own pop-up
// notifications are: no screen opens, the title is not told (screen.rs's XN_SYS_UI), and
// play goes on under it. The presenter draws it when no system screen is open.
//
// Two are shown:
// - at a start with mods on (mods::fingerprint): that online this copy plays only with
//   copies of the same mods (version::network, docs/mods.md);
// - when the player asks to sign in to Xbox LIVE with no network chosen (xam.rs's
//   XamShowSigninUI): that a network is chosen in the launcher. The title's own popup only
//   says the player is not signed in, and its Sign In leads nowhere: the first controller's
//   player is the online service's, and there is none.

use super::screen::{self, Font, Image, Sheet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SHOWN_FOR: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, PartialEq)]
enum Notice {
    ModsOn,
    LiveOff,
}

static SHOWN: Mutex<Option<(Notice, Instant)>> = Mutex::new(None);

fn show(notice: Notice) {
    *SHOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((notice, Instant::now()));
}

/// Shows the mods' notice from now: once a start, after the title's start (hooks/mods.rs),
/// when the mods are known.
pub fn mods_on() {
    show(Notice::ModsOn);
}

/// Shows from now that Xbox LIVE needs a network chosen; again at every ask.
pub fn live_off() {
    show(Notice::LiveOff);
}

/// The notice, for a window of this height. False when there is none.
pub fn picture(window_height: u32, image: &mut Image) -> bool {
    let shown = *SHOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((notice, _)) = shown.filter(|&(_, since)| since.elapsed() <= SHOWN_FOR) else {
        return false;
    };
    let (version, title, line): (u64, &[u8], &[u8]) = match notice {
        Notice::ModsOn => (1, b"You have mods enabled.", b"Online, you only play with people who have the same mods enabled."),
        Notice::LiveOff => (2, b"Online play is off.", b"To play online, choose a network under NETWORK in the launcher."),
    };
    // A 460 by 76 sheet, under a tenth of the window's height.
    let height = 56u32.max(window_height.wrapping_mul(9) / 100) & !1;
    if image.version == version && image.height == height {
        return true;
    }
    let mut sheet = Sheet::new(image, height, 460.0, 76.0, version);
    sheet.fill(0.0, 0.0, 460.0, 76.0, screen::EDGE);
    sheet.fill(2.0, 2.0, 458.0, 74.0, screen::BACK);
    sheet.fill(2.0, 2.0, 8.0, 74.0, screen::AMBER);
    sheet.text(Font::Entry, 24.0, 6.0, screen::WHITE, title);
    sheet.text(Font::Small, 24.0, 44.0, screen::DIM, line);
    screen::dump("notice", image);
    true
}
