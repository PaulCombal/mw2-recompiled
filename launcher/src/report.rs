// A bug report: one run of the game with its log kept, and what a reader needs to know
// about the machine.
//
// The game is started with MW2_REPORT=1 and MW2_LOG_FILE (src/runtime/report.rs), so its
// log names the graphics driver and ends with how the run performed. When it has ended,
// the log -- with what says who the player is taken out (scrub.rs), since an issue is
// public -- goes into one text file under reports/ with the system's description on top.
// When the system has vulkaninfo (vulkan-tools on Linux, System32's on Windows), what its
// --summary says of the drivers and devices goes in the file too, before the log: asked
// while the game runs, so that making the report does not wait on it, without the lines
// that name one card (its UUIDs) and with only the folders taken out, its versions being
// four numbers between dots that the log's scrub takes for addresses.
// GitHub's new-issue page is opened with that description filled in; the launcher has no
// account to file the issue with, and a page cannot be handed a file, so the player drags
// the file in and submits.
#![deny(unsafe_code)]

use crate::boundary::utf8;
use crate::scrub::{self, Folders};
use crate::{clock, setup, spawn};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

const FOLDER: &str = "reports";
const LOG: &str = "reports/run.log";
const NEW_ISSUE: &str = "https://github.com/PaulCombal/mw2-recompiled/issues/new";

/// Starts `program`, beside the launcher, with its log kept; `shaders_for` is the device
/// its shaders were compiled for (play.rs).
pub fn start(program: &str, shaders_for: &[u8]) -> Result<(), String> {
    let _ = fs::create_dir_all(FOLDER);
    let _ = fs::remove_file(LOG);
    let log = utf8(&std::path::absolute(LOG).unwrap_or_else(|_| PathBuf::from(LOG)));
    let mut set: Vec<(&str, &[u8])> = vec![("MW2_REPORT", b"1"), ("MW2_LOG_FILE", &log)];
    if !shaders_for.is_empty() {
        set.push(("MW2_SHADERS_COMPILED_FOR", shaders_for));
    }
    spawn::start(Path::new(program), &set).map_err(|error| format!("{program} could not be started: {error}"))?;
    *SUMMARY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ask_vulkan_summary());
    Ok(())
}

/// vulkaninfo's answer for the report being recorded, asked when its run started.
static SUMMARY: Mutex<Option<Receiver<Option<Vec<u8>>>>> = Mutex::new(None);

/// Runs vulkan_summary on a thread of its own; its answer comes on the receiver.
fn ask_vulkan_summary() -> Receiver<Option<Vec<u8>>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(vulkan_summary());
    });
    receive
}

/// The summary for the report: the one asked when the run started, or, for a run the
/// launcher before this one started, one asked now; at most two seconds' wait either way,
/// the window waiting with it.
fn take_vulkan_summary() -> Option<Vec<u8>> {
    let asked = SUMMARY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
    asked.unwrap_or_else(ask_vulkan_summary).recv_timeout(Duration::from_secs(2)).ok().flatten()
}

/// Whether a run was recorded and no report made of it: the launcher was ended with the
/// game, as Steam's "Exit game" does on a Steam Deck.
pub fn pending() -> bool {
    Path::new(LOG).is_file()
}

/// Forgets that run.
pub fn discard() {
    let _ = fs::remove_file(LOG);
}

/// The report, and the new-issue page's address, filled in.
pub struct Made {
    pub file: PathBuf,
    pub page: String,
}

// A folder both ways a log can spell it: with the system's separators, and with forward
// slashes. Nothing for no folder.
fn spellings(folder: &[u8]) -> Vec<Vec<u8>> {
    if folder.is_empty() {
        return Vec::new();
    }
    let native = if cfg!(windows) {
        folder.iter().map(|&b| if b == b'/' { b'\\' } else { b }).collect()
    } else {
        folder.to_vec()
    };
    let generic = if cfg!(windows) {
        folder.iter().map(|&b| if b == b'\\' { b'/' } else { b }).collect()
    } else {
        folder.to_vec()
    };
    vec![native, generic]
}

