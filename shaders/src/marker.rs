// Whether every shader of the game is compiled for this computer.
//
// The compile pass (src/runtime/compile_shaders.rs), run by each game for itself, builds every shader in the
// game's files into its pipeline cache, then writes this marker: what the cache was made for. The cache holds good while
// all of it still holds -- the same shader code (this build's), the same device, driver
// and cache format, the same resolution scale (it is in the translated code), and the
// same files of the game. Anything else and the driver would compile shaders as the game
// meets them, which is the stutter the pass is there to remove, so the launcher has the
// pass run again before the game starts, and a game started without the launcher starts it.
// Each game has a cache and a marker of its own (shader_build::Title), and each scale too,
// so a change of resolution and back finds the first still compiled.
//
// A fingerprint is compared whole, so the pass and the game write and read it
// through the same code here.
#![allow(clippy::missing_safety_doc)]

use crate::host::files;
use crate::pipeline;
use crate::shader_build::{BUILD_ID, Title, cache_file};
use ash::vk;
use std::ffi::{CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};

/// Beside its cache (shader_build::cache_file), for the same game and scale.
pub fn marker_file(title: Title, scaled: bool) -> &'static str {
    match (title, scaled) {
        (Title::Campaign, false) => "cache/compiled-sp.txt",
        (Title::Campaign, true) => "cache/compiled-sp-scaled.txt",
        (Title::Multiplayer, false) => "cache/compiled-mp.txt",
        (Title::Multiplayer, true) => "cache/compiled-mp-scaled.txt",
    }
}

// A path's text, as std::filesystem::path::u8string gives it.
fn utf8(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        path.to_string_lossy().into_owned().into_bytes()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// std::getline's lines: split at '\n', none after a last '\n'.
fn lines(text: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = text.split(|&byte| byte == b'\n').collect();
    if lines.last().is_some_and(|last| last.is_empty()) {
        lines.pop();
    }
    lines
}

fn key(line: &[u8]) -> &[u8] {
    &line[..line.iter().position(|&byte| byte == b' ').unwrap_or(line.len())]
}

// The fastfiles of the disc and of title update 6, by name.
const OWN_FASTFILES: &[&str] = &[
    "af_caves",
    "af_chase",
    "airport",
    "arcadia",
    "boneyard",
    "cliffhanger",
    "co_hunted",
    "code_post_gfx",
    "code_post_gfx_mp",
    "common",
    "common_mp",
    "contingency",
    "dc_whitehouse",
    "dcburning",
    "dcemp",
    "dlc1_ui_mp",
    "dlc2_ui_mp",
    "ending",
    "estate",
    "favela",
    "favela_escape",
    "gulag",
    "invasion",
    "iw4_credits",
    "mp_afghan",
    "mp_afghan_load",
    "mp_boneyard",
    "mp_boneyard_load",
    "mp_brecourt",
    "mp_brecourt_load",
    "mp_checkpoint",
    "mp_checkpoint_load",
    "mp_derail",
    "mp_derail_load",
    "mp_estate",
    "mp_estate_load",
    "mp_favela",
    "mp_favela_load",
    "mp_highrise",
    "mp_highrise_load",
    "mp_invasion",
    "mp_invasion_load",
    "mp_nightshift",
    "mp_nightshift_load",
    "mp_quarry",
    "mp_quarry_load",
    "mp_rundown",
    "mp_rundown_load",
    "mp_rust",
    "mp_rust_load",
    "mp_subbase",
    "mp_subbase_load",
    "mp_terminal",
    "mp_terminal_load",
    "mp_underpass",
    "mp_underpass_load",
    "oilrig",
    "patch_mp",
    "roadkill",
    "so_ac130_co_hunted",
    "so_assault_oilrig",
    "so_bridge",
    "so_chopper_invasion",
    "so_crossing_so_bridge",
    "so_defense_invasion",
    "so_defuse_favela_escape",
    "so_demo_so_bridge",
    "so_download_arcadia",
    "so_escape_airport",
    "so_forest_contingency",
    "so_ghillies",
    "so_hidden_so_ghillies",
    "so_intel_boneyard",
    "so_juggernauts_favela",
    "so_killspree_favela",
    "so_killspree_invasion",
    "so_killspree_trainer",
    "so_rooftop_contingency",
    "so_sabotage_cliffhanger",
    "so_showers_gulag",
    "so_snowrace1_cliffhanger",
    "so_snowrace2_cliffhanger",
    "so_takeover_estate",
    "so_takeover_oilrig",
    "trainer",
    "ui",
    "ui_mp",
];

fn own_fastfile(file: &Path) -> bool {
    let stem = utf8(Path::new(file.file_stem().unwrap_or_default()));
    OWN_FASTFILES.iter().any(|name| name.as_bytes() == stem.as_slice())
}

// Which game loads a fastfile of `game/`: the multiplayer its maps (mp_...) and what else
// it has of its own (..._mp), the campaign the rest of the disc's and the update's.
// Neither executable names a file of the other's. One that is not the title's own is a
// custom map's, which the multiplayer alone loads.
fn loaded_by(file: &Path) -> Title {
    let stem = utf8(Path::new(file.file_stem().unwrap_or_default()));
    if !own_fastfile(file) || stem.starts_with(b"mp_") || stem.ends_with(b"_mp") {
        Title::Multiplayer
    } else {
        Title::Campaign
    }
}

// The order std::sort gives paths of one folder: their names' native characters
// compared one by one (bytes here, UTF-16 units on Windows).
fn native_order(path: &Path) -> Vec<u32> {
    let name = path.file_name().unwrap_or_default();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        name.as_bytes().iter().map(|&byte| u32::from(byte)).collect()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        name.encode_wide().map(u32::from).collect()
    }
}

