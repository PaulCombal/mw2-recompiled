// Functions a mod's scripts call that the title has not: CoD Xe's, by their names, so
// that a mod written for it runs here as it is -- Bot Warfare's, for one (docs/mods.md,
// Script functions).
//
// The compiler finds a builtin by its name, T_Scr_GetFunction(&name, &type) for a
// function and T_Scr_GetMethod for a method (`self botaction(...)`), each giving its code
// or null, and the VM calls that code with no argument -- a method with the object, as a
// scr_entref_t in r3 -- which reads its arguments with Scr_Get* and answers with
// Scr_Add*. Called with no name, at the VM's start, each registers every builtin of its
// table with T_Scr_RegisterFunction, and the VM passes over a call to code it has not
// registered. With a mod enabled, these names are answered first, and registered first,
// with an address of the free bytes after the code (T_DATA_FreeCode) that runtime code is
// placed behind, so the VM's indirect call reaches it as it reaches the title's. Any other
// name is the title's, and without mods every name is. The title's openfile and closefile
// are a developer's (type 1), which its builds compile to nothing; its addtestclient is
// answered with one that also names the bot.
//
// The file functions read and write files below the mods' scriptdata/ alone
// (kernel/files.rs, script_data), the name refused otherwise: a script builds the name
// from strings, and those can come from other players. One file is open for reading at a
// time, as in CoD Xe, closed at the VM's end.
//
// Scr_Error and Scr_ParamError end the script's thread with a longjmp, and so can the
// title's own Scr_Get*: nothing owned is held over a call into the guest here, the text
// a function answers with copied to guest memory first.

use crate::guest::{GuestCode, GuestFunction, Memory, PPCContext, Register, guest_code, guest_hook, place, preserving};
use crate::log::{c_string, log_info, log_warn};
use crate::runtime::kernel::{self, files};
use crate::runtime::mods;
use crate::title::{
    T_Com_Printf, T_DATA_FreeCode, T_DATA_FreeCodeEnd, T_STR_PercentS, T_Scr_AddInt, T_Scr_AddString,
    T_Scr_AddUndefined, T_Scr_Error, T_Scr_GetFloat, T_Scr_GetFunction, T_Scr_GetInt, T_Scr_GetMethod,
    T_Scr_GetNumParam, T_Scr_GetString, T_Scr_ParamError, T_Scr_RegisterFunction, T_Scr_ShutdownSystem,
};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

// The bots, which call back into this module for their arguments and answers.
#[path = "bots.rs"]
mod bots;

// The names the scripts call, in the order their code is placed after T_DATA_FreeCode.
const FUNCTIONS: [(&str, GuestCode); 8] = [
    ("printconsole", guest_code!(|ctx, memory| { print_console(ctx, memory) })),
    ("filewrite", guest_code!(|ctx, memory| { file_write(ctx, memory) })),
    ("fileread", guest_code!(|ctx, memory| { file_read(ctx, memory) })),
    ("fileexists", guest_code!(|ctx, memory| { file_exists(ctx, memory) })),
    ("openfile", guest_code!(|ctx, memory| { open_file(ctx, memory) })),
    ("readstream", guest_code!(|ctx, memory| { read_stream(ctx, memory) })),
    ("closefile", guest_code!(|ctx, memory| { close_file(ctx, memory) })),
    ("addtestclient", guest_code!(|ctx, memory| { bots::add_test_client(ctx, memory) })),
];
const METHODS: [(&str, GuestCode); 6] = [
    ("botaction", guest_code!(|ctx, memory| { bots::action(ctx, memory) })),
    ("botstop", guest_code!(|ctx, memory| { bots::stop(ctx, memory) })),
    ("botmovement", guest_code!(|ctx, memory| { bots::movement(ctx, memory) })),
    ("botmeleeparams", guest_code!(|ctx, memory| { bots::melee_params(ctx, memory) })),
    ("botremoteangles", guest_code!(|ctx, memory| { bots::remote_angles(ctx, memory) })),
    ("botangles", guest_code!(|ctx, memory| { bots::angles(ctx, memory) })),
];
const _: () = assert!(((FUNCTIONS.len() + METHODS.len()) as u32) * 4 <= T_DATA_FreeCodeEnd - T_DATA_FreeCode);

const BUILTIN_ANY: u32 = 0; // a builtin of every build, not only a developer's

// A function's or method's guest address.
fn address(index: usize) -> u32 {
    T_DATA_FreeCode + index as u32 * 4
}