fn folders() -> Folders {
    let here = std::env::current_dir().map(|here| utf8(&here)).unwrap_or_default();
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|home| home.as_encoded_bytes().to_vec())
        .unwrap_or_default();
    Folders { here: spellings(&here), home: spellings(&home) }
}

/// After the game has ended.
pub fn make() -> Result<Made, String> {
    let raw =
        fs::read(LOG).map_err(|_| "The game left no log, so there is nothing to report. Did it start?".to_string())?;
    let log = scrub::scrub(&raw, &folders());

    let find = |what: &[u8]| log.windows(what.len()).position(|window| window == what);
    // The log's first line says which game wrote it.
    let what = if find(b"runtime (multiplayer").unwrap_or(usize::MAX) < find(b"\n").unwrap_or(usize::MAX) {
        "Multiplayer"
    } else {
        "Campaign"
    };
    let fault = find(b"[E] ----").is_some();
    let mut version = match mw2_launcher::current() {
        "" => "a development build".to_string(),
        current => current.to_string(),
    };
    if !mw2_launcher::kind().is_empty() {
        version += &format!(" {}", mw2_launcher::kind());
    }
    let mut graphics = scrub::first_line(&log, b"] report: graphics ");
    if graphics.is_empty() {
        graphics = b"unknown (the game did not get as far as the graphics device)";
    }

    // Bytes: what comes out of the log is as the log has it.
    let mut system = Vec::new();
    let mut line = |text: String| system.extend_from_slice(text.as_bytes());
    line(format!("- Version: {version}{}\n", if setup::USES_UPDATE { ", title update 6" } else { ", disc version" }));
    line(format!("- Game: {what}{}\n", if fault { ", the run ended on a fault" } else { ", the run ended normally" }));
    line(format!("- System: {}\n", machine::system()));
    line(format!("- Processor: {}\n", machine::processor()));
    line(format!("- Memory: {} GB\n", (machine::memory() + 512) / 1024));
    line(format!("- Memory modules: {}\n", machine::modules()));
    #[cfg(windows)]
    line(format!("- Memory Integrity: {}\n", machine::memory_integrity()));
    line(format!("- Power: {}\n", machine::power()));
    line(format!("- Power mode: {}\n", machine::power_mode()));
    system.extend_from_slice(b"- Graphics: ");
    system.extend_from_slice(graphics);
    system.push(b'\n');
    system.extend_from_slice(format!("- Display: {}\n", machine::displays()).as_bytes());
    let performance = scrub::performance(&log);

    let stamp = clock::local(clock::now()).map(|local| clock::stamp(&local)).unwrap_or_default();
    let name = format!("mw2-report-{stamp}.txt");
    let relative = Path::new(FOLDER).join(&name);
    let file = std::path::absolute(&relative).unwrap_or(relative);
    let mut text = b"Modern Warfare 2 recompiled: bug report\n\n".to_vec();
    text.extend_from_slice(&system);
    text.extend_from_slice(&performance);
    if let Some(summary) = take_vulkan_summary() {
        text.extend_from_slice(b"\n---- vulkaninfo --summary ----\n");
        let folders = folders();
        for line in summary.split(|&byte| byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.windows(4).any(|word| word == b"UUID" || word == b"LUID") {
                continue;
            }
            let mut line = line.to_vec();
            for (spellings, with) in [(&folders.here, &b"<game folder>"[..]), (&folders.home, b"<home>")] {
                for folder in spellings {
                    scrub::replace_all(&mut line, folder, with);
                }
            }
            text.extend_from_slice(&line);
            text.push(b'\n');
        }
    }
    text.extend_from_slice(b"\n---- log ----\n");
    text.extend_from_slice(&log);
    fs::write(&file, text)
        .map_err(|_| format!("The report could not be written to {}.", String::from_utf8_lossy(&utf8(&file))))?;
    // The log as the game wrote it says who the player is.
    let _ = fs::remove_file(LOG);

    // The body given here takes the place of the repository's own text for a new issue
    // (.github/ISSUE_TEMPLATE/issue.md), which sends people to this.
    let mut body = format!(
        "**What happened?**\n\n<!-- Describe the problem here: what you did, what you expected, what you saw. -->\n\n\n\
         **The report file**\n\n<!-- Drag {name} into this box. The launcher opened the folder it is in. -->\n\n\n\
         **System** (filled in by the launcher)\n\n"
    )
    .into_bytes();
    body.extend_from_slice(&system);
    body.extend_from_slice(&performance);
    let title = format!("{what}{}", if fault { ": crash " } else { ": " });
    let page = format!(
        "{NEW_ISSUE}?template=issue.md&title={}&body={}",
        scrub::encoded(title.as_bytes()),
        scrub::encoded(&body)
    );
    Ok(Made { file, page })
}