/// Which game loads a mod MW2_MODS names: `name:sp` the campaign (and Special Ops),
/// `name:mp` the multiplayer, `name` both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModGame {
    Both,
    Campaign,
    Multiplayer,
}

/// MW2_MODS's entries (separated by commas), in its order: each name and its game. A
/// name that is not one plain folder name is left out, and an entry of an unknown game.
pub fn mod_entries(list: &[u8]) -> Vec<(&[u8], ModGame)> {
    let mut entries = Vec::new();
    for entry in list.split(|&byte| byte == b',') {
        let entry = entry.trim_ascii();
        let (name, game) = match entry.iter().rposition(|&byte| byte == b':') {
            None => (entry, Some(ModGame::Both)),
            Some(colon) => (
                entry[..colon].trim_ascii(),
                match entry[colon + 1..].trim_ascii() {
                    b"sp" => Some(ModGame::Campaign),
                    b"mp" => Some(ModGame::Multiplayer),
                    _ => None,
                },
            ),
        };
        let Some(game) = game else { continue };
        if name.is_empty()
            || name == b"."
            || name == b".."
            || name.iter().any(|&byte| matches!(byte, b'/' | b'\\' | b':' | 0))
        {
            continue;
        }
        entries.push((name, game));
    }
    entries
}

/// Whether a file of a mod's folder, by its path from the folder ('/' between names, any
/// case), is the mod's own rather than one the game loads: its description -- the
/// launcher's mod.toml, CoD Xe's mod.arena and preview.dds -- or what its scripts read and
/// write while they run, below scriptdata/ (its waypoints, which an editor in the game
/// rewrites, its bots' names). The game hashes none of them for the online fingerprint and
/// the launcher lists none as a file in place of the game's. The settings files, sp.cfg and
/// mp.cfg, are the game's to run and each side's to count.
pub fn mods_own_file(path: &[u8]) -> bool {
    let path = path.to_ascii_lowercase();
    matches!(path.as_slice(), b"mod.toml" | b"mod.arena" | b"preview.dds") || path.starts_with(b"scriptdata/")
}

/// The folders of the mods `list` (MW2_MODS) names for `game`, in its order: `mods/<name>`
/// beside the game folder. Both: every mod named, whichever game loads it. A name whose
/// folder is not there gives none.
pub fn mod_folders(game_folder: &Path, list: &[u8], game: ModGame) -> Vec<PathBuf> {
    let root = game_folder.parent().unwrap_or(Path::new("")).join("mods");
    let mut folders = Vec::new();
    for (name, loaded_by) in mod_entries(list) {
        if game != ModGame::Both && loaded_by != ModGame::Both && loaded_by != game {
            continue;
        }
        let Ok(name) = std::str::from_utf8(name) else { continue };
        let folder = root.join(name);
        // Windows finds a folder by its name in any case: one mod named twice so loads once.
        let same = |other: &PathBuf| {
            if cfg!(windows) { other.as_os_str().eq_ignore_ascii_case(folder.as_os_str()) } else { *other == folder }
        };
        if folder.is_dir() && !folders.iter().any(same) {
            folders.push(folder);
        }
    }
    folders
}

