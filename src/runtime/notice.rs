// A notice along the bottom of the screen for a few seconds, as the console's own pop-up
// notifications are: no screen opens, the title is not told (screen.rs's XN_SYS_UI), and
// play goes on under it. The presenter draws it when no system screen is open.
//
// Shown:
// - at a start with mods on (mods::fingerprint): that online this copy plays only with
//   copies of the same mods (version::network, docs/mods.md);
// - when the player asks to sign in to Xbox LIVE with no network chosen (xam.rs's
//   XamShowSigninUI): that a network is chosen in the launcher. The title's own popup only
//   says the player is not signed in, and its Sign In leads nowhere: the first controller's
//   player is the online service's, and there is none;
// - when Find Game is refused to a copy a newer release replaces (hooks/newer_release.rs,
//   beside the title's own "no longer valid for online play"): which release, and that
//   the launcher updates to it;
// - when another player on LAN or a server invites this one (online/players.rs): who,
//   and that the guide joins their game, as the console's game invitation said;
// - when Find Game opens on LAN (hooks/newer_release.rs), whose list is empty as LAN has
//   no matchmaking: which menus play there, or, with Steam chosen and not reached, that
//   Steam is needed and the game restarted;
// - when Find Game opens on a server or Steam with map packs installed, once a run
//   (hooks/newer_release.rs): which, and that a search finds only players with the same
//   ones, the title's matchmaking queries matching the map-pack context exactly
//   (docs/saves.md#downloadable-content).

use super::screen::{self, Font, Image, Sheet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const SHOWN_FOR: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, PartialEq)]
enum Notice {
    ModsOn,
    LiveOff,
    NewerRelease,
    Invited,
    NoFindGame,
    NoSteam,
    MapPacks,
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

// The release NewerRelease names, as the player reads it: "0.9.4".
static NEWER: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Shows from now that `version` ("v0.9.4") is out and the launcher updates to it;
/// again at every refusal.
#[cfg_attr(not(mw2_title_mp), allow(dead_code))]
pub fn newer_release(version: &[u8]) {
    let shown = version.strip_prefix(b"v").unwrap_or(version);
    *NEWER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = shown.to_vec();
    show(Notice::NewerRelease);
}

/// Shows from now that Find Game has nothing on LAN, which has no matchmaking: that Steam
/// could not be reached when it was chosen (`steam`), else which menus play on LAN; again at
/// every opening.
#[cfg_attr(not(mw2_title_mp), allow(dead_code))]
pub fn no_find_game(steam: bool) {
    show(if steam { Notice::NoSteam } else { Notice::NoFindGame });
}

// The map packs MapPacks names, as the player reads them: "Stimulus, Resurgence".
static PACKS: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Shows from now that Find Game finds only players with the map packs `names` names.
#[cfg_attr(not(mw2_title_mp), allow(dead_code))]
pub fn map_packs(names: &[u8]) {
    *PACKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = names.to_vec();
    show(Notice::MapPacks);
}

// Who Invited names, as the player reads it; and how many invitations have been shown,
// so that each one's picture is drawn anew.
static INVITER: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static INVITATIONS: AtomicU64 = AtomicU64::new(0);
/// Shows from now that `name` invites this player to their game.
pub fn invited(name: &[u8]) {
    *INVITER.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = name.to_vec();
    INVITATIONS.fetch_add(1, Relaxed);
    show(Notice::Invited);
}

const INVITES: &str = " invites you to a game.";

// "<name> invites you to a game.", the name cut short, with "...", where the whole would
// not fit in `room` on the sheet.
fn invited_title(sheet: &mut Sheet, room: f32) -> Vec<u8> {
    let name = String::from_utf8_lossy(&INVITER.lock().unwrap_or_else(|poisoned| poisoned.into_inner())).into_owned();
    let mut kept: Vec<char> = name.chars().collect();
    let whole = kept.len();
    loop {
        let shown: String = kept.iter().collect();
        let title = format!("{shown}{}{INVITES}", if kept.len() < whole { "..." } else { "" }).into_bytes();
        if kept.is_empty() || sheet.width(Font::Entry, &title) <= room {
            return title;
        }
        kept.pop();
    }
}

/// The notice, for a window of this height. False when there is none.
pub fn picture(window_height: u32, image: &mut Image) -> bool {
    let shown = *SHOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((notice, _)) = shown.filter(|&(_, since)| since.elapsed() <= SHOWN_FOR) else {
        return false;
    };
    let newer;
    let packs;
    let (version, title, line): (u64, &[u8], &[u8]) = match notice {
        Notice::ModsOn => (1, b"You have mods enabled.", b"Online, you only play with people who have the same mods enabled."),
        Notice::LiveOff => (2, b"Online play is off.", b"To play online, choose a network under NETWORK in the launcher."),
        Notice::NewerRelease => {
            newer = [b"MW2 Recompiled ", &NEWER.lock().unwrap_or_else(|poisoned| poisoned.into_inner())[..], b" is out."]
                .concat();
            (3, &newer, b"To play in public lobbies, update it in the launcher.")
        }
        // Its title is made once the sheet can measure it.
        Notice::Invited => (
            4 + (INVITATIONS.load(Relaxed) << 3),
            b"",
            b"To join, open the guide menu: Guide button or Home key.",
        ),
        Notice::NoFindGame => (5, b"Find Game is not available on LAN.", b"Play on LAN with Private Match or System Link."),
        Notice::NoSteam => (6, b"Could not connect to Steam.", b"For Find Game, start Steam, then restart the game."),
        Notice::MapPacks => {
            packs = [b"DLC installed: ", &PACKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())[..], b"."]
                .concat();
            (7, &packs, b"Find Game only finds players with the same DLC.")
        }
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
    let invited;
    let title = if notice == Notice::Invited {
        invited = invited_title(&mut sheet, 460.0 - 24.0 - 12.0);
        &invited[..]
    } else {
        title
    };
    sheet.text(Font::Entry, 24.0, 6.0, screen::WHITE, title);
    sheet.text(Font::Small, 24.0, 44.0, screen::DIM, line);
    screen::dump("notice", image);
    true
}
