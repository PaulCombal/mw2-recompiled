// A script a mod's folder holds stands in for the title's of the same name, or is one the
// title has not got (docs/mods.md, Scripts).
//
// The compiler asks T_Scr_AddSourceBuffer(name, name.gsc) for each script's text. The
// title answers out of its zones and never opens a file: the raw file of that name,
// copied into the hunk's temporary high memory (T_Hunk_AllocateTempMemoryHigh), or null
// when no zone has one. A mod's file of that path is answered the same way, before the
// zones are looked in, so the compiler reads it as it reads the title's; the file is
// found as every open finds a mod's (kernel/files.rs), the last mod named first.
//
// The text is read into this thread's buffer before the allocation, which can end in
// Com_Error's longjmp, and copied out after it: nothing owned is held over the call.

use crate::guest::{Register, guest_hook};
use crate::log::{c_string, log_warn};
use crate::runtime::kernel::files;
use crate::title::{T_Hunk_AllocateTempMemoryHigh, T_Scr_AddSourceBuffer};
use std::cell::RefCell;
use std::fs;

// A script's name, as the compiler gives it ("maps/mp/gametypes/_callbacksetup.gsc").
const LONGEST_NAME: usize = 256;
// The largest script taken: the title's largest is a few hundred kilobytes, Bot Warfare's
// 174 KB; one beyond this is refused with a warning, as a missing one is.
const LARGEST: u64 = 8 << 20;

thread_local! {
    static TEXT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

// (name = r3, name with its extension = r4) -> the text, or null
guest_hook!(T_Scr_AddSourceBuffer, |ctx, memory| {
    let name = memory.string(ctx.r4.as_u32(), LONGEST_NAME);
    let size = read(&name);
    drop(name);
    let Some(size) = size else {
        T_Scr_AddSourceBuffer.original(ctx, memory);
        return;
    };
    ctx.r3.u64 = u64::from(size + 1);
    T_Hunk_AllocateTempMemoryHigh.call(ctx, memory);
    let buffer = ctx.r3.as_u32();
    TEXT.with_borrow_mut(|text| {
        memory.store_bytes(buffer, text);
        text.clear();
        text.shrink_to(0);
    });
    memory.store_u8(buffer + size, 0);
    ctx.r3.u64 = u64::from(buffer);
});

// The mod's script of this name into TEXT, and its size; None when no mod has it.
fn read(name: &[u8]) -> Option<u32> {
    let path = files::mod_path(name)?;
    let shown = c_string(path.as_os_str().as_encoded_bytes());
    match fs::metadata(&path) {
        Ok(metadata) if metadata.len() > LARGEST => {
            log_warn!("mods: %s is larger than a script can be, left out", shown.as_c_str());
            return None;
        }
        Err(_) => return None,
        Ok(_) => {}
    }
    let mut text = match fs::read(&path) {
        Ok(text) => text,
        Err(_) => {
            log_warn!("mods: %s could not be read", shown.as_c_str());
            return None;
        }
    };
    // The compiler reads up to the terminating zero.
    let size = text.iter().position(|&byte| byte == 0).unwrap_or(text.len());
    text.truncate(size);
    let size = size as u32;
    TEXT.set(text);
    Some(size)
}
