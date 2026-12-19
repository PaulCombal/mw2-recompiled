// The multiplayer's "Downloadable content" (xshowmarketplace), which on the console opened
// the Marketplace's list of the title's content: here the map packs, which are installed
// and which maps each one brings, and where a missing one is added, the launcher, as the
// packs it installed are the ones the game finds (kernel/content.rs). The title finds
// them when it starts, so one added while it runs is in the game from the next start.
// Any button of the first controller's that it reads shuts it; the others wait.

use crate::log::log_info;
use crate::runtime::kernel::content;
use crate::runtime::screen::{self, Font, Image, Sheet};
use crate::runtime::signin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

const USERS: usize = 4;
const BACK: u16 = 0x0020;
const A: u16 = 0x1000;
const B: u16 = 0x2000;

/// A map pack: the file in its package that names it, as the title knows it, its name and
/// its maps' names.
struct MapPack {
    id: &'static str,
    name: &'static str,
    maps: &'static str,
}

const MAP_PACKS: [MapPack; 2] = [
    MapPack { id: "dlc1.id", name: "Stimulus Package", maps: "Bailout, Crash, Overgrown, Salvage, Storm" },
    MapPack { id: "dlc2.id", name: "Resurgence Package", maps: "Carnival, Fuel, Strike, Trailer Park, Vacant" },
];

struct State {
    /// which of MAP_PACKS are installed, looked at when it opens
    installed: [bool; 2],
    held: [u16; USERS],
    swallow: [bool; USERS],
}

static STATE: Mutex<State> = Mutex::new(State { installed: [false; 2], held: [0; USERS], swallow: [false; USERS] });
static OPEN: AtomicBool = AtomicBool::new(false);
static VERSION: AtomicU64 = AtomicU64::new(0);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Which map packs the installed packages are, by the file each names itself with.
pub fn installed() -> [bool; 2] {
    let packs = content::packs();
    MAP_PACKS.map(|pack| {
        packs.iter().any(|installed| {
            let folder = content::dlc_root().join(String::from_utf8_lossy(&installed.file).as_ref());
            folder.join(pack.id).is_file()
        })
    })
}

/// XamShowMarketplaceUI: opens the screen, unless another is open.
/// The names of the map packs installed, as the player reads them: "Stimulus, Resurgence".
/// Empty when there are none.
#[cfg_attr(not(mw2_title_mp), allow(dead_code))]
pub fn installed_names() -> String {
    let installed = installed();
    let names: Vec<&str> = MAP_PACKS
        .iter()
        .zip(installed)
        .filter(|&(_, there)| there)
        .map(|(pack, _)| pack.name.trim_end_matches(" Package"))
        .collect();
    names.join(", ")
}

pub fn open() {
    if !screen::claim(screen::Which::Marketplace) {
        return;
    }
    let mut state = state();
    state.installed = installed();
    OPEN.store(true, Relaxed);
    VERSION.fetch_add(1, Relaxed);
    log_info!(
        "marketplace: opens; Stimulus %s, Resurgence %s",
        if state.installed[0] { c"installed" } else { c"missing" },
        if state.installed[1] { c"installed" } else { c"missing" }
    );
}

/// What a controller holds, at every read of it, as signin::input takes it. True when
/// the title is not to see it.
pub fn input(user: u32, buttons: u16) -> bool {
    let user = user as usize;
    if user >= USERS {
        return false;
    }
    let mut state = state();
    let pressed = buttons & !state.held[user];
    state.held[user] = buttons;
    if !OPEN.load(Relaxed) {
        // What shut it is not the title's until it is let go.
        if state.swallow[user] {
            state.swallow[user] = buttons != 0;
        }
        return state.swallow[user];
    }
    if user == 0 && pressed & (A | B | BACK | signin::GUIDE) != 0 {
        OPEN.store(false, Relaxed);
        for user in 0..USERS {
            state.swallow[user] = state.held[user] != 0;
        }
        VERSION.fetch_add(1, Relaxed);
        screen::release(screen::Which::Marketplace);
        log_info!("marketplace: shuts");
    }
    true
}

/// The screen, for a window of this height. False while it is shut.
pub fn picture(window_height: u32, image: &mut Image) -> bool {
    if !OPEN.load(Relaxed) {
        return false;
    }
    let installed = state().installed;
    // A 450 by 300 sheet, under half the window's height, as the guide's.
    let height = 200u32.max(window_height.wrapping_mul(46) / 100) & !1;
    let version = VERSION.load(Relaxed);
    if image.version == version && image.height == height {
        return true;
    }
    let mut sheet = Sheet::new(image, height, 450.0, 300.0, version);
    sheet.frame(b"Downloadable content");
    for (i, (pack, &there)) in MAP_PACKS.iter().zip(&installed).enumerate() {
        let top = 70.0 + i as f32 * 66.0;
        sheet.fill(2.0, top, 8.0, top + 52.0, if there { screen::AMBER } else { screen::EDGE });
        let x = sheet.text(Font::Entry, 28.0, top, if there { screen::WHITE } else { screen::DIM }, pack.name.as_bytes());
        let state: &[u8] = if there { b"   Installed" } else { b"   Not installed" };
        sheet.text(Font::Small, x, top + 8.0, if there { screen::AMBER } else { screen::DIM }, state);
        sheet.text(Font::Small, 28.0, top + 32.0, screen::DIM, pack.maps.as_bytes());
    }
    sheet.fill(28.0, 206.0, 422.0, 207.0, screen::EDGE);
    let (first, second): (&[u8], &[u8]) = if installed.iter().all(|&there| there) {
        (b"All the DLC is installed.", b"")
    } else {
        (b"To add DLC, use DOWNLOADABLE CONTENT in the launcher,", b"then start the game again.")
    };
    sheet.text(Font::Small, 28.0, 216.0, screen::DIM, first);
    sheet.text(Font::Small, 28.0, 238.0, screen::DIM, second);
    sheet.buttons(272.0, &[("B", "Back")]);
    screen::dump("marketplace", image);
    true
}