// The code placed behind the addresses, once, before the first name is answered with one.
fn placed(memory: Memory) -> bool {
    static PLACED: AtomicBool = AtomicBool::new(false);
    static REFUSED: AtomicBool = AtomicBool::new(false);
    if PLACED.load(Relaxed) {
        return true;
    }
    if REFUSED.load(Relaxed) {
        return false;
    }
    if scratch() == 0 {
        log_warn!("mods: no guest memory for the script functions; scripts that call them do not compile");
        REFUSED.store(true, Relaxed);
        return false;
    }
    let codes = FUNCTIONS.iter().chain(METHODS.iter()).map(|&(_, code)| code);
    for (index, code) in codes.enumerate() {
        if !place(memory, address(index), code) {
            log_warn!(
                "mods: no room for the script functions at %08X; scripts that call them do not compile",
                address(index)
            );
            REFUSED.store(true, Relaxed);
            return false;
        }
    }
    PLACED.store(true, Relaxed);
    true
}

// The builtin of this name: its index among FUNCTIONS then METHODS.
fn find(memory: Memory, name_at: u32, table: &[(&str, GuestCode)], first: usize) -> Option<usize> {
    if name_at == 0 {
        return None;
    }
    let name = memory.u32_at(name_at);
    if name == 0 {
        return None;
    }
    let name = memory.string(name, 32);
    table.iter().position(|(known, _)| known.as_bytes().eq_ignore_ascii_case(&name)).map(|index| first + index)
}

// (&name = r3, &type = r4) -> the code, or null
guest_hook!(T_Scr_GetFunction, |ctx, memory| {
    lookup(ctx, memory, &FUNCTIONS, 0, T_Scr_GetFunction);
});

guest_hook!(T_Scr_GetMethod, |ctx, memory| {
    lookup(ctx, memory, &METHODS, FUNCTIONS.len(), T_Scr_GetMethod);
});

fn lookup(ctx: &mut PPCContext, memory: Memory, table: &[(&str, GuestCode)], first: usize, title: GuestFunction) {
    if mods::mods().is_empty() {
        title.original(ctx, memory);
        return;
    }
    let name_at = ctx.r3.as_u32();
    if name_at == 0 {
        // The VM's start: each builtin registered, these first, as CoD Xe does.
        if placed(memory) {
            for (index, &(name, _)) in table.iter().enumerate() {
                let name = store_name(memory, first + index, name);
                call(ctx, memory, T_Scr_RegisterFunction, &[address(first + index), name]);
            }
        }
        title.original(ctx, memory);
        return;
    }
    let kind = ctx.r4.as_u32();
    if let Some(index) = find(memory, name_at, table, first)
        && placed(memory)
    {
        if kind != 0 {
            memory.store_u32(kind, BUILTIN_ANY);
        }
        ctx.r3.u64 = u64::from(address(index));
        return;
    }
    title.original(ctx, memory);
}

// A builtin's name in guest memory, where it stays (Scr_RegisterFunction's name).
fn store_name(memory: Memory, index: usize, name: &str) -> u32 {
    const ROOM: usize = 24;
    const _: () = assert!(((FUNCTIONS.len() + METHODS.len()) * ROOM) as u32 <= SCRATCH_COMMAND);
    store_text(memory, scratch() + (index * ROOM) as u32, name.as_bytes(), ROOM)
}

// (system = r3): the VM's end, at a level's end. A file left open is closed, and the bots'
// commands forgotten: the next level's scripts set them again.
guest_hook!(T_Scr_ShutdownSystem, |ctx, memory| {
    T_Scr_ShutdownSystem.original(ctx, memory);
    close_open_file();
    bots::forget_all();
});

// --- calling the title -----------------------------------------------------------------

// Guest memory of this module's own: the builtins' names, a command, short texts, an
// error's, a file's.
const SCRATCH_TEXT: u32 = 0x1000; // a file's text, from here
pub(super) const SCRATCH_COMMAND: u32 = 0x400; // a bot's usercmd (bots.rs)
pub(super) const SCRATCH_SHORT: u32 = 0x800; // a name and a key (bots.rs)
const SCRATCH_ERROR: u32 = 0xC00;
const LONGEST_TEXT: usize = 65535; // a file's text, as CoD Xe gives it
const SCRATCH_SIZE: u32 = SCRATCH_TEXT + LONGEST_TEXT as u32 + 1;

pub(super) fn scratch() -> u32 {
    static SCRATCH: AtomicU32 = AtomicU32::new(0);
    let mut at = SCRATCH.load(Relaxed);
    if at == 0 {
        // Script functions run on the server's thread alone.
        at = kernel::allocate_guest(SCRATCH_SIZE, 16);
        SCRATCH.store(at, Relaxed);
    }
    at
}

// A frame of the call's own: a variadic callee spills its register arguments into its
// caller's frame.
const FRAME: u32 = 0x100;

