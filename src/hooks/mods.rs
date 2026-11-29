// A mod's settings (runtime/mods.rs) run after the title's own startup configs.
//
// T_Com_Init is the engine's start, once, before its first frame. It queues the configs
// every start runs: default.cfg (default_mp.cfg) and language.cfg for each local client,
// executed there and then, and default_720p.cfg, queued for the first frame. Each mod's
// lines are queued after it returns, into local client 0's buffer, so they run in that
// first frame after default_720p.cfg and decide over all of them.
//
// A command that sets a setting the title has not made yet is kept: `set` makes it, and
// the title's registration later keeps its value (a co-op view's size, registered at a
// level's load, so read). What a script writes at a level's load or a spawn -- cg_fov,
// cg_fovScale -- a mod's setting does not hold against.

use crate::guest::guest_hook;
use crate::log::{log_info, log_warn};
use crate::runtime::{console, mods};
use crate::title::T_Com_Init;

guest_hook!(T_Com_Init, |ctx, memory| {
    T_Com_Init.original(ctx, memory);
    for (name, line) in mods::settings() {
        if console::add_text(ctx, memory, line.to_bytes()) {
            log_info!("mods: %s runs \"%s\"", *name, line.as_c_str());
        } else {
            log_warn!("mods: %s: \"%s\" was not run", *name, line.as_c_str());
        }
    }
    // The mods' files hashed now, at the start, and not at the first online look; and
    // the player told what that means online.
    let _ = crate::runtime::version::network();
    if mods::fingerprint().is_some() {
        crate::runtime::notice::mods_on();
    }
});