/// Whether `name`, a folder of `dlc/`, is an installed package's: up to 42 letters and
/// digits, the most the console's content data holds, with `<name>.txt` beside it, which
/// the launcher writes last (launcher/src/dlc.rs). The game lists the same ones
/// (src/runtime/kernel/content.rs).
pub fn is_dlc_folder(root: &Path, name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 42
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && root.join(name).is_dir()
        && root.join(format!("{name}.txt")).is_file()
}

/// The folders of the downloadable content the launcher installed: `dlc/<package>`
/// beside the game folder (is_dlc_folder), each a package's files, which the multiplayer
/// mounts as a drive and loads its maps from (src/runtime/kernel/content.rs).
pub fn dlc_folders(game_folder: &Path) -> Vec<PathBuf> {
    let root = game_folder.parent().unwrap_or(Path::new("")).join("dlc");
    let mut folders: Vec<PathBuf> = match fs::read_dir(&root) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_dlc_folder(&root, name))
            .map(|name| root.join(name))
            .collect(),
        Err(_) => Vec::new(),
    };
    folders.sort_by_cached_key(|path| native_order(path));
    folders
}

fn fastfiles_in(folder: &Path, own_only: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(folder) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "ff") && (!own_only || own_fastfile(&path)) {
                files.push(path);
            }
        }
    }
    files.sort_by_cached_key(|path| native_order(path));
    files
}

/// The executable a game is, which carries a few shaders of its own.
pub fn executable(title: Title) -> &'static str {
    match title {
        Title::Campaign => "default.xex",
        Title::Multiplayer => "default_mp.xex",
    }
}

/// The files `title`'s pass reads its shaders from: the fastfiles in `game` that game
/// loads (loaded_by), and its executable. The fastfiles are the game's own, from the disc
/// and the update, unless `custom_maps` (MW2_CUSTOM_MAPS): then every one, a custom map's
/// included. Without it the multiplayer loads no other, and the pass does not read one
/// either. Then, for the multiplayer, the fastfiles of the downloadable content
/// (dlc_folders), and those of the mods in `mods` (mod_folders, for that game), which the
/// game loads in place of its own of the same name or as files it has not got.
pub fn game_files(title: Title, game: &Path, custom_maps: bool, mods: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = fastfiles_in(game, !custom_maps);
    files.retain(|file| loaded_by(file) == title);
    let dlc = if title == Title::Multiplayer { dlc_folders(game) } else { Vec::new() };
    for folder in dlc.iter().chain(mods) {
        files.extend(fastfiles_in(folder, false));
    }
    files.push(game.join(executable(title)));
    files
}

// libstdc++'s file_clock counts from 2174-01-01: the seconds from the Unix epoch to it.
#[cfg(unix)]
const FILE_CLOCK_EPOCH: i128 = 6_437_664_000;

// A file's last write in microseconds of std::filesystem::file_time_type's epoch, as
// duration_cast gives them (toward zero).
fn written(metadata: &fs::Metadata) -> i64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let nanoseconds =
            (i128::from(metadata.mtime()) - FILE_CLOCK_EPOCH) * 1_000_000_000 + i128::from(metadata.mtime_nsec());
        (nanoseconds / 1000) as i64
    }
    #[cfg(windows)]
    {
        // libc++ on Windows: the Unix epoch, from the FILETIME's 100 ns.
        use std::os::windows::fs::MetadataExt;
        let ticks = i128::from(metadata.last_write_time()) - 116_444_736_000_000_000;
        (ticks * 100 / 1000) as i64
    }
}