/// What `vulkaninfo --summary` prints, if the system has it and it ends within ten seconds
/// with something printed. One that has not is killed and left: a process stuck in a
/// driver may not end even then, and waiting for it would keep this thread for good.
fn vulkan_summary() -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Instant;
    // On Windows the system's own, by its whole path: a bare name is looked for beside the
    // launcher first, in the game's folder, where any archive could have put one.
    #[cfg(windows)]
    let program = {
        let root = std::env::var_os("SystemRoot")?;
        let program = Path::new(&root).join("System32").join("vulkaninfo.exe");
        if !program.is_file() {
            return None;
        }
        program
    };
    #[cfg(not(windows))]
    let program = "vulkaninfo";
    let mut command = Command::new(program);
    command.arg("--summary").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a console program started from the launcher's window would
        // flash a console of its own.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().ok()?;
    // Read as it is written, so that a full pipe cannot stop it before it ends.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let out = reader.join().ok()?;
    (!out.is_empty()).then_some(out)
}

/// Shows the page and the folder holding the file. False when the browser could not be
/// opened.
#[allow(unsafe_code)]
pub fn open(made: &Made) -> bool {
    use sdl3_sys::everything as sdl;
    use std::ffi::CString;
    let folder = utf8(made.file.parent().unwrap_or(Path::new("")));
    let generic: Vec<u8> = folder.iter().map(|&b| if cfg!(windows) && b == b'\\' { b'/' } else { b }).collect();
    let folder = CString::new(scrub::file_address(&generic)).unwrap_or_default();
    let page = CString::new(made.page.as_str()).unwrap_or_default();
    // SAFETY: C strings.
    unsafe {
        sdl::SDL_OpenURL(folder.as_ptr());
        sdl::SDL_OpenURL(page.as_ptr())
    }
}

// What the report says of the machine.
#[allow(unsafe_code)]
mod machine {
    use sdl3_sys::everything as sdl;

    /// The system's memory in MB, as SDL counts it.
    pub fn memory() -> i32 {
        // SAFETY: a plain call.
        unsafe { sdl::SDL_GetSystemRAM() }
    }

    /// A laptop on its battery runs its processor slower.
    pub fn power() -> String {
        let mut percent = -1;
        // SAFETY: an int to fill.
        let state = unsafe { sdl::SDL_GetPowerInfo(std::ptr::null_mut(), &mut percent) };
        if state == sdl::SDL_POWERSTATE_ON_BATTERY {
            if percent >= 0 { format!("on battery ({percent}%)") } else { "on battery".into() }
        } else if state == sdl::SDL_POWERSTATE_NO_BATTERY {
            "no battery".into()
        } else if state == sdl::SDL_POWERSTATE_CHARGING || state == sdl::SDL_POWERSTATE_CHARGED {
            "plugged in".into()
        } else {
            "unknown".into()
        }
    }

