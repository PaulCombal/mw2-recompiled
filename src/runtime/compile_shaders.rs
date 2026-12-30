// Every shader one of the two games can draw with, compiled before it first runs.
//
// On the console a shader is ready the moment the title loads it. Here each has to be
// translated and compiled for the host's GPU, and one the game meets first in play is
// compiled there and then -- on a cold driver cache, tens of milliseconds of a frame
// each, hundreds in a level. The shaders are all in the game's files, so this pass
// reads them out (the mw2-zone crate, zone/), builds each the way the game would (the
// shaders crate, shaders/src/shader_build.rs) into the pipeline cache the game starts
// with, and the game finds every one there.
//
// The launcher starts this program for it (--compile-shaders) and nothing else: no
// window, no guest memory, nothing of the title. The launcher does not compile them
// itself: AMD's Windows driver looks a compiled shader up by the name of the program
// asking too, so what one program compiles, another does not find. Each game has its cache
// and its marker, and compiles the shaders of the files it loads. Where the driver does
// find another program's, the second game's pass starts from the first's cache: tried on a
// few shaders, not told from the driver's name.
//
// It is not optional: the launcher starts it after an install and whenever the marker it
// leaves (shaders/src/marker.rs) no longer fits -- another version, driver, graphics
// card, resolution or game file -- before it starts the game, and a game started on its
// own starts the launcher for it. How it goes, and what it came to, is written to the
// standard output, and the standard input closing means stop (shaders/src/pass.rs).

use crate::env;
use crate::runtime::install::{self, GAME_FOLDER};
use crate::runtime::{mods, platform, settings};
use ash::vk;
use mw2_shaders::pass::{self, Card, Count, Pass, Progress};
use mw2_shaders::shader_build::Title;
use mw2_shaders::{files, marker, pipeline, shader_build};
use mw2_zone as zone;
use mw2_zone::vertex_binding::BindTables;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// This game, whose cache and marker are its own.
pub const TITLE: Title = if cfg!(mw2_title_mp) { Title::Multiplayer } else { Title::Campaign };

/// Whether the command line asks for the pass.
pub fn asked(arguments: &[&CStr]) -> bool {
    arguments.get(1).is_some_and(|first| first.to_bytes() == pass::ARGUMENT.as_bytes())
}

/// The pass, and the exit code: 0 once its result is written, whatever that is. Before
/// platform::initialise, which on Windows would turn the standard output to the
/// launcher's console.
pub fn run(arguments: &[&CStr]) -> i32 {
    mw2_shaders::set_log(crate::log::write_bytes);
    // What a player's start reads: the folder of the executable, and its .env.
    install::enter_executable_folder();
    settings::load(Path::new(".env"));

    let mut request = Request {
        title: TITLE,
        device: Vec::new(),
        always: false,
        scale: asked_scale(c"MW2_SCALE"),
        shadow_scale: asked_scale(c"MW2_SHADOW_SCALE"),
        custom_maps: env::flag(c"MW2_CUSTOM_MAPS"),
        mods: mods::shader_folders(Path::new(GAME_FOLDER)),
        stack: platform::default_thread_stack(),
    };
    let mut rest = arguments[2..].iter().map(|argument| argument.to_bytes());
    while let Some(argument) = rest.next() {
        if argument == pass::ALWAYS.as_bytes() {
            request.always = true;
        } else if argument == pass::DEVICE.as_bytes() {
            request.device = rest.next().unwrap_or_default().to_vec();
        }
    }

    let progress = Arc::new(Progress::default());
    // Never joined: it waits on the launcher for as long as the program runs.
    let stop = progress.clone();
    let listening = thread::Builder::new().spawn(move || {
        let mut byte = [0u8];
        while io::stdin().read(&mut byte).is_ok_and(|read| read != 0) {}
        stop.cancel.store(true, Ordering::SeqCst);
    });
    if listening.is_err() {
        return 1;
    }

    let done = AtomicBool::new(false);
    let mut out = io::stdout();
    thread::scope(|scope| {
        let working = thread::Builder::new().stack_size(request.stack).spawn_scoped(scope, || {
            let result = compile(&request, &progress);
            done.store(true, Ordering::SeqCst);
            result
        });
        let Ok(working) = working else { return 1 };
        let mut written = pass::Written::default();
        while !done.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(20));
            if pass::write_progress(&mut out, &progress, &mut written).is_err() {
                // The launcher is gone.
                progress.cancel.store(true, Ordering::SeqCst);
            }
        }
        // A panic aborts the program (panic = "abort"): the pass always returns.
        let result = working.join().unwrap_or_else(|_| unreachable!());
        i32::from(pass::write_pass(&mut out, &result).is_err())
    })
}

