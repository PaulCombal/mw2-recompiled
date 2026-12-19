// Find Game is refused to a copy a newer release replaces, in the title's error popup,
// with a notice that the launcher updates it.
//
// On the console, IW's server answered the multiplayer's hello with three flags
// (sub_8239BAF8, the LSP handler): banned, build expired, beta closed. The Live gate
// (sub_8233A588) then refused all of Xbox LIVE with "This build of Modern Warfare 2 is
// no longer valid for online play." (MP_BUILDEXPIRED). That server is gone, and a copy
// here knows of a newer release from the launcher (install::newer_release, which
// mw2-launcher --newest answers). Copies of two releases never find each other
// (network_version.rs), so an older copy's Find Game would search and find nobody; it is
// told why instead, and what to do. Private matches and System Link stay open: friends
// on one release play together.
//
// Find Game's button runs "xcheckezpatch", "xblive_privatematch 0" and opens
// popup_findgame, where the playlist is chosen; Private Match runs the same check, so the
// refusal is at that popup's opening. Menus_OpenByName(dc, name) opens it, and is given
// error_popmenu_lobby in its place, with the message set as the LSP handler sets it,
// through Com_SetLocalizedErrorMessage: that popup's button clears the error and closes
// it alone, where error_popmenu goes to the main menu. The setter's localizer looks up a
// word of capitals and underscores as a string's name and leaves other text as it is,
// so MESSAGE has none; it copies the text into com_errorMessage, so the text lives just
// below the guest's stack pointer for the call, as in network_version.rs. MP-only: the
// campaign has no Find Game.
//
// On LAN, Steam's fallback included, Find Game's list is empty, LAN having no
// matchmaking (docs/multiplayer.md#find-game): the popup opens as it is, and a notice
// says why. On a server or Steam, with map packs installed, a notice says once a run
// that a search finds only players with the same ones: every matchmaking query of the
// title's matches the map-pack context exactly (docs/saves.md#downloadable-content).

use crate::guest::{Register, guest_hook, preserving};
use crate::log::log_info;
use crate::runtime::{install, marketplace, notice, online};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use crate::title::{T_Com_SetLocalizedErrorMessage, T_Menus_OpenByName, T_STR_ErrorPopmenuLobby};

const FIND_GAME: &[u8] = b"popup_findgame";
// Whether the map packs' notice was shown this run.
static PACKS_TOLD: AtomicBool = AtomicBool::new(false);
const MESSAGE: &[u8] = b"Please update to the latest version to access public matchmaking.\0";

guest_hook!(T_Menus_OpenByName, |ctx, memory| {
    let name = ctx.r4.as_u32();
    // Menus_FindByName matches names ignoring case.
    let find_game = name != 0 && memory.string(name, FIND_GAME.len() + 1).eq_ignore_ascii_case(FIND_GAME);
    // The version is let go of before the guest runs (mod.rs).
    let refused = find_game
        && install::newer_release().map(|version| notice::newer_release(version.to_bytes())).is_some();
    if refused {
        log_info!("update: Find Game refused, as a newer release is out");
        preserving(ctx, |ctx| {
            let text = ctx.r1.as_u32().wrapping_sub(0x100).wrapping_sub(MESSAGE.len() as u32) & !0xF;
            memory.store_bytes(text, MESSAGE);
            ctx.r1.u64 = u64::from(text.wrapping_sub(0x100) & !0xF);
            ctx.r3.u64 = u64::from(text);
            T_Com_SetLocalizedErrorMessage.call(ctx, memory);
        });
        ctx.r4.u64 = u64::from(T_STR_ErrorPopmenuLobby);
    } else if find_game && online::name().is_some_and(|name| name.to_bytes() == b"lan") {
        log_info!("online: Find Game on LAN, which has no matchmaking");
        notice::no_find_game(online::steam_chosen());
    } else if find_game && online::name().is_some() && !PACKS_TOLD.load(Relaxed) {
        let names = marketplace::installed_names();
        if !names.is_empty() {
            PACKS_TOLD.store(true, Relaxed);
            log_info!("online: Find Game with map packs installed: %s", crate::log::c_string(names.as_str()).as_c_str());
            notice::map_packs(names.as_bytes());
        }
    }
    T_Menus_OpenByName.original(ctx, memory);
});