    /// A memory device of the firmware's table (SMBIOS type 17) that holds memory.
    pub struct Module {
        pub megabytes: u64,
        pub kind: String,
        /// MT/s: the speed it is run at, else the speed it is made for; 0 unknown.
        pub speed: u32,
        pub bank: String,
        pub locator: String,
    }

    /// The memory devices, `places` of them in the firmware's table, empty or not: built-in
    /// graphics read the system's memory, and one module where two could be halves what
    /// they can read. The places name the channels on most machines.
    pub fn modules_text(places: usize, filled: &[Module]) -> String {
        if places == 0 {
            return "unknown (the firmware lists none)".into();
        }
        let mut text = format!("{} of {places} filled", filled.len());
        for (i, module) in filled.iter().enumerate() {
            text += if i == 0 { ": " } else { ", " };
            text += &if module.megabytes == 0 {
                "size unknown".to_string()
            } else if module.megabytes % 1024 == 0 {
                format!("{} GB", module.megabytes / 1024)
            } else {
                format!("{} MB", module.megabytes)
            };
            if !module.kind.is_empty() {
                text += &format!(" {}", module.kind);
            }
            if module.speed != 0 {
                text += &format!(" at {} MT/s", module.speed);
            }
            let place: Vec<&str> =
                [module.bank.trim(), module.locator.trim()].into_iter().filter(|name| !name.is_empty()).collect();
            if !place.is_empty() {
                text += &format!(" in {}", place.join(" / "));
            }
        }
        text
    }