// As the renderer reads it; what the device allows is applied to it there and in the pass.
fn asked_scale(name: &CStr) -> u32 {
    env::number(name, 1).clamp(1, 4) as u32
}

// ---- the pass -----------------------------------------------------------------------

// What to compile, and as what: the switches the game draws by.
struct Request {
    // The game this program is.
    title: Title,
    // The device_id the game draws on when it named one; empty, the one the last pass was
    // for, if the machine still has it, else the one the game's window would pick.
    device: Vec<u8>,
    // Compiled again even when the marker fits.
    always: bool,
    // MW2_SCALE and MW2_SHADOW_SCALE, as asked for.
    scale: u32,
    shadow_scale: u32,
    custom_maps: bool,
    // The folders of the mods this game loads (marker::mod_folders).
    mods: Vec<PathBuf>,
    // The stack of the threads it works on, which the translator runs on.
    stack: usize,
}

// The pass's handle on the progress.
#[derive(Clone, Copy)]
struct Shown<'a>(&'a Progress);

impl<'a> Shown<'a> {
    fn cancelled(self) -> bool {
        self.0.cancel.load(Ordering::SeqCst)
    }
    fn cancel(self) {
        self.0.cancel.store(true, Ordering::SeqCst);
    }
    fn counter(self, which: Count) -> &'a AtomicU32 {
        self.0.counter(which)
    }
    fn set(self, which: Count, value: u32) {
        self.counter(which).store(value, Ordering::SeqCst);
    }
    fn add(self, which: Count) {
        self.counter(which).fetch_add(1, Ordering::SeqCst);
    }
}

// Brings the game's compiled shaders up to date: checks the marker and, unless it fits
// (or `always`), reads game/ and builds every shader the game can draw with, on every
// core. Blocks until done. Run from the folder the game is in.
fn compile(request: &Request, progress: &Progress) -> Pass {
    match build_all(request, Shown(progress)) {
        Ok(pass) => pass,
        // The threads it works on could not be started.
        Err(what) => Pass { error: what, ..Pass::default() },
    }
}