// Calls `function` with these integer arguments, from a frame of its own, every register
// put back after; `answer` reads what it answered first.
fn invoke<R>(
    ctx: &mut PPCContext,
    memory: Memory,
    function: GuestFunction,
    arguments: &[u32],
    answer: impl FnOnce(&PPCContext) -> R,
) -> R {
    preserving(ctx, |ctx| {
        ctx.r1.u64 = u64::from(ctx.r1.as_u32().wrapping_sub(FRAME) & !0xF);
        for (index, &argument) in arguments.iter().enumerate() {
            let value = u64::from(argument);
            match index {
                0 => ctx.r3.u64 = value,
                1 => ctx.r4.u64 = value,
                2 => ctx.r5.u64 = value,
                3 => ctx.r6.u64 = value,
                _ => unreachable!("four arguments at most"),
            }
        }
        function.call(ctx, memory);
        answer(ctx)
    })
}

/// Calls `function` with these integer arguments; its answer, r3.
pub(super) fn call(ctx: &mut PPCContext, memory: Memory, function: GuestFunction, arguments: &[u32]) -> u32 {
    invoke(ctx, memory, function, arguments, |ctx| ctx.r3.as_u32())
}

/// The same for a function that answers a float, in f1.
fn call_float(ctx: &mut PPCContext, memory: Memory, function: GuestFunction, arguments: &[u32]) -> f64 {
    invoke(ctx, memory, function, arguments, |ctx| ctx.f1.as_f64())
}

pub(super) fn parameters(ctx: &mut PPCContext, memory: Memory) -> u32 {
    call(ctx, memory, T_Scr_GetNumParam, &[])
}

/// The string argument's text, up to `limit` bytes; a script error for one not a string.
pub(super) fn string(ctx: &mut PPCContext, memory: Memory, index: u32, limit: usize) -> Vec<u8> {
    let at = call(ctx, memory, T_Scr_GetString, &[index]);
    memory.string(at, limit)
}

pub(super) fn int(ctx: &mut PPCContext, memory: Memory, index: u32) -> i32 {
    call(ctx, memory, T_Scr_GetInt, &[index]) as i32
}

pub(super) fn float(ctx: &mut PPCContext, memory: Memory, index: u32) -> f32 {
    call_float(ctx, memory, T_Scr_GetFloat, &[index]) as f32
}

pub(super) fn add_int(ctx: &mut PPCContext, memory: Memory, value: i32) {
    call(ctx, memory, T_Scr_AddInt, &[value as u32]);
}

fn add_undefined(ctx: &mut PPCContext, memory: Memory) {
    call(ctx, memory, T_Scr_AddUndefined, &[]);
}

// A text to guest memory at `at`, cut to `room - 1` bytes and terminated.
fn store_text(memory: Memory, at: u32, text: &[u8], room: usize) -> u32 {
    let size = text.len().min(room - 1);
    memory.store_bytes(at, &text[..size]);
    memory.store_u8(at + size as u32, 0);
    at
}

// The answer is the text at SCRATCH_TEXT, already stored; the VM copies it.
fn add_stored_string(ctx: &mut PPCContext, memory: Memory) {
    call(ctx, memory, T_Scr_AddString, &[scratch() + SCRATCH_TEXT]);
}

/// Ends the script's thread with this error; does not return when the title's does not.
pub(super) fn error(ctx: &mut PPCContext, memory: Memory, text: &[u8]) {
    let at = store_text(memory, scratch() + SCRATCH_ERROR, text, 0x400);
    call(ctx, memory, T_Scr_Error, &[at]);
}

/// The same, for the argument at `index`.
pub(super) fn parameter_error(ctx: &mut PPCContext, memory: Memory, index: u32, text: &[u8]) {
    let at = store_text(memory, scratch() + SCRATCH_ERROR, text, 0x400);
    call(ctx, memory, T_Scr_ParamError, &[index, at]);
}

// --- printconsole(text) ----------------------------------------------------------------

fn print_console(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 1 {
        return error(ctx, memory, b"Usage: printconsole(<string>)");
    }
    let at = call(ctx, memory, T_Scr_GetString, &[0]);
    call(ctx, memory, T_Com_Printf, &[0, T_STR_PercentS, at]);
}

// --- files ------------------------------------------------------------------------------

static OPEN: Mutex<Option<BufReader<File>>> = Mutex::new(None);

fn close_open_file() -> bool {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner).take().is_some()
}