    /// The firmware's table as Windows hands it over: its type 17 entries, the places, and
    /// those filled. Each entry is its formatted part, then its strings, each ending in a
    /// zero, and a zero after the last (two zeros when it has none).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn smbios_modules(table: &[u8]) -> (usize, Vec<Module>) {
        let byte = |at: usize| table.get(at).copied().unwrap_or(0);
        let word = |at: usize| u16::from_le_bytes([byte(at), byte(at + 1)]);
        let (mut places, mut filled) = (0, Vec::new());
        let mut at = 0;
        while at + 4 <= table.len() {
            let (kind, length) = (byte(at), byte(at + 1) as usize);
            if length < 4 || at + length > table.len() {
                break;
            }
            let mut end = at + length;
            while end + 1 < table.len() && (table[end] != 0 || table[end + 1] != 0) {
                end += 1;
            }
            let strings = &table[at + length..end.min(table.len())];
            let string = |index: u8| -> String {
                if index == 0 {
                    return String::new();
                }
                let text = strings.split(|&b| b == 0).nth(index as usize - 1).unwrap_or_default();
                String::from_utf8_lossy(text).into_owned()
            };
            if kind == 127 {
                break;
            }
            if kind == 17 && length >= 0x15 {
                places += 1;
                let field = |offset: usize| if offset + 2 <= length { word(at + offset) } else { 0 };
                let size = field(0x0C);
                if size != 0 {
                    let megabytes = match size {
                        0xFFFF => 0,
                        0x7FFF if length >= 0x20 => {
                            (u32::from_le_bytes([byte(at + 0x1C), byte(at + 0x1D), byte(at + 0x1E), byte(at + 0x1F)])
                                & 0x7FFF_FFFF) as u64
                        }
                        _ if size & 0x8000 != 0 => (size & 0x7FFF) as u64 / 1024,
                        _ => size as u64,
                    };
                    let kind = match byte(at + 0x12) {
                        0x12 => "DDR",
                        0x13 => "DDR2",
                        0x18 => "DDR3",
                        0x1A => "DDR4",
                        0x1B => "LPDDR",
                        0x1C => "LPDDR2",
                        0x1D => "LPDDR3",
                        0x1E => "LPDDR4",
                        0x22 => "DDR5",
                        0x23 => "LPDDR5",
                        _ => "",
                    };
                    let known = |speed: u16| if speed == 0xFFFF { 0 } else { speed as u32 };
                    let configured = known(field(0x20));
                    filled.push(Module {
                        megabytes,
                        kind: kind.into(),
                        speed: if configured != 0 { configured } else { known(field(0x15)) },
                        bank: string(byte(at + 0x11)),
                        locator: string(byte(at + 0x10)),
                    });
                }
            }
            at = end + 2;
        }
        (places, filled)
    }

    /// udev's record of the firmware's table, which anyone may read where the table itself
    /// is root's: MEMORY_DEVICE_<n>_<field>=<value> lines.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn udev_modules(record: &[u8]) -> (usize, Vec<Module>) {
        use std::collections::BTreeMap;
        let mut devices: BTreeMap<usize, BTreeMap<String, String>> = BTreeMap::new();
        for line in record.split(|&b| b == b'\n') {
            let Some(rest) = line.strip_prefix(b"E:MEMORY_DEVICE_") else { continue };
            let text = String::from_utf8_lossy(rest);
            let Some((key, value)) = text.split_once('=') else { continue };
            let Some((number, field)) = key.split_once('_') else { continue };
            let Ok(number) = number.parse::<usize>() else { continue };
            devices.entry(number).or_default().insert(field.into(), value.into());
        }
        let places = devices.keys().next_back().map_or(0, |last| last + 1);
        let mut filled = Vec::new();
        for fields in devices.values() {
            let get = |name: &str| fields.get(name).cloned().unwrap_or_default();
            let size = get("SIZE").parse::<u64>().unwrap_or(0);
            if get("PRESENT") == "0" || size == 0 {
                continue;
            }
            let speed = |name: &str| get(name).parse::<u32>().unwrap_or(0);
            let configured = speed("CONFIGURED_SPEED_MTS");
            filled.push(Module {
                megabytes: size >> 20,
                kind: get("TYPE"),
                speed: if configured != 0 { configured } else { speed("SPEED_MTS") },
                bank: get("BANK_LOCATOR"),
                locator: get("LOCATOR"),
            });
        }
        (places, filled)
    }

    #[cfg(not(windows))]
    pub fn modules() -> String {
        match std::fs::read("/run/udev/data/+dmi:id") {
            Ok(record) => {
                let (places, filled) = udev_modules(&record);
                modules_text(places, &filled)
            }
            Err(_) => "unknown (no udev record of the firmware's table)".into(),
        }
    }

    /// How the system runs the processor: the firmware's platform profile where the
    /// laptop has one, and the frequency driver, governor and energy preference.
    #[cfg(not(windows))]
    pub fn power_mode() -> String {
        let read = |path: &str| std::fs::read_to_string(path).map(|text| text.trim().to_string()).unwrap_or_default();
        let mut parts = Vec::new();
        let profile = read("/sys/firmware/acpi/platform_profile");
        if !profile.is_empty() {
            parts.push(format!("platform profile {profile}"));
        }
        let cpu = "/sys/devices/system/cpu/cpu0/cpufreq/";
        let driver = read(&format!("{cpu}scaling_driver"));
        let governor = read(&format!("{cpu}scaling_governor"));
        if !governor.is_empty() {
            let by = if driver.is_empty() { String::new() } else { format!(" ({driver})") };
            parts.push(format!("governor {governor}{by}"));
        }
        let preference = read(&format!("{cpu}energy_performance_preference"));
        if !preference.is_empty() {
            parts.push(format!("energy preference {preference}"));
        }
        if parts.is_empty() { "unknown".into() } else { parts.join(", ") }
    }

    #[cfg(windows)]
    pub fn modules() -> String {
        use windows::*;
        const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
        // SAFETY: asked for the size first, then into a buffer of that size.
        let data = unsafe {
            let size = GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0);
            let mut data = vec![0u8; size as usize];
            if size == 0 || GetSystemFirmwareTable(RSMB, 0, data.as_mut_ptr().cast(), size) != size {
                return "unknown (the system did not give the firmware's table)".into();
            }
            data
        };
        // RawSMBIOSData: four bytes of versions, the table's length, the table.
        let length = u32::from_le_bytes(data.get(4..8).and_then(|b| b.try_into().ok()).unwrap_or_default()) as usize;
        let table = data.get(8..8 + length).unwrap_or_default();
        let (places, filled) = smbios_modules(table);
        modules_text(places, &filled)
    }

    /// Windows' power mode (Settings, Power: best power efficiency, balanced or best
    /// performance), the power plan under it, and the energy saver.
    #[cfg(windows)]
    pub fn power_mode() -> String {
        use std::ffi::c_void;
        use windows::*;
        #[repr(C)]
        #[derive(Clone, Copy, PartialEq)]
        struct Guid(u32, u16, u16, [u8; 8]);
        const MODES: [(Guid, &str); 4] = [
            (Guid(0x961CC777, 0x2547, 0x4F9D, [0x81, 0x74, 0x7D, 0x86, 0x18, 0x1B, 0x8A, 0x7A]), "best power efficiency"),
            (Guid(0, 0, 0, [0; 8]), "balanced"),
            (Guid(0x3AF9B8D9, 0x7C97, 0x431D, [0xAD, 0x78, 0x34, 0xA8, 0xBF, 0xEA, 0x43, 0x9F]), "better performance"),
            (Guid(0xDED574B5, 0x45A0, 0x4F42, [0x87, 0x37, 0x46, 0x34, 0x5C, 0x09, 0xC2, 0x38]), "best performance"),
        ];
        type Overlay = unsafe extern "system" fn(*mut Guid) -> u32;
        type Active = unsafe extern "system" fn(*mut c_void, *mut *mut Guid) -> u32;
        type FriendlyName =
            unsafe extern "system" fn(*mut c_void, *const Guid, *const Guid, *const Guid, *mut u8, *mut u32) -> u32;
        let mut parts = Vec::new();
        // SAFETY: powrprof's exports, called as they are declared; the plan's GUID is the
        // system's to free with LocalFree.
        unsafe {
            let library = LoadLibraryW(wide("powrprof.dll").as_ptr());
            if !library.is_null() {
                let overlay = GetProcAddress(library, c"PowerGetEffectiveOverlayScheme".as_ptr().cast());
                if !overlay.is_null() {
                    let overlay: Overlay = std::mem::transmute(overlay);
                    let mut mode = Guid(0, 0, 0, [0; 8]);
                    if overlay(&mut mode) == 0 {
                        match MODES.iter().find(|(guid, _)| *guid == mode) {
                            Some((_, name)) => parts.push(name.to_string()),
                            None => parts.push(format!(
                                "mode {:08X}-{:04X}-{:04X}-{}",
                                mode.0,
                                mode.1,
                                mode.2,
                                mode.3.iter().map(|b| format!("{b:02X}")).collect::<String>()
                            )),
                        }
                    }
                }
                let active = GetProcAddress(library, c"PowerGetActiveScheme".as_ptr().cast());
                let friendly = GetProcAddress(library, c"PowerReadFriendlyName".as_ptr().cast());
                if !active.is_null() && !friendly.is_null() {
                    let (active, friendly): (Active, FriendlyName) =
                        (std::mem::transmute(active), std::mem::transmute(friendly));
                    let mut plan: *mut Guid = std::ptr::null_mut();
                    if active(std::ptr::null_mut(), &mut plan) == 0 && !plan.is_null() {
                        let mut name = [0u16; 128];
                        let mut size = size_of_val(&name) as u32;
                        let null = std::ptr::null();
                        if friendly(std::ptr::null_mut(), plan, null, null, name.as_mut_ptr().cast(), &mut size) == 0 {
                            let length = name.iter().position(|&unit| unit == 0).unwrap_or(name.len());
                            parts.push(format!("plan {}", String::from_utf16_lossy(&name[..length])));
                        }
                        LocalFree(plan.cast());
                    }
                }
            }
            #[repr(C)]
            struct PowerStatus {
                line: u8,
                battery: u8,
                percent: u8,
                saver: u8,
                life: u32,
                full_life: u32,
            }
            let mut status = PowerStatus { line: 0, battery: 0, percent: 0, saver: 0, life: 0, full_life: 0 };
            if GetSystemPowerStatus((&raw mut status).cast()) != 0 && status.saver & 1 != 0 {
                parts.push("energy saver on".into());
            }
        }
        if parts.is_empty() { "unknown".into() } else { parts.join(", ") }
    }

    pub fn displays() -> String {
        let mut all = String::new();
        let mut count = 0;
        // SAFETY: SDL's list, read and freed; each mode SDL's own.
        unsafe {
            let displays = sdl::SDL_GetDisplays(&mut count);
            if !displays.is_null() {
                for i in 0..count.max(0) as usize {
                    let mode = sdl::SDL_GetCurrentDisplayMode(*displays.add(i));
                    if let Some(mode) = mode.as_ref() {
                        let comma = if all.is_empty() { "" } else { ", " };
                        all += &format!("{comma}{}x{} at {:.0} Hz", mode.w, mode.h, mode.refresh_rate);
                    }
                }
                sdl::SDL_free(displays.cast());
            }
        }
        if all.is_empty() { "unknown".into() } else { all }
    }

    fn threads() -> i32 {
        // SAFETY: a plain call.
        unsafe { sdl::SDL_GetNumLogicalCPUCores() }
    }

    fn named(mut name: String) -> String {
        name.truncate(name.trim_end_matches(' ').len());
        if name.is_empty() {
            name = "unknown".into();
        }
        format!("{name}, {} threads", threads())
    }

    #[cfg(not(windows))]
    pub fn system() -> String {
        use std::ffi::{CStr, c_char, c_int};
        // struct utsname, Linux's: six fields of 65 bytes.
        #[repr(C)]
        struct Utsname {
            fields: [[c_char; 65]; 6],
        }
        unsafe extern "C" {
            fn uname(name: *mut Utsname) -> c_int;
        }
        let mut name = String::from("Linux");
        let release = std::fs::read("/etc/os-release").unwrap_or_default();
        for line in release.split(|&byte| byte == b'\n') {
            if let Some(pretty) = line.strip_prefix(b"PRETTY_NAME=") {
                name = String::from_utf8_lossy(pretty).replace('"', "");
            }
        }
        let mut kernel = Utsname { fields: [[0; 65]; 6] };
        // SAFETY: a struct utsname to fill; its fields end in a zero.
        if unsafe { uname(&mut kernel) } == 0 {
            let release = unsafe { CStr::from_ptr(kernel.fields[2].as_ptr()) };
            name += &format!(", kernel {}", release.to_string_lossy());
        }
        let desktop = std::env::var_os("XDG_CURRENT_DESKTOP").map(|value| value.to_string_lossy().into_owned());
        let session = std::env::var_os("XDG_SESSION_TYPE").map(|value| value.to_string_lossy().into_owned());
        if desktop.is_some() || session.is_some() {
            let on = if desktop.is_some() && session.is_some() { " on " } else { "" };
            name += &format!(", {}{on}{}", desktop.unwrap_or_default(), session.unwrap_or_default());
        }
        name
    }

    #[cfg(not(windows))]
    pub fn processor() -> String {
        let cpu = std::fs::read("/proc/cpuinfo").unwrap_or_default();
        let name = cpu
            .split(|&byte| byte == b'\n')
            .find(|line| line.starts_with(b"model name") && line.contains(&b':'))
            .map(|line| {
                let colon = line.iter().position(|&byte| byte == b':').unwrap_or(0);
                String::from_utf8_lossy(line.get(colon + 2..).unwrap_or_default()).into_owned()
            })
            .unwrap_or_default();
        named(name)
    }

    #[cfg(windows)]
    mod windows {
        use std::ffi::c_void;

        pub const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
        pub const RRF_RT_REG_SZ: u32 = 0x2;
        pub const RRF_RT_REG_DWORD: u32 = 0x18;
        pub const ERROR_SUCCESS: i32 = 0;

        #[link(name = "advapi32")]
        unsafe extern "system" {
            pub fn RegGetValueW(
                key: isize,
                subkey: *const u16,
                value: *const u16,
                flags: u32,
                kind: *mut u32,
                data: *mut c_void,
                size: *mut u32,
            ) -> i32;
            pub fn GetModuleHandleW(name: *const u16) -> *mut c_void;
            pub fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
            pub fn LoadLibraryW(name: *const u16) -> *mut c_void;
            pub fn LocalFree(memory: *mut c_void) -> *mut c_void;
            pub fn GetSystemFirmwareTable(provider: u32, id: u32, buffer: *mut c_void, size: u32) -> u32;
            pub fn GetSystemPowerStatus(status: *mut c_void) -> i32;
        }

        pub fn wide(text: &str) -> Vec<u16> {
            text.encode_utf16().chain(Some(0)).collect()
        }
    }

    #[cfg(windows)]
    fn registry(key: &str, value: &str) -> String {
        use windows::*;
        let mut text = [0u16; 256];
        let mut size = size_of_val(&text) as u32;
        let (key, value) = (wide(key), wide(value));
        // SAFETY: wide strings and a buffer of `size` bytes.
        let found = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if found != ERROR_SUCCESS {
            return String::new();
        }
        let length = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..length])
    }

    #[cfg(windows)]
    pub fn system() -> String {
        let key = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
        let mut name = registry(key, "ProductName");
        let build = registry(key, "CurrentBuild");
        // Windows 11 still calls itself 10 there; the build number tells them apart.
        if crate::cnum::atoi(build.as_bytes()) >= 22000 {
            name = name.replace("Windows 10", "Windows 11");
        }
        format!("{name} {} (build {build})", registry(key, "DisplayVersion"))
    }

    #[cfg(windows)]
    pub fn processor() -> String {
        named(registry("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0", "ProcessorNameString"))
    }

    /// Windows' Memory Integrity runs the kernel under the hypervisor, which makes every
    /// change of a page's protection dearer, and the game's memory watch makes thousands a
    /// second. The system says whether it is running; the setting is the fallback.
    #[cfg(windows)]
    pub fn memory_integrity() -> String {
        use std::ffi::c_void;
        use windows::*;
        #[repr(C)]
        struct CodeIntegrity {
            length: u32,
            options: u32,
        }
        const CODE_INTEGRITY_INFORMATION: u32 = 103; // SystemCodeIntegrityInformation
        const HYPERVISOR_ENFORCED: u32 = 0x400; // CODEINTEGRITY_OPTION_HVCI_KMCI_ENABLED
        type Query = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;
        // SAFETY: ntdll's export, called as it is declared.
        unsafe {
            let query = GetProcAddress(
                GetModuleHandleW(wide("ntdll.dll").as_ptr()),
                c"NtQuerySystemInformation".as_ptr().cast(),
            );
            if !query.is_null() {
                let query: Query = std::mem::transmute(query);
                let mut information = CodeIntegrity { length: size_of::<CodeIntegrity>() as u32, options: 0 };
                if query(
                    CODE_INTEGRITY_INFORMATION,
                    (&raw mut information).cast(),
                    size_of::<CodeIntegrity>() as u32,
                    std::ptr::null_mut(),
                ) >= 0
                {
                    return if information.options & HYPERVISOR_ENFORCED != 0 { "on" } else { "off" }.into();
                }
            }
            let (mut on, mut size) = (0u32, 4u32);
            let key =
                wide("SYSTEM\\CurrentControlSet\\Control\\DeviceGuard\\Scenarios\\HypervisorEnforcedCodeIntegrity");
            if RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                wide("Enabled").as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut on).cast(),
                &mut size,
            ) != ERROR_SUCCESS
            {
                return "off (not set)".into();
            }
            if on != 0 { "on (set; the system did not say whether it runs)" } else { "off" }.into()
        }
    }
}