// Whether the game draws anything larger than the title's sizes on this device, which
// is what its shaders depend on.
fn scaled(request: &Request, instance: &ash::Instance, physical: vk::PhysicalDevice) -> bool {
    // SAFETY: a physical device of `instance`.
    unsafe {
        let scale = shader_build::scale(instance, physical, request.scale);
        shader_build::shadow_scale(instance, physical, request.shadow_scale, scale) > 1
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

fn name(path: &Path) -> Vec<u8> {
    utf8(Path::new(path.file_name().unwrap_or_default()))
}

// The device to compile for, and the marker a pass on it would leave now: from an
// instance of its own, without bringing a device up.
struct Target {
    device: Vec<u8>,
    card: Card,
    fingerprint: Vec<u8>,
    /// Which of the two caches and markers: shader_build::cache_file's.
    scaled: bool,
}

fn find_target(request: &Request, error: &mut Vec<u8>) -> Option<Target> {
    let asked = request.device.as_slice();
    let app = vk::ApplicationInfo {
        p_application_name: c"mw2recomp".as_ptr(),
        api_version: vk::API_VERSION_1_2,
        ..Default::default()
    };
    let info = vk::InstanceCreateInfo { p_application_info: &app, ..Default::default() };
    let mut handle = vk::Instance::null();
    // SAFETY: the infos on this stack.
    let made = unsafe { (pipeline::entry().fp_v1_0().create_instance)(&info, std::ptr::null(), &mut handle) };
    if made != vk::Result::SUCCESS {
        *error = b"Vulkan is not available on this computer".to_vec();
        return None;
    }
    // SAFETY: the instance just made, destroyed below.
    let instance = unsafe { pipeline::instance_table(handle) };
    // The device the game named; else the one the last pass was for, which a game
    // drawing elsewhere than the window's own choice named then.
    let id = if asked.is_empty() { marker::last_device() } else { asked.to_vec() };
    // SAFETY: the live instance.
    let mut physical = if id.is_empty() { None } else { unsafe { pipeline::choose_device(&instance, &id, None) } };
    if physical.is_none() && !asked.is_empty() {
        *error = b"the graphics card the game draws on is not there any more".to_vec();
    }
    if physical.is_none() && asked.is_empty() {
        physical = unsafe { pipeline::choose_device(&instance, b"", None) };
    }
    let target = match physical {
        Some(physical) => {
            let scaled = scaled(request, &instance, physical);
            Some(Target {
                // SAFETY: a physical device of the live instance.
                device: unsafe { pipeline::device_id(&instance, physical) }.into_bytes(),
                card: unsafe { card(&instance, physical) },
                fingerprint: unsafe {
                    marker::fingerprint(
                        request.title,
                        &instance,
                        physical,
                        scaled,
                        Path::new(GAME_FOLDER),
                        request.custom_maps,
                        &request.mods,
                    )
                },
                scaled,
            })
        }
        None => {
            if error.is_empty() {
                *error = b"no graphics card here can draw the game".to_vec();
            }
            None
        }
    };
    // SAFETY: nothing made from it is alive.
    unsafe { (instance.fp_v1_0().destroy_instance)(handle, std::ptr::null()) };
    target
}

// The device's name, PCI ids and driver.
//
// # Safety
// A physical device of `instance`.
unsafe fn card(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Card {
    let mut properties = vk::PhysicalDeviceProperties::default();
    // SAFETY: the caller's.
    unsafe { (instance.fp_v1_0().get_physical_device_properties)(physical, &mut properties) };
    let mut driver = vk::PhysicalDeviceDriverProperties::default();
    if properties.api_version >= vk::API_VERSION_1_2 {
        let mut more = vk::PhysicalDeviceProperties2 { p_next: (&raw mut driver).cast(), ..Default::default() };
        // SAFETY: the caller's; a chain on this stack.
        unsafe { (instance.fp_v1_1().get_physical_device_properties2)(physical, &mut more) };
    }
    Card {
        // SAFETY: Vulkan ends the name with a 0 within the array.
        name: unsafe { CStr::from_ptr(properties.device_name.as_ptr()) }.to_bytes().to_vec(),
        vendor: properties.vendor_id,
        pci: properties.device_id,
        driver: driver.driver_id,
    }
}

// A shader of the game, by what it is.
struct Shader {
    pixel: bool,
    code: Vec<u32>,
}

type Shaders = BTreeMap<(bool, u64), Shader>;
// try_emplace: the first of a name stays.
fn keep(all: &mut Shaders, found: Vec<zone::shaders::Shader>) {
    for shader in found {
        all.entry((shader.pixel, shader.hash)).or_insert(Shader { pixel: shader.pixel, code: shader.code });
    }
}

// An executable's shaders and the tables it binds vertex shaders with.
fn executable_shaders(path: &Path, multiplayer: bool) -> zone::Result<(Vec<zone::shaders::Shader>, BindTables)> {
    let name = zone::fastfile::name(path);
    let xex = fs::read(path).map_err(|_| zone::Error::new(format!("cannot open {name}")))?;
    let image = mw2_install::xex::image(&xex).map_err(|error| zone::Error::new(format!("{name}: {error}")))?;
    let tables = BindTables::read(&image, multiplayer)?;
    Ok((zone::shaders::executable_shaders(&image, multiplayer, &tables)?, tables))
}

fn fastfile_shaders(path: &Path, tables: &BindTables) -> zone::Result<Vec<zone::shaders::Shader>> {
    let file = zone::fastfile::read(path)?;
    Ok(zone::shaders::shaders(&file.zone, file.languages, tables)?.0)
}

// `work` on `count` threads with a stack of `stack` bytes, until each
// returns; why, when one could not be started, the pass then stopped (`progress`
// cancelled) so the ones that were started end at their next shader or file.
fn on_threads<F: Fn() + Sync>(
    count: u32,
    stack: usize,
    progress: Shown<'_>,
    work: &F,
) -> std::result::Result<(), Vec<u8>> {
    std::thread::scope(|scope| {
        let mut failed = Ok(());
        for _ in 0..count {
            if let Err(error) = std::thread::Builder::new().stack_size(stack).spawn_scoped(scope, work) {
                failed = Err(error.to_string().into_bytes());
                progress.cancel();
                break;
            }
        }
        failed
    })
}

// Shuts the device down on every return past its initialise, as the C++ pass's Down.
struct Down {
    on: bool,
}
impl Drop for Down {
    fn drop(&mut self) {
        if self.on {
            // SAFETY: nothing made with the device is alive past the pass.
            unsafe { pipeline::shutdown() };
        }
    }
}

// How many of the shaders are looked up to learn whether the driver finds what a cache's
// file holds.
const LOOKED_UP: usize = 64;

// LOOKED_UP of `work`, spread over it, built with the cache as it is: how many the driver
// found in it, of how many it says so for.
fn look_up(
    work: &[&Shader],
    scaled: bool,
    depth: vk::Format,
    threads: (u32, usize),
    progress: Shown<'_>,
) -> std::result::Result<(u32, u32), Vec<u8>> {
    let count = work.len().min(LOOKED_UP);
    let next = AtomicUsize::new(0);
    let (found, known) = (AtomicU32::new(0), AtomicU32::new(0));
    on_threads(threads.0, threads.1, progress, &|| {
        while !progress.cancelled() {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= count {
                break;
            }
            let shader = work[i * work.len() / count];
            let mut built = shader_build::build(shader.pixel, &shader.code, scaled, depth);
            if built.library != vk::Pipeline::null() && built.from_cache >= 0 {
                known.fetch_add(1, Ordering::SeqCst);
                found.fetch_add(u32::from(built.from_cache == 1), Ordering::SeqCst);
            }
            // SAFETY: nothing is being made from them.
            unsafe { shader_build::destroy(&mut built) };
        }
    })?;
    Ok((found.into_inner(), known.into_inner()))
}

fn build_all(request: &Request, progress: Shown<'_>) -> std::result::Result<Pass, Vec<u8>> {
    let mut result = Pass::default();
    let mut error = Vec::new();
    let Some(target) = find_target(request, &mut error) else {
        result.error = error;
        return Ok(result);
    };
    result.device_id = target.device.clone();
    result.card = target.card.clone();
    let mut why: &'static str = "";
    let (title, scaled) = (request.title, target.scaled);
    let cache_file = shader_build::cache_file(title, scaled);
    if marker::compiled(title, &target.fingerprint, scaled, Some(&mut why)) && !request.always {
        result.ok = true;
        result.current = true;
        let marker = marker::read_marker(title, scaled);
        result.shaders = marker.shaders;
        result.found_again = marker.found_again;
        result.no_libraries = result.shaders == 0;
        result.device = target.card.name.clone();
        return Ok(result);
    }
    result.why = why.as_bytes().to_vec();
    if request.always {
        result.why = b"Asked for.".to_vec();
    }
    progress.0.set_checked(&result.why);

    // A pass that does not finish leaves no whole marker. The cache of the last one, done
    // or stopped part way, stays for this one to start from, when it was for the same code
    // on the same device and driver at the same scale: only the shaders it lacks are
    // compiled then. Anything else in it is of no use, and would only grow the file.
    let before = marker::read_marker(title, scaled);
    let kept = !before.fingerprint.is_empty() && marker::same_target(&before.fingerprint, &target.fingerprint);
    if !kept {
        // The marker first: a cache is never beside a marker for something else.
        marker::remove_marker(title, scaled);
        // std::filesystem::remove, its error ignored.
        files::remove_file(&CString::new(cache_file).unwrap());
    }
    // (Not written, the next pass starts from an empty cache.)
    let _ = fs::create_dir_all(shader_build::CACHE_FOLDER);
    let _ = marker::write_unfinished(title, &target.fingerprint, scaled);
    // The other scale's stays for a player who goes back to it, while it is for the same
    // code, device and driver; else it is only room taken.
    let other = marker::read_marker(title, !scaled);
    if !other.found || !marker::same_device(&other.fingerprint, &target.fingerprint) {
        marker::remove_marker(title, !scaled);
        files::remove_file(&CString::new(shader_build::cache_file(title, !scaled)).unwrap());
    }
    shader_build::remove_former_caches();
    // With none of its own to start from, the pass tries the other game's, made for the
    // same: about half of either's shaders are the other's too. A driver may not find in
    // it what another program compiled, which is looked at below, once there are shaders
    // to look up.
    let theirs = marker::read_marker(title.other(), scaled);
    let borrowed = !kept && theirs.shaders != 0 && marker::same_target(&theirs.fingerprint, &target.fingerprint);

    let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let cancelled = |result: &mut Pass| {
        if !progress.cancelled() {
            return false;
        }
        result.cancelled = true;
        result.error = b"The shaders were not compiled: stopped.".to_vec();
        true
    };

    // ---- the device the game draws on, with its pipeline cache -------------------
    // First, so a device that cannot compile a shader on its own is known before the
    // game's files are read for nothing.
    if let Some(folder) = Path::new(cache_file).parent() {
        let _ = fs::create_dir_all(folder);
    }
    pipeline::ignore_cache_switch();
    let from = if borrowed { shader_build::cache_file(title.other(), scaled) } else { cache_file };
    pipeline::set_cache_path(Some(from.as_bytes()));
    pipeline::set_device(&target.device);
    // SAFETY: a headless device of its own.
    let started = unsafe { pipeline::initialise(None) };
    // Read from there; written here.
    pipeline::set_cache_path(Some(cache_file.as_bytes()));
    if !started {
        result.error = b"The graphics card could not be started to compile the shaders on.".to_vec();
        return Ok(result);
    }
    result.device = pipeline::device_name().into_bytes();
    let physical = pipeline::physical_device();
    if !pipeline::pipeline_libraries() {
        // Without pipeline libraries a shader is compiled only as part of a whole
        // pipeline, which needs the state of a draw to make: the game compiles them as
        // it meets them, and there is nothing to do here.
        // SAFETY: nothing is made with the device yet.
        unsafe { pipeline::shutdown() };
        result.no_libraries = true;
        if let Err(message) = marker::write_marker(title, &target.fingerprint, scaled, 0, (0, 0)) {
            result.error = message;
            return Ok(result);
        }
        result.ok = true;
        return Ok(result);
    }
    // From here every return leaves the device to the next pass's initialise.
    let mut down = Down { on: true };

    // ---- every shader the game can draw with, once ---------------------------------
    // A level's zone is up to 160 MB once inflated, so only a few are read at a time.
    let read_from = Instant::now();
    let files: Vec<PathBuf> = marker::game_files(title, Path::new(GAME_FOLDER), request.custom_maps, &request.mods)
        .into_iter()
        .filter(|file| file.extension().is_some_and(|extension| extension == "ff"))
        .collect();
    progress.set(Count::Files, files.len() as u32 + 1);
    let mut all = Shaders::new();
    // The executable: the shaders it carries, and the tables vertex shaders are bound with.
    let tables = match executable_shaders(
        &Path::new(GAME_FOLDER).join(marker::executable(title)),
        title == Title::Multiplayer,
    ) {
        Ok((found, tables)) => {
            keep(&mut all, found);
            tables
        }
        Err(message) => {
            result.error = message.0.into_bytes();
            return Ok(result);
        }
    };
    progress.add(Count::FilesRead);
    let failure: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    {
        let next = AtomicUsize::new(0);
        let shared = Mutex::new(&mut all);
        on_threads(cores.min(4), request.stack, progress, &|| {
            while !progress.cancelled() {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= files.len() {
                    break;
                }
                match fastfile_shaders(&files[i], &tables) {
                    Ok(found) => keep(&mut shared.lock().unwrap(), found),
                    Err(message) => {
                        // A file of the game the pass cannot read is one whose shaders it
                        // cannot compile: the pass fails, naming it.
                        let _guard = shared.lock().unwrap();
                        let mut failure = failure.lock().unwrap();
                        if failure.is_empty() {
                            *failure = name(&files[i]);
                            failure.extend_from_slice(b": ");
                            failure.extend_from_slice(message.0.as_bytes());
                        }
                        progress.cancel();
                    }
                }
                progress.add(Count::FilesRead);
            }
        })?;
    }
    result.read_seconds = read_from.elapsed().as_secs_f64();
    let failure = failure.into_inner().unwrap();
    if !failure.is_empty() {
        result.error = b"A file of the game could not be read, so its shaders cannot be compiled: ".to_vec();
        result.error.extend_from_slice(&failure);
        return Ok(result);
    }
    if cancelled(&mut result) {
        return Ok(result);
    }
    result.shaders = all.len() as u32;
    progress.set(Count::Shaders, result.shaders);

    // SAFETY: the instance and physical device of the live pipeline.
    let instance = unsafe { pipeline::instance_table(pipeline::instance()) };
    let depth = unsafe { shader_build::depth_format(&instance, physical) };

    // ---- each built as the game builds it, on every core -------------------------
    let compile_from = Instant::now();
    let work: Vec<&Shader> = all.values().collect();
    let threads = (cores, request.stack);
    if borrowed {
        // Kept from a quarter found: the two games share 86% of the multiplayer's shaders
        // and 49% of the campaign's, and a driver that finds none still finds the few that
        // compile to the same as one just compiled.
        let (found, known) = look_up(&work, scaled, depth, threads, progress)?;
        if known == 0 || found * 4 < known {
            // Its own file, which is not there: an empty cache.
            pipeline::reopen_cache();
        }
    }
    let next = AtomicUsize::new(0);
    let (untranslated, refused, from_cache) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let reasons: Mutex<BTreeMap<Vec<u8>, u32>> = Mutex::new(BTreeMap::new());
    on_threads(cores, request.stack, progress, &|| {
        while !progress.cancelled() {
            let i = next.fetch_add(1, Ordering::SeqCst);
            if i >= work.len() {
                break;
            }
            let shader = work[i];
            let mut built = shader_build::build(shader.pixel, &shader.code, scaled, depth);
            if !built.translation.ok {
                untranslated.fetch_add(1, Ordering::SeqCst);
                *reasons.lock().unwrap().entry(built.translation.error.as_bytes().to_vec()).or_insert(0) += 1;
            } else if built.module == vk::ShaderModule::null() || built.library == vk::Pipeline::null() {
                refused.fetch_add(1, Ordering::SeqCst);
            } else if built.from_cache == 1 {
                from_cache.fetch_add(1, Ordering::SeqCst);
            }
            // SAFETY: nothing is being made from them.
            unsafe { shader_build::destroy(&mut built) };
            progress.add(Count::Compiled);
        }
    })?;
    result.compile_seconds = compile_from.elapsed().as_secs_f64();
    result.untranslated = untranslated.into_inner();
    result.refused = refused.into_inner();
    result.from_cache = from_cache.into_inner();
    result.reasons = reasons.into_inner().unwrap();

    if cancelled(&mut result) {
        return Ok(result);
    }
    // Written, then read back as the game will, and a few looked up in it: a driver that
    // does not find them compiles them again in play, which the marker then says to the
    // game's log and to a bug report.
    pipeline::save_and_reopen_cache();
    result.found_again = look_up(&work, scaled, depth, threads, progress)?;
    // The file is written.
    pipeline::set_cache_path(None);
    down.on = false;
    // SAFETY: every shader built is destroyed.
    unsafe { pipeline::shutdown() };
    if cancelled(&mut result) {
        return Ok(result);
    }
    // std::filesystem::file_size: a regular file's size, else an error, and -1.
    match fs::metadata(cache_file) {
        Ok(metadata) if metadata.is_file() => result.cache_bytes = metadata.len(),
        _ => {
            result.cache_bytes = u64::MAX;
            result.error = format!("The compiled shaders could not be written to {cache_file}.").into_bytes();
            return Ok(result);
        }
    }
    if let Err(message) = marker::write_marker(title, &target.fingerprint, scaled, result.shaders, result.found_again) {
        result.error = message;
        return Ok(result);
    }
    result.ok = true;
    Ok(result)
}