// The file the script names, or None for a name outside scriptdata/, refused with a
// warning, or one to read that no mod has.
fn data_path(ctx: &mut PPCContext, memory: Memory, write: bool) -> Option<std::path::PathBuf> {
    let name = string(ctx, memory, 0, 256);
    match files::script_data(&name, write) {
        Ok(path) => path,
        Err(()) => {
            log_warn!(
                "mods: a script named the file \"%s\", outside scriptdata/: refused",
                c_string(name.as_slice()).as_c_str()
            );
            None
        }
    }
}

// filewrite(file, text, "write" | "append") -> 1 written, 0 not
fn file_write(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 3 {
        return error(ctx, memory, b"Usage: filewrite(<file>, <contents>, <mode>)");
    }
    let mode = string(ctx, memory, 2, 16);
    let append = if mode.eq_ignore_ascii_case(b"append") {
        Some(true)
    } else if mode.eq_ignore_ascii_case(b"write") {
        Some(false)
    } else {
        None
    };
    drop(mode);
    let Some(append) = append else {
        return parameter_error(ctx, memory, 2, b"filewrite: mode must be \"write\" or \"append\"");
    };
    let text_at = call(ctx, memory, T_Scr_GetString, &[1]);
    let written = data_path(ctx, memory, true).is_some_and(|path| {
        let text = memory.string(text_at, usize::MAX >> 1);
        let done = path.parent().is_none_or(|folder| fs::create_dir_all(folder).is_ok())
            && OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&path)
                .and_then(|mut file| file.write_all(&text))
                .is_ok();
        let shown = c_string(path.as_os_str().as_encoded_bytes());
        if done {
            log_info!("mods: a script wrote %s", shown.as_c_str());
        } else {
            log_warn!("mods: a script could not write %s", shown.as_c_str());
        }
        done
    });
    add_int(ctx, memory, i32::from(written));
}

// fileread(file) -> its text, at most LONGEST_TEXT bytes, or undefined
fn file_read(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 1 {
        return error(ctx, memory, b"Usage: fileread(<file>)");
    }
    let read = data_path(ctx, memory, false).and_then(|path| {
        let mut text = Vec::new();
        File::open(path).and_then(|file| file.take(LONGEST_TEXT as u64).read_to_end(&mut text)).ok()?;
        store_text(memory, scratch() + SCRATCH_TEXT, &text, LONGEST_TEXT + 1);
        Some(())
    });
    if read.is_some() { add_stored_string(ctx, memory) } else { add_undefined(ctx, memory) }
}

// fileexists(file) -> 1 or 0
fn file_exists(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 1 {
        return error(ctx, memory, b"Usage: fileexists(<file>)");
    }
    let exists = data_path(ctx, memory, false).is_some_and(|path| path.is_file());
    add_int(ctx, memory, i32::from(exists));
}

// openfile(file, "read") -> 1, or -1 for another mode, a file already open or none
fn open_file(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 2 {
        return error(ctx, memory, b"Usage: openfile(<file>, <mode>)");
    }
    let reading = string(ctx, memory, 1, 16).eq_ignore_ascii_case(b"read");
    let opened = reading
        && data_path(ctx, memory, false).is_some_and(|path| {
            let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
            if open.is_some() {
                return false;
            }
            *open = File::open(path).ok().map(BufReader::new);
            open.is_some()
        });
    add_int(ctx, memory, if opened { 1 } else { -1 });
}

// A line, with its end, as fgets reads one into 4096 bytes: a longer line comes in parts.
const LONGEST_LINE: usize = 4095;

// readstream() -> the open file's next line, or undefined at its end or with none open
fn read_stream(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 0 {
        return error(ctx, memory, b"Usage: readstream()");
    }
    let line = {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        open.as_mut().and_then(next_line)
    };
    let read = line.map(|line| store_text(memory, scratch() + SCRATCH_TEXT, &line, LONGEST_LINE + 1));
    if read.is_some() { add_stored_string(ctx, memory) } else { add_undefined(ctx, memory) }
}

fn next_line(file: &mut BufReader<File>) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    while line.len() < LONGEST_LINE {
        let buffer = file.fill_buf().ok()?;
        if buffer.is_empty() {
            break;
        }
        let room = LONGEST_LINE - line.len();
        let end = buffer.iter().take(room).position(|&byte| byte == b'\n').map(|at| at + 1);
        let taken = end.unwrap_or(buffer.len().min(room));
        line.extend_from_slice(&buffer[..taken]);
        file.consume(taken);
        if end.is_some() {
            break;
        }
    }
    (!line.is_empty()).then_some(line)
}

// closefile() -> 0, or -1 with none open
fn close_file(ctx: &mut PPCContext, memory: Memory) {
    if parameters(ctx, memory) != 0 {
        return error(ctx, memory, b"Usage: closefile()");
    }
    let closed = close_open_file();
    add_int(ctx, memory, if closed { 0 } else { -1 });
}
