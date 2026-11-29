// A notice along the bottom of the screen for a few seconds, as the console's own pop-up
// notifications are: no screen opens, the title is not told (screen.rs's XN_SYS_UI), and
// play goes on under it. The presenter draws it when no system screen is open.
//
// One is shown, at a start with mods on (mods::fingerprint): that online this copy plays
// only with copies of the same mods (version::network, docs/mods.md).

use super::screen::{self, Font, Image, Sheet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const SHOWN_FOR: Duration = Duration::from_secs(12);

static SINCE: OnceLock<Instant> = OnceLock::new();

/// Shows the notice from now: once a start, after the title's start (hooks/mods.rs), when
/// the mods are known.
pub fn mods_on() {
    let _ = SINCE.set(Instant::now());
}

/// The notice, for a window of this height. False when there is none.
pub fn picture(window_height: u32, image: &mut Image) -> bool {
    if SINCE.get().is_none_or(|since| since.elapsed() > SHOWN_FOR) {
        return false;
    }
    // A 460 by 76 sheet, under a tenth of the window's height.
    let height = 56u32.max(window_height.wrapping_mul(9) / 100) & !1;
    const VERSION: u64 = 1;
    if image.version == VERSION && image.height == height {
        return true;
    }
    let mut sheet = Sheet::new(image, height, 460.0, 76.0, VERSION);
    sheet.fill(0.0, 0.0, 460.0, 76.0, screen::EDGE);
    sheet.fill(2.0, 2.0, 458.0, 74.0, screen::BACK);
    sheet.fill(2.0, 2.0, 8.0, 74.0, screen::AMBER);
    sheet.text(Font::Entry, 24.0, 6.0, screen::WHITE, b"You have mods enabled.");
    sheet.text(
        Font::Small,
        24.0,
        44.0,
        screen::DIM,
        b"Online, you only play with people who have the same mods enabled.",
    );
    screen::dump("notice", image);
    true
}