/// What a cache made now would be good for: a line a fact, as the marker keeps them.
/// `scaled` is whether either scale is past 1 as the device draws them (shader_build.rs),
/// which is what the shaders depend on, `title`, `custom_maps` and `mods` as game_files.
///
/// # Safety
/// `physical` is a physical device of `instance`.
pub unsafe fn fingerprint(
    title: Title,
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    scaled: bool,
    game: &Path,
    custom_maps: bool,
    mods: &[PathBuf],
) -> Vec<u8> {
    let mut text = format!("build {BUILD_ID}\n").into_bytes();
    let mut p = vk::PhysicalDeviceProperties::default();
    // SAFETY: the caller's.
    unsafe { (instance.fp_v1_0().get_physical_device_properties)(physical, &mut p) };
    let name = unsafe { CStr::from_ptr(p.device_name.as_ptr()) };
    text.extend_from_slice(format!("device-id {}\n", unsafe { pipeline::device_id(instance, physical) }).as_bytes());
    text.extend_from_slice(format!("device {:04x}:{:04x} ", p.vendor_id, p.device_id).as_bytes());
    text.extend_from_slice(name.to_bytes());
    text.extend_from_slice(format!("\ndriver {:08x}\n", p.driver_version).as_bytes());
    text.extend_from_slice(format!("cache-format {}\n", hex(&p.pipeline_cache_uuid)).as_bytes());
    text.extend_from_slice(format!("scaled {}\n", if scaled { "yes" } else { "no" }).as_bytes());
    // A file another of the same name and size replaced has another time.
    for file in game_files(title, game, custom_maps, mods) {
        let Ok(metadata) = fs::metadata(&file) else { continue };
        if !metadata.is_file() {
            continue;
        }
        text.extend_from_slice(b"file ");
        // A mod's or a package's by its folder too, mods/<name>/ or dlc/<name>/: it may
        // carry a file of the game's name.
        if file.parent() != Some(game)
            && let Some(parent) = file.parent()
            && let (Some(kind), Some(folder)) = (parent.parent().and_then(Path::file_name), parent.file_name())
        {
            text.extend_from_slice(&utf8(Path::new(kind)));
            text.push(b'/');
            text.extend_from_slice(&utf8(Path::new(folder)));
            text.push(b'/');
        }
        text.extend_from_slice(&utf8(Path::new(file.file_name().unwrap_or_default())));
        text.extend_from_slice(format!(" {} {}\n", metadata.len(), written(&metadata)).as_bytes());
    }
    text
}

#[derive(Default)]
pub struct Marker {
    pub found: bool,
    pub fingerprint: Vec<u8>,
    /// The device-id line's device_id: which device it was made on.
    pub device: Vec<u8>,
    /// How many the pass compiled: none on a device without pipeline libraries.
    pub shaders: u32,
    /// Of a few of them, how many the driver found again in the cache's file once it was
    /// written, and how many were looked up: 0 of 0 where the driver does not say.
    pub found_again: (u32, u32),
}

// strtoul's number, as the C library reads it (unsigned long: 32 bits on Windows).
fn strtoul(text: &[u8]) -> u32 {
    unsafe extern "C" {
        fn strtoul(text: *const std::ffi::c_char, end: *mut *mut std::ffi::c_char, base: i32) -> std::ffi::c_ulong;
    }
    let end = text.iter().position(|&byte| byte == 0).unwrap_or(text.len());
    let text = CString::new(&text[..end]).unwrap_or_default();
    // SAFETY: a C string.
    unsafe { strtoul(text.as_ptr(), std::ptr::null_mut(), 10) as u32 }
}

pub fn read_marker(title: Title, scaled: bool) -> Marker {
    let mut marker = Marker::default();
    let Ok(data) = fs::read(marker_file(title, scaled)) else { return marker };
    for line in lines(&data) {
        if let Some(count) = line.strip_prefix(b"shaders ") {
            // "<n>", then " found-again <n> of <n>" where the driver said.
            let words: Vec<&[u8]> = count.split(|&byte| byte == b' ').collect();
            marker.shaders = strtoul(words[0]);
            if let [_, b"found-again", found, b"of", tried] = words[..] {
                marker.found_again = (strtoul(found), strtoul(tried));
            }
            marker.found = true; // the last line: a marker without it is not whole
            break;
        }
        if let Some(device) = line.strip_prefix(b"device-id ") {
            marker.device = device.to_vec();
        }
        marker.fingerprint.extend_from_slice(line);
        marker.fingerprint.push(b'\n');
    }
    marker
}

/// The device the last pass was for, either game's at either scale: the newest marker's.
pub fn last_device() -> Vec<u8> {
    let newest = Title::BOTH
        .into_iter()
        .flat_map(|title| [(title, false), (title, true)])
        .filter_map(|(title, scaled)| {
            let written = fs::metadata(marker_file(title, scaled)).and_then(|metadata| metadata.modified()).ok()?;
            Some((written, title, scaled))
        })
        .max_by_key(|&(written, ..)| written);
    newest.map_or_else(Vec::new, |(_, title, scaled)| read_marker(title, scaled).device)
}

