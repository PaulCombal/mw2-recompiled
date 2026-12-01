// Sys_Error, when the restart it makes could show nothing.
//
// The 360 has no window to put a fatal error in. Sys_Error (Com_Error's way out for an
// error it cannot drop back from, such as one on the fastfile thread) writes its message
// into the launch data, the kind at +4 ('e') and the text after it, hands that to the
// loader and starts the same executable again; the new start shows the message when its
// menus come up (sub_822817A0 in the multiplayer, which then clears the kind). A Sys_Error
// that finds a message still there -- the start that came of the last Sys_Error has not
// shown it yet -- clears it and restarts with none.
//
// So an error the start itself raises, before its menus, never ends: the first start
// restarts with the message, the second fails the same way before showing it and
// restarts with nothing, and so on, a new process each time. A fastfile in the language
// of another disc does it ("Language mismatch on download content"). Here that second
// Sys_Error, the one that would throw the message away, ends the run instead and shows the
// error once the window is gone. Any other Sys_Error restarts as on the console.

use super::engine_log::format_with;
use crate::guest::{Register, guest_hook};
use crate::log::log_error;
use crate::runtime::{bridge, install};
use crate::title::{T_DATA_LaunchData, T_Sys_Error};
use std::time::Duration;

guest_hook!(T_Sys_Error, |ctx, memory| {
    if memory.u8_at(T_DATA_LaunchData + 4) == 0 {
        T_Sys_Error.original(ctx, memory);
        return;
    }
    let arguments = [ctx.r4, ctx.r5, ctx.r6, ctx.r7, ctx.r8, ctx.r9, ctx.r10].map(|register| register.as_u64());
    let message = format_with(memory, ctx.r3.as_u32(), &arguments);
    log_error!("Sys_Error: %s", message.as_c_str());
    log_error!("the start that was to show the last error failed before it could; the title is not restarted");
    install::set_parting_error(format!(
        "The game stopped while starting:\n\n{}\n\nIt restarted to show this and stopped again before it could, so it is \
         not restarted any more. This can happen when the game folder holds files of another version or language of the \
         game: reinstall it from your disc image with mw2-launcher (REINSTALL), or into an empty folder if that does not \
         help.",
        message.to_string_lossy()
    ));
    bridge::request_exit(c"the title failed while starting, again");
    // Sys_Error does not come back.
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
});