/// Whether `title`'s cache for `scaled` is there and its marker says it was made for exactly
/// `fingerprint`; if not, in `why`, what changed, in a player's words.
pub fn compiled(title: Title, fingerprint: &[u8], scaled: bool, why: Option<&mut &'static str>) -> bool {
    let say = |text: &'static str| {
        if let Some(why) = why {
            *why = text;
        }
        false
    };
    let marker = read_marker(title, scaled);
    if !marker.found {
        if read_marker(title, !scaled).found {
            return say("The resolution has changed, and the shaders are made for it.");
        }
        return say("The game's shaders have not been compiled for this computer yet.");
    }
    // A device that compiles shaders only with a draw's state had none compiled.
    if marker.shaders != 0 && !fs::metadata(cache_file(title, scaled)).is_ok_and(|cache| cache.is_file() && cache.len() != 0) {
        return say("The compiled shaders are missing.");
    }
    if marker.fingerprint == fingerprint {
        return true;
    }
    // The first fact that differs.
    let (was, is) = (lines(&marker.fingerprint), lines(fingerprint));
    for i in 0..was.len().max(is.len()) {
        let a: &[u8] = was.get(i).copied().unwrap_or_default();
        let b: &[u8] = is.get(i).copied().unwrap_or_default();
        if a == b {
            continue;
        }
        return match key(if a.is_empty() { b } else { a }) {
            b"build" => say("This version of the game draws with other shaders than the last one."),
            b"device-id" | b"device" => say("The game now draws on another graphics card."),
            b"driver" | b"cache-format" => say("The graphics driver has changed."),
            b"scaled" => say("The resolution has changed, and the shaders are made for it."),
            _ => say("The game's files have changed."),
        };
    }
    say("The compiled shaders are for something else.")
}

/// The pass's last step, once the cache is in place. Its first is write_unfinished: a pass
/// that does not finish leaves no whole marker behind it.
pub fn write_marker(
    title: Title,
    fingerprint: &[u8],
    scaled: bool,
    shaders: u32,
    found_again: (u32, u32),
) -> Result<(), Vec<u8>> {
    let mut text = fingerprint.to_vec();
    text.extend_from_slice(format!("shaders {shaders}").as_bytes());
    if found_again.1 != 0 {
        text.extend_from_slice(format!(" found-again {} of {}", found_again.0, found_again.1).as_bytes());
    }
    text.push(b'\n');
    put_marker(title, scaled, &text)
}

/// The pass's first step: what it compiles for, without the last line that makes a marker
/// whole. No game takes it for a pass done (read_marker), and the next pass reads from it
/// what the cache beside it was being filled for, to go on from one stopped part way.
pub fn write_unfinished(title: Title, fingerprint: &[u8], scaled: bool) -> Result<(), Vec<u8>> {
    put_marker(title, scaled, fingerprint)
}

fn put_marker(title: Title, scaled: bool, text: &[u8]) -> Result<(), Vec<u8>> {
    let partial = format!("{}.partial", marker_file(title, scaled));
    if fs::write(&partial, text).is_err() {
        return Err(b"the list of compiled shaders could not be written".to_vec());
    }
    let from = CString::new(partial).unwrap();
    let to = CString::new(marker_file(title, scaled)).unwrap();
    files::rename_file(&from, &to).map_err(|message| {
        let mut error = b"the list of compiled shaders could not be put in place: ".to_vec();
        error.extend_from_slice(&message);
        error
    })
}

/// std::filesystem::remove: the file, or an empty folder of its name.
pub fn remove_marker(title: Title, scaled: bool) {
    files::remove_file(&CString::new(marker_file(title, scaled)).unwrap());
}

// The fingerprint's lines but those whose key is in `left_out`.
fn lines_but(text: &[u8], left_out: &[&[u8]]) -> Vec<u8> {
    let mut kept = Vec::new();
    for line in lines(text) {
        if !left_out.contains(&key(line)) {
            kept.extend_from_slice(line);
            kept.push(b'\n');
        }
    }
    kept
}

/// The lines of two fingerprints that say what the code was compiled for and on -- all
/// but the game's files -- are the same: a cache made for one holds shaders the other
/// can use.
pub fn same_target(a: &[u8], b: &[u8]) -> bool {
    lines_but(a, &[b"file"]) == lines_but(b, &[b"file"])
}

/// As same_target, the scale aside: the same code on the same device and driver, so that a
/// cache made for one scale is still worth keeping beside the other's.
pub fn same_device(a: &[u8], b: &[u8]) -> bool {
    lines_but(a, &[b"file", b"scaled"]) == lines_but(b, &[b"file", b"scaled"])
}
