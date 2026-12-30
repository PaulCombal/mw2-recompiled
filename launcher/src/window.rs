// The launcher's window: its screens -- the main one, the profile, graphics, network,
// maps and bug report screens, and the questions a start asks -- what each entry does,
// and the jobs it runs on a thread of their own (the install, the self-update, a map's
// conversion, the compiled shaders brought up to date). Each frame it describes the
// screen (ui::Frame), which ui.rs draws, and reads the keyboard, a controller and the
// mouse as Dear ImGui read them (input.rs).
#![allow(unsafe_code)]

use crate::boundary::{path_of, utf8};
use crate::catalogue;
use crate::draw::{DrawList, Texture, point};
use crate::dlc;
use crate::driver;
use crate::input::{Input, Key};
use crate::maps::{self, Map};
use crate::microphone::{self, Meter};
use crate::mods;
use crate::play::{CAMPAIGN, LAUNCHER, MULTIPLAYER};
use crate::precompile::{self, Pass};
use crate::preview::Preview;
use crate::profile::{self, Player};
use crate::setup::{self, Outcome, Progress, State};
use crate::single;
use crate::sound::{self, Clip};
use crate::ui::{self, Card, Emblem, Frame, Pointer};
use crate::update;
use crate::{play, present, report, settings};
use mw2_launcher::{Check, Release};
use mw2_shaders::shader_build::Title;
use sdl3_sys::everything as sdl;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

// The window's icon, a BMP (assets/icons/, tools/icons.py).
const ICON: &[u8] = include_bytes!("../../assets/icons/launcher.bmp");

// Text of any of the kinds the screens are made of, one after the other, as bytes.
macro_rules! cat {
    ($($part:expr),* $(,)?) => {{
        let mut text: Vec<u8> = Vec::new();
        $(text.extend_from_slice(AsRef::<[u8]>::as_ref(&$part));)*
        text
    }};
}

fn number(n: impl std::fmt::Display) -> String {
    n.to_string()
}

/// What an entry does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    None,
    PlayCampaign,
    PlayMultiplayer,
    Install,
    ChooseUpdate,
    Cancel,
    Quit,
    // The profile screen and what it does.
    Profile,
    Back,
    NextPlayer,
    Rename,
    PlayAs,
    Rank,
    Prestige,
    UnlockEverything,
    UnlockMissions,
    AllStars,
    CheckUpdate,
    InstallUpdate,
    // The graphics screen, and the next of what each of its entries sets.
    Graphics,
    Fullscreen,
    AspectRatio,
    Resolution,
    Stretch,
    Antialiasing,
    Anisotropy,
    Shadows,
    FpsLimit,
    Fov,
    // and the audio's: voice chat, and the microphone it records.
    NextVoice,
    NextMicrophone,
    // The network screen: which service, and the server's address and password, typed.
    Network,
    NextNetwork,
    ServerAddress,
    ServerPassword,
    // The maps screen; CUSTOM MAPS turned on asks first, on a screen of its own.
    Maps,
    CustomMaps,
    CustomMapsOn,
    CustomMapsCancel,
    PcGame,
    // and its maps: one shown at a time, put in or out of the game, removed after a question.
    AddMap,
    NextMap,
    MapInGame,
    RemoveMap,
    RemoveMapYes,
    RemoveMapNo,
    // The map packs screen: each pack, added from its file or removed after a question.
    MapPacks,
    MapPack1,
    MapPack2,
    AddMapPack,
    RemoveMapPackYes,
    RemoveMapPackNo,
    // The mods screen: one added from a zip file or a URL, past a warning the first time a
    // run adds one; one shown at a time, turned on or off, removed after a question; and
    // the curated ones, browsed one at a time and installed.
    Mods,
    BrowseMods,
    BrowseBack,
    NextListed,
    InstallListed,
    AddModFile,
    AddModUrl,
    ModsWarningOn,
    ModsWarningCancel,
    NextMod,
    ModOn,
    RemoveMod,
    RemoveModYes,
    RemoveModNo,
    // The bug report screen: a run of either game with its log kept.
    Report,
    ReportCampaign,
    ReportMultiplayer,
    // The question a start asks when a recorded run was never reported.
    SendPending,
    DiscardPending,
    // The question a start asks when the graphics card cannot compile shaders ahead.
    PlayAnyway,
    DriverBack,
    DriverPage,
    // The quick setup after the first install: the picture, then the network and voice chat.
    SetupNext,
    SetupSkip,
    SetupBack,
    SetupDone,
}

// The second step of the quick setup's DONE: after NETWORK and VOICE CHAT.
const SETUP_DONE: i32 = 2;

// More than any screen has, so that a screen's list never moves while it is filled.
const MOST_ENTRIES: usize = 32;

#[derive(Clone)]
struct Entry {
    shown: ui::Entry,
    action: Action,
    heading: Vec<u8>, // the pane, while the entry is the chosen one
    text: Vec<u8>,
    picture: Vec<u8>, // and a picture above its text, a .bmp (UTF-8)
}

impl Entry {
    fn new(action: Action, label: impl Into<Vec<u8>>, heading: impl Into<Vec<u8>>, text: impl Into<Vec<u8>>) -> Entry {
        Entry { shown: ui::Entry::new(label), action, heading: heading.into(), text: text.into(), picture: Vec::new() }
    }
}

// ---- the jobs -------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JobKind {
    Install,
    CheckUpdate,
    InstallUpdate,
    Compile,
    AddMap,
    AddMapPack,
    AddMod,
    BrowseMods,
}

// What a job came to.
struct Ended {
    result: Outcome,
    error: Vec<u8>,
    // JobKind::Compile's.
    compiled: Pass,
    // JobKind::CheckUpdate's: the release as the look left it.
    release: Option<Release>,
    // JobKind::AddMod's: the mod added.
    added: Option<mods::Added>,
    // JobKind::BrowseMods's: the mods the list of curated mods names.
    listed: Option<Vec<catalogue::Listed>>,
}

impl Ended {
    fn of(result: Outcome, error: impl Into<Vec<u8>>) -> Ended {
        Ended { result, error: error.into(), compiled: Pass::default(), release: None, added: None, listed: None }
    }
}

// An install running on its own thread, or a look for a newer version of the launcher or
// its installation, a map converted from the PC game, or the shaders brought up to date.
struct Job {
    kind: JobKind,
    progress: Arc<Progress>,
    compile: Arc<precompile::Progress>,
    // JobKind::Compile: which game's shaders it is at, of `titles_for(then)`, and what to
    // do once they are all compiled.
    title: Arc<AtomicUsize>,
    then: Action,
    finished: Arc<AtomicBool>,
    thread: Option<JoinHandle<Ended>>,
}

impl Job {
    fn start(
        kind: JobKind,
        then: Action,
        work: impl FnOnce(&Progress, &precompile::Progress) -> Ended + Send + 'static,
    ) -> Job {
        Job::start_with(kind, then, Arc::default(), work)
    }

    fn start_with(
        kind: JobKind,
        then: Action,
        title: Arc<AtomicUsize>,
        work: impl FnOnce(&Progress, &precompile::Progress) -> Ended + Send + 'static,
    ) -> Job {
        let (progress, compile) = (Arc::new(Progress::default()), Arc::new(precompile::Progress::default()));
        let finished = Arc::new(AtomicBool::new(false));
        let thread = {
            let (progress, compile, finished) = (progress.clone(), compile.clone(), finished.clone());
            crate::spawn::thread(move || {
                let ended = work(&progress, &compile);
                finished.store(true, Ordering::SeqCst);
                ended
            })
        };
        Job { kind, progress, compile, title, then, finished, thread: Some(thread) }
    }

    fn cancel(&self) {
        self.progress.cancel.store(true, Ordering::SeqCst);
        self.compile.cancel.store(true, Ordering::SeqCst);
    }

    fn finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    fn join(&mut self) -> Ended {
        // A panic aborts the launcher (panic = "abort"): a thread always returns.
        self.thread
            .take()
            .map(|thread| thread.join().unwrap_or_else(|_| unreachable!()))
            .unwrap_or_else(|| Ended::of(Outcome::Failed, Vec::new()))
    }
}

impl Drop for Job {
    // Waits for a job that was told to stop.
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn install_job(disc: PathBuf, update: PathBuf) -> Job {
    Job::start(JobKind::Install, Action::None, move |progress, _| {
        let (result, error) = setup::install(&disc, &update, progress);
        Ended::of(result, error)
    })
}

// Whose shaders are compiled before `then`: the game's it starts, or both games', after an
// install. A bug report takes both, its own first: the run it records may go on in the
// other game, from the menus, and that game's start could not have its shaders compiled
// here, with this window waiting for the run to end.
fn titles_for(then: Action) -> &'static [Title] {
    match then {
        Action::PlayCampaign => &[Title::Campaign],
        Action::PlayMultiplayer => &[Title::Multiplayer],
        Action::ReportMultiplayer => &[Title::Multiplayer, Title::Campaign],
        _ => &[Title::Campaign, Title::Multiplayer],
    }
}

// Each game's compile pass, one after the other, until one does not end well: the last
// one's result, `current` when none had anything to compile.
fn compile_titles(titles: &[Title], mut device: Vec<u8>, at: &AtomicUsize, compile: &precompile::Progress) -> Pass {
    let mut current = true;
    let mut last = Pass::default();
    for (i, &title) in titles.iter().enumerate() {
        for count in [&compile.shaders, &compile.compiled, &compile.files, &compile.files_read] {
            count.store(0, Ordering::SeqCst);
        }
        at.store(i, Ordering::SeqCst);
        last = precompile::compile(title, &device, false, compile);
        current &= last.current;
        if !last.ok {
            break;
        }
        // The next one's for the same device.
        device = last.device_id.clone();
    }
    last.current = current;
    last
}

fn compile_job(then: Action, device: Vec<u8>) -> Job {
    let title = Arc::<AtomicUsize>::default();
    let at = title.clone();
    Job::start_with(JobKind::Compile, then, title, move |_, compile| {
        let compiled = compile_titles(titles_for(then), device, &at, compile);
        let result = if compiled.ok {
            Outcome::Done
        } else if compiled.cancelled {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        };
        Ended { result, error: compiled.error.clone(), compiled, release: None, added: None, listed: None }
    })
}

/// `files` added as a map, a map made for the PC game converted first (the PC game's
/// folder looked up before, on the window's thread: the job's thread doesn't touch .env).
fn add_map_job(files: Vec<PathBuf>, cancellable: bool) -> Job {
    let game = maps::pc_game();
    Job::start(JobKind::AddMap, Action::None, move |progress, _| {
        let mut said = Vec::new();
        let result = match maps::add(&files, &mut said, Some(progress), &game) {
            maps::Added::All => Outcome::Done,
            maps::Added::NotAll if cancellable && progress.cancelled() => Outcome::Cancelled,
            _ => Outcome::Failed,
        };
        Ended::of(result, said)
    })
}

// Where ADD DLC is on its screen, after the two packs (map_packs_entries).
const ADD_MAP_PACK: i32 = 2;

/// The map pack in `file`, a package or a zip holding one, installed.
fn add_map_pack_job(file: PathBuf) -> Job {
    Job::start(JobKind::AddMapPack, Action::None, move |progress, _| {
        let added = dlc::add(&file, progress);
        let result = if added.ok {
            Outcome::Done
        } else if progress.cancelled() {
            Outcome::Cancelled
        } else {
            Outcome::Failed
        };
        Ended::of(result, added.said)
    })
}

// Where a mod is added from.
#[derive(Clone)]
enum ModSource {
    File(PathBuf),
    Url(Vec<u8>),
    Listed(Box<catalogue::Listed>),
}

fn add_mod_job(source: ModSource) -> Job {
    Job::start(JobKind::AddMod, Action::None, move |progress, _| {
        let added = match &source {
            ModSource::File(file) => mods::add_file(file, Some(progress)),
            ModSource::Url(url) => mods::add_url(url, Some(progress)),
            ModSource::Listed(listed) => catalogue::install(listed, Some(progress)),
        };
        match added {
            Ok(added) => {
                let said = mods::added_text(&added);
                Ended { added: Some(added), ..Ended::of(Outcome::Done, said) }
            }
            Err(_) if progress.cancelled() => {
                Ended::of(Outcome::Cancelled, &b"Adding the mod was stopped. Nothing was changed."[..])
            }
            Err(why) => Ended::of(Outcome::Failed, why),
        }
    })
}

// The list of curated mods downloaded.
fn browse_job() -> Job {
    Job::start(JobKind::BrowseMods, Action::None, move |progress, _| match catalogue::fetch(Some(progress)) {
        // CANCEL while the download went on, which is let finish: nothing shown.
        _ if progress.cancelled() => Ended::of(Outcome::Cancelled, Vec::new()),
        Ok(listed) => Ended { listed: Some(listed), ..Ended::of(Outcome::Done, Vec::new()) },
        Err(why) => Ended::of(Outcome::Failed, why),
    })
}

/// A mod added from a zip file or a URL, for the terminal mode, and what it came to; the
/// terminal turns a new one on as the screen does.
pub fn run_add_mod(from: &[u8], watch: impl FnMut(JobView)) -> (Outcome, Vec<u8>) {
    let source = if mods::is_url(from) { ModSource::Url(from.to_vec()) } else { ModSource::File(path_of(from)) };
    let mut job = add_mod_job(source);
    let mut watch = watch;
    while !job.finished() {
        std::thread::sleep(Duration::from_millis(250));
        watch(JobView(&job));
    }
    let ended = job.join();
    if let Some(added) = &ended.added {
        mods::settle(added);
    }
    (ended.result, ended.error)
}

pub fn amount(done: u64, total: u64) -> String {
    if total == 0 {
        return String::new();
    }
    format!("{:.1} of {:.1} GB", done as f64 / 1e9, total as f64 / 1e9)
}

// What the terminal mode reads of a job.
pub struct JobView<'a>(&'a Job);

impl JobView<'_> {
    pub fn progress(&self) -> &Progress {
        &self.0.progress
    }
}

/// An install, for the terminal mode, and what it came to.
pub fn run_install(disc: PathBuf, update: PathBuf, watch: impl FnMut(JobView)) -> (Outcome, Vec<u8>) {
    run_job(install_job(disc, update), watch)
}

/// A map added, for the terminal mode, and what it came to.
pub fn run_add_map(files: Vec<PathBuf>, watch: impl FnMut(JobView)) -> (Outcome, Vec<u8>) {
    run_job(add_map_job(files, false), watch)
}

fn run_job(mut job: Job, mut watch: impl FnMut(JobView)) -> (Outcome, Vec<u8>) {
    while !job.finished() {
        std::thread::sleep(Duration::from_millis(250));
        watch(JobView(&job));
    }
    let ended = job.join();
    (ended.result, ended.error)
}

// ---- the file dialog ----------------------------------------------------------------

// The file dialog answers on a thread of its own choosing.
#[derive(Default)]
struct Picked {
    answered: bool,
    failed: bool,
    for_action: Option<Action>,
    path: Vec<u8>,
    paths: Vec<Vec<u8>>, // every file chosen, for a dialog that takes several
}

type Shared = Arc<Mutex<Picked>>;

fn lock(picked: &Shared) -> std::sync::MutexGuard<'_, Picked> {
    picked.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// SDL's answer: the files chosen, none, or null when no dialog could be shown. A folder
// dialog's answer keeps no list of several.
fn take_answer(data: *mut c_void, list: *const *const c_char, several: bool) {
    // SAFETY: the Arc ask() handed over, once per dialog, and SDL's list of C strings
    // ended by a null, alive across the call.
    let picked = unsafe { Arc::from_raw(data.cast::<Mutex<Picked>>()) };
    let mut chosen: Vec<Vec<u8>> = Vec::new();
    if !list.is_null() {
        let mut at = list;
        unsafe {
            while !(*at).is_null() {
                chosen.push(CStr::from_ptr(*at).to_bytes().to_vec());
                at = at.add(1);
            }
        }
    }
    let mut p = lock(&picked);
    p.failed = list.is_null();
    p.path = chosen.first().cloned().unwrap_or_default();
    p.paths = if several { chosen } else { Vec::new() };
    p.answered = true;
}

extern "C" fn answered_files(data: *mut c_void, list: *const *const c_char, _filter: c_int) {
    take_answer(data, list, true);
}

extern "C" fn answered_folder(data: *mut c_void, list: *const *const c_char, _filter: c_int) {
    take_answer(data, list, false);
}

// What a setting with a few values, set with a slider, is: its steps in the slider's
// order, the one kept (the first when it is none of them), and how a step is kept.
struct Steps {
    values: Vec<i32>,
    kept: usize,
    set: fn(i32),
}

fn steps_of(action: Action) -> Option<Steps> {
    let (values, now, set): (Vec<i32>, i32, fn(i32)) = match action {
        Action::Antialiasing => (vec![0, 2, 4, 8], settings::msaa(), settings::set_msaa),
        Action::Anisotropy => (vec![1, 2, 4, 8, 16], settings::anisotropy(), settings::set_anisotropy),
        Action::Shadows => (vec![1, 2, 3, 4], settings::shadow_scale(), settings::set_shadow_scale),
        Action::Resolution => {
            // The rows of the shape kept, smallest first.
            let rows = settings::resolutions(settings::aspect_ratio()).len() as i32;
            ((0..rows).collect(), settings::resolution_row() as i32, |row| {
                settings::set_resolution(settings::aspect_ratio(), row)
            })
        }
        _ => return None,
    };
    let kept = values.iter().position(|&value| value == now).unwrap_or(0);
    Some(Steps { values, kept, set })
}

// A row of RESOLUTION by name, "1920x1200".
fn resolution_name(row: &settings::Resolution) -> String {
    format!("{}x{}", row.width * row.scale as u32, row.height * row.scale as u32)
}

fn ratio_name(ratio: settings::Ratio) -> &'static str {
    match ratio {
        settings::Ratio::Wider => "16:10",
        settings::Ratio::Standard => "4:3",
        settings::Ratio::Wide => "16:9",
        settings::Ratio::Ultrawide => "21:9",
        settings::Ratio::SuperUltrawide => "32:9",
    }
}

// The kept row's shape, its width over its height: a 21:9 row is its own screen's.
fn aspect() -> f32 {
    let (width, height) = settings::kept_frame();
    width as f32 / height as f32
}

fn network_name(network: settings::Network) -> &'static str {
    match network {
        settings::Network::None => "NONE",
        settings::Network::Lan => "LAN",
        settings::Network::Server => "SERVER",
        settings::Network::Steam => "STEAM",
    }
}

const NETWORKS: [settings::Network; 4] =
    [settings::Network::None, settings::Network::Lan, settings::Network::Server, settings::Network::Steam];

// A network's card: what it is, and who it reaches.
fn network_card(network: settings::Network, label: &[u8], chosen: Option<bool>) -> Card {
    let address = settings::server();
    let (emblem, name, title): (Emblem, &[u8], &[u8]) = match network {
        settings::Network::Lan => (Emblem::Lan, b"LAN", b"LOCAL NETWORK"),
        settings::Network::Server => {
            (Emblem::Server, b"SERVER", if address.is_empty() { b"NO ADDRESS SET" } else { &address })
        }
        settings::Network::Steam => (Emblem::Steam, b"STEAM", b"STEAM FRIENDS"),
        settings::Network::None => (Emblem::Computer, b"NO NETWORK", b"THIS COMPUTER ONLY"),
    };
    Card { emblem, name: name.to_vec(), title: title.to_vec(), label: label.to_vec(), chosen }
}

// What the multiplayer can do on a network (src/runtime/online/, docs/multiplayer.md).
// The title's split screen is offline only, and its system link takes one player a copy.
fn network_features(network: settings::Network) -> &'static [&'static str] {
    const SPLIT: &str = "Split screen, up to 4 on this computer";
    const PRIVATE: &str = "Xbox LIVE parties and private matches";
    const FIND: &str = "FIND GAME: Xbox LIVE matchmaking";
    match network {
        settings::Network::None => &[SPLIT, "SYSTEM LINK between copies on this computer"],
        settings::Network::Lan => {
            &[SPLIT, "SYSTEM LINK on the local network", PRIVATE, "Invitations to everyone on the network"]
        }
        settings::Network::Server => {
            &[SPLIT, "SYSTEM LINK with everyone on the server", FIND, PRIVATE, "Invitations to everyone on the server"]
        }
        settings::Network::Steam => {
            &[SPLIT, "SYSTEM LINK with every Steam player", FIND, PRIVATE, "Invitations to your Steam friends"]
        }
    }
}

// How many bytes of whole words, with the space after them, all the names start with;
// 0 for fewer than two names.
fn shared_words(names: &[Vec<u8>]) -> usize {
    let [first, rest @ ..] = names else { return 0 };
    if rest.is_empty() {
        return 0;
    }
    let same = rest.iter().map(|name| first.iter().zip(name).take_while(|(a, b)| a == b).count()).min().unwrap_or(0);
    first[..same].iter().rposition(|&byte| byte == b' ').map_or(0, |space| space + 1)
}

fn voice_name(voice: settings::Voice) -> &'static str {
    match voice {
        settings::Voice::Off => "OFF",
        settings::Voice::Open => "OPEN MIC",
        settings::Voice::Push => "PUSH TO TALK",
    }
}

const VOICES: [settings::Voice; 3] = [settings::Voice::Off, settings::Voice::Open, settings::Voice::Push];

fn voice_card(voice: settings::Voice, label: &[u8], chosen: Option<bool>) -> Card {
    let (emblem, name, title): (Emblem, &[u8], &[u8]) = match voice {
        settings::Voice::Off => (Emblem::MicrophoneOff, b"VOICE CHAT OFF", b"MICROPHONE NEVER OPENED"),
        settings::Voice::Open => (Emblem::Microphone, b"OPEN MIC", b"SENT WHEN YOU SPEAK"),
        settings::Voice::Push => (Emblem::PushToTalk, b"PUSH TO TALK", b"HOLD T TO TALK"),
    };
    Card { emblem, name: name.to_vec(), title: title.to_vec(), label: label.to_vec(), chosen }
}

// What voice chat does in each mode (src/runtime/kernel/voice.rs, docs/multiplayer.md).
fn voice_features(voice: settings::Voice) -> &'static [&'static str] {
    const HEAR: &str = "You hear the players who talk";
    const NETWORK: &str = "On LAN, SERVER and STEAM, not NONE";
    match voice {
        settings::Voice::Off => &[HEAR, "Your microphone is never opened", NETWORK],
        settings::Voice::Open => &[HEAR, "The others hear you when you speak", NETWORK],
        settings::Voice::Push => &[HEAR, "The others hear you while T is held", NETWORK],
    }
}

// The VOICE CHAT entry's text, on the quick setup and on GRAPHICS & AUDIO.
fn voice_text(voice: settings::Voice) -> Vec<u8> {
    let about = match voice {
        settings::Voice::Off => "OFF: the microphone is never opened. You still hear the players who talk.",
        settings::Voice::Open => {
            "OPEN MIC: the microphone is open, and the game sends your voice when it hears you speak, as with a \
             headset on the console."
        }
        settings::Voice::Push => {
            "PUSH TO TALK: the others hear you while T is held on the keyboard. No controller button does it."
        }
    };
    let without = if settings::current_network() == settings::Network::None {
        "NETWORK is NONE: nobody hears anyone until another network is chosen.\n\n"
    } else {
        ""
    };
    cat!(
        without,
        about,
        "\n\nChoose to go to the next: OFF, OPEN MIC, PUSH TO TALK. Voice chat reaches the players in your lobby and \
         match, over the NETWORK, and theirs comes out of the game's sound."
    )
}

// The mod screen's choice goes ENABLED SP, ENABLED MP, ENABLED BOTH, DISABLED, round; for a
// mod its mod.toml says is for one game, ENABLED for that game and DISABLED.
fn next_game(game: Option<mods::ModGame>, made_for: mods::ModGame) -> Option<mods::ModGame> {
    use mods::ModGame::*;
    match (made_for, game) {
        (Both, None) => Some(Campaign),
        (Both, Some(Campaign)) => Some(Multiplayer),
        (Both, Some(Multiplayer)) => Some(Both),
        (Both, Some(Both)) => None,
        (only, Some(game)) if game == only => None,
        (only, _) => Some(only),
    }
}

fn game_label(game: Option<mods::ModGame>) -> &'static str {
    match game {
        Some(mods::ModGame::Campaign) => "ENABLED SP",
        Some(mods::ModGame::Multiplayer) => "ENABLED MP",
        Some(mods::ModGame::Both) => "ENABLED BOTH",
        None => "DISABLED",
    }
}

fn game_name(game: mods::ModGame) -> &'static str {
    match game {
        mods::ModGame::Campaign => "the campaign and Special Ops",
        mods::ModGame::Multiplayer => "the multiplayer",
        mods::ModGame::Both => "both games",
    }
}

// As C's toupper in the C locale: the ASCII letters.
fn upper(text: &[u8]) -> Vec<u8> {
    text.to_ascii_uppercase()
}

// ---- the pictures the pane shows -------------------------------------------------

// Each loaded once: a file made again (a map added again) has another time and is loaded
// again.
struct Pictures {
    loaded: BTreeMap<Vec<u8>, (Option<SystemTime>, *mut sdl::SDL_Texture)>,
}

impl Pictures {
    fn get(&mut self, renderer: *mut sdl::SDL_Renderer, path: &[u8]) -> Option<Texture> {
        if path.is_empty() {
            return None;
        }
        let time = std::fs::metadata(path_of(path)).and_then(|m| m.modified()).ok()?;
        let entry = self.loaded.entry(path.to_vec()).or_insert((None, std::ptr::null_mut()));
        if !entry.1.is_null() && entry.0 == Some(time) {
            return Some(present::texture_of(entry.1));
        }
        // SAFETY: the renderer, alive; a texture of this cache's, or null; a C string.
        unsafe {
            if !entry.1.is_null() {
                sdl::SDL_DestroyTexture(entry.1);
            }
            *entry = (Some(time), std::ptr::null_mut());
            let name = CString::new(path).ok()?;
            let surface = sdl::SDL_LoadBMP(name.as_ptr());
            if !surface.is_null() {
                entry.1 = sdl::SDL_CreateTextureFromSurface(renderer, surface);
                sdl::SDL_DestroySurface(surface);
            }
        }
        (!entry.1.is_null()).then(|| present::texture_of(entry.1))
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        for &(_, texture) in self.loaded.values() {
            if !texture.is_null() {
                // SAFETY: a texture this cache made.
                unsafe { sdl::SDL_DestroyTexture(texture) };
            }
        }
    }
}

// What the keyboard types: a profile's new name, or the server's address or password.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Server,
    Password,
    ModUrl,
}

// What adding a mod goes on to once the warning is passed: the file dialog, the URL
// typed, or a file dropped on the window.
#[derive(Clone)]
enum ModsNext {
    Dialog,
    Typing,
    Source(ModSource),
}

// RANK and PRESTIGE as moved on the screen, by the player's stats file; 0 and -1 are not
// moved. They are written as the screen is left -- BACK, or the window closed -- and only
// where they differ from the file.
#[derive(Clone, Copy)]
struct Moved {
    level: i32,
    prestige: i32,
}

impl Default for Moved {
    fn default() -> Moved {
        Moved { level: 0, prestige: -1 }
    }
}

// The player's stats files.
fn files(player: &Player) -> Vec<PathBuf> {
    let mut files = vec![player.file.clone()];
    files.extend(player.also.iter().map(|other| other.file.clone()));
    files
}

fn is_file(name: &str) -> bool {
    Path::new(name).is_file()
}

struct App {
    window: *mut sdl::SDL_Window,
    state: State,
    job: Option<Job>,
    picked: Shared,
    // A file or folder dialog is open, from ask() until its answer is taken (poll): the
    // window takes no input meanwhile, as a modal dialog's parent.
    dialog_open: bool,
    filters: Box<[sdl::SDL_DialogFileFilter; 2]>,
    folder_start: CString,
    disc: PathBuf,           // kept across a failed download, for the second attempt
    needs_update_file: bool, // the download failed: Install asks for the file
    message: Vec<u8>,        // what the last job or action came to
    message_is_error: bool,
    message_focus: i32, // the profile screen's entry it belongs to
    profile_screen: bool,
    players: Vec<Player>,
    player: usize,
    typing: bool,
    field: Field,
    typed: Vec<u8>,
    campaign: Option<(i32, i32)>, // how far the campaign is unlocked, the Special Ops stars
    moved: BTreeMap<PathBuf, Moved>,
    release: Release, // the newer version a look found, if `newer`
    newer: bool,
    updated: String,    // the version this start is the first of
    game_running: bool, // looked up once a second while the profile screen shows
    report_screen: bool,
    graphics_screen: bool,
    network_screen: bool,
    maps_screen: bool,
    maps_warning: bool, // CUSTOM MAPS is to be turned on: what that lets in, first
    map_list: Vec<Map>, // read when the screen opens and after each change
    map_index: usize,   // the one shown
    map_removing: bool, // REMOVE asks first
    map_packs_screen: bool,
    pack_removing: Option<usize>, // REMOVE asks first, for this one of dlc::MAP_PACKS
    mods_screen: bool,
    mods_warning: Option<ModsNext>, // what an add goes on to past the warning
    mods_trusted: bool,             // the warning was passed: not shown again this run
    mod_list: Vec<mods::Mod>,       // read when the screen opens and after each change
    mod_index: usize,               // the one shown
    mod_removing: bool,             // REMOVE asks first
    browsing: bool,                 // BROWSE's list shows in place of the mods there
    listed: Vec<catalogue::Listed>, // what it lists, downloaded each time BROWSE is chosen
    listed_index: usize,            // the one shown
    // What FPS LIMIT goes through: the console's 60, two rates screens commonly have, and
    // none. A screen at another rate has its own in place of the common one nearest to
    // it, and until the player chooses, the limit is the screen's.
    fps_limits: [i32; 4],
    screen_fps: i32,
    recording: bool,           // the reported run goes on
    pending_report: bool,      // a recorded run was never reported: the start asks about it
    driver_warned: Action,     // shaders cannot be compiled ahead: what to start past the question
    driver_device: Vec<u8>,    // and the shaders' device it starts with
    driver_card: driver::Card, // that device
    first_install: bool,       // the install running is the first, onto a launcher never set up
    setup_step: u8,            // the quick setup's step shown, 1 or 2; 0 when none
    setup_screen: (u32, u32),  // the screen it read, in pixels; 0x0 when it could not
    microphones: Vec<Vec<u8>>, // the recording devices' names, read as GRAPHICS & AUDIO opens and on MICROPHONE
    // MICROPHONE's meter, open while the entry is chosen: the device it is for, or SDL's
    // reason none opened.
    meter: Option<(Option<Vec<u8>>, Result<Meter, Vec<u8>>)>,
    recording_since: Instant,
    game_checked: Instant,
    focus: i32,
    focus_placed: bool,
    quit: bool,
}

impl App {
    fn new(window: *mut sdl::SDL_Window) -> App {
        let now = Instant::now();
        App {
            window,
            state: State::NotInstalled,
            job: None,
            picked: Arc::new(Mutex::new(Picked::default())),
            dialog_open: false,
            filters: Box::new([sdl::SDL_DialogFileFilter { name: std::ptr::null(), pattern: std::ptr::null() }; 2]),
            folder_start: CString::default(),
            disc: PathBuf::new(),
            needs_update_file: false,
            message: Vec::new(),
            message_is_error: false,
            message_focus: -1,
            profile_screen: false,
            players: Vec::new(),
            player: 0,
            typing: false,
            field: Field::Name,
            typed: Vec::new(),
            campaign: None,
            moved: BTreeMap::new(),
            release: Release::default(),
            newer: false,
            updated: String::new(),
            game_running: false,
            report_screen: false,
            graphics_screen: false,
            microphones: Vec::new(),
            meter: None,
            network_screen: false,
            maps_screen: false,
            maps_warning: false,
            map_list: Vec::new(),
            map_index: 0,
            map_removing: false,
            map_packs_screen: false,
            pack_removing: None,
            mods_screen: false,
            mods_warning: None,
            mods_trusted: false,
            mod_list: Vec::new(),
            mod_index: 0,
            mod_removing: false,
            browsing: false,
            listed: Vec::new(),
            listed_index: 0,
            fps_limits: [settings::CONSOLE_FPS, 120, 144, 0],
            screen_fps: settings::CONSOLE_FPS,
            recording: false,
            pending_report: false,
            driver_warned: Action::None,
            driver_device: Vec::new(),
            driver_card: driver::Card::default(),
            first_install: false,
            setup_step: 0,
            setup_screen: (0, 0),
            recording_since: now,
            game_checked: now,
            focus: 0,
            focus_placed: false,
            quit: false,
        }
    }

    fn read_maps(&mut self) {
        self.map_list = maps::list();
        self.map_index = if self.map_list.is_empty() { 0 } else { self.map_index.min(self.map_list.len() - 1) };
    }

    // Moving or deleting a map's files under a running game would pull them from under it.
    fn maps_busy(&mut self) -> bool {
        if !play::game_running() {
            return false;
        }
        self.message = b"The game is running. Close it to change its maps.".to_vec();
        self.message_is_error = true;
        self.message_focus = self.focus;
        true
    }

    fn map_packs_busy(&mut self) -> bool {
        if !play::game_running() {
            return false;
        }
        self.message = b"The game is running. Close it to add or remove DLC.".to_vec();
        self.message_is_error = true;
        self.message_focus = self.focus;
        true
    }

    // A map pack's file, from the dialog or dropped on the window, added. Its message is
    // shown on ADD DLC, where the focus goes: a file dropped on another screen
    // brought the focus from there.
    fn add_map_pack(&mut self, file: PathBuf) {
        if self.job.is_some() || self.map_packs_busy() {
            return;
        }
        self.message.clear();
        self.focus = ADD_MAP_PACK;
        self.focus_placed = true;
        self.message_focus = ADD_MAP_PACK;
        self.job = Some(add_map_pack_job(file));
    }

    fn read_mods(&mut self) {
        self.mod_list = mods::list();
        self.mod_index = if self.mod_list.is_empty() { 0 } else { self.mod_index.min(self.mod_list.len() - 1) };
    }

    // A mod's files changed under a running game would change what it reads mid-run.
    fn mods_busy(&mut self) -> bool {
        if !play::game_running() {
            return false;
        }
        self.message = b"The game is running. Close it to add or remove a mod.".to_vec();
        self.message_is_error = true;
        self.message_focus = self.focus;
        true
    }

    // Adding a mod, past the warning: the file dialog, the URL typed, or the file dropped.
    fn add_mod(&mut self, next: ModsNext) {
        match next {
            ModsNext::Dialog => self.ask(Action::AddModFile, c"Mod archive", c"zip", false),
            ModsNext::Typing => self.start_typing(Field::ModUrl, Vec::new()),
            ModsNext::Source(source) => {
                self.message_focus = self.focus;
                self.job = Some(add_mod_job(source));
            }
        }
    }

    fn find_screen_rate(&mut self) {
        // SAFETY: the window, alive; SDL's own mode, or null.
        unsafe {
            let mode = sdl::SDL_GetCurrentDisplayMode(sdl::SDL_GetDisplayForWindow(self.window));
            if !mode.is_null() {
                self.screen_fps = settings::CONSOLE_FPS.max((*mode).refresh_rate.round() as i64 as i32);
            }
        }
        let limits = &mut self.fps_limits;
        if !limits.contains(&self.screen_fps) {
            let nearer = if (self.screen_fps - limits[1]).abs() <= (self.screen_fps - limits[2]).abs() { 1 } else { 2 };
            limits[nearer] = self.screen_fps;
            limits[1..3].sort();
        }
        if !settings::has_fps_limit() {
            settings::set_fps_limit(self.screen_fps);
        }
    }

    fn ask(&mut self, for_action: Action, what: &'static CStr, pattern: &'static CStr, many: bool) {
        {
            let mut p = lock(&self.picked);
            p.answered = false;
            p.for_action = Some(for_action);
        }
        self.dialog_open = true;
        self.filters[0] = sdl::SDL_DialogFileFilter { name: what.as_ptr(), pattern: pattern.as_ptr() };
        self.filters[1] = sdl::SDL_DialogFileFilter { name: c"All files".as_ptr(), pattern: c"*".as_ptr() };
        let data = Arc::into_raw(self.picked.clone()).cast_mut().cast();
        // SAFETY: the window, alive; the filters live in this App's box until the next
        // dialog; `data` is taken back by the answer.
        unsafe {
            sdl::SDL_ShowOpenFileDialog(
                Some(answered_files),
                data,
                self.window,
                self.filters.as_ptr(),
                2,
                std::ptr::null(),
                many,
            )
        };
    }

    // A folder, the same way.
    fn ask_folder(&mut self, for_action: Action, from: &Path) {
        {
            let mut p = lock(&self.picked);
            p.answered = false;
            p.for_action = Some(for_action);
        }
        self.dialog_open = true;
        self.folder_start = CString::new(utf8(from)).unwrap_or_default();
        let start = if self.folder_start.is_empty() { std::ptr::null() } else { self.folder_start.as_ptr() };
        let data = Arc::into_raw(self.picked.clone()).cast_mut().cast();
        // SAFETY: as ask(); the start lives in this App until the next dialog.
        unsafe { sdl::SDL_ShowOpenFolderDialog(Some(answered_folder), data, self.window, start, false) };
    }

    fn install(&mut self, from: PathBuf, update: PathBuf) {
        // The first: no game yet, and nothing of the picture or the network ever set. Its
        // end opens the quick setup.
        self.first_install = !self.playable() && !settings::picture_or_network_set();
        self.message.clear();
        self.job = Some(install_job(from, update));
        self.focus = 0;
    }

    // The quick setup's first step, with fullscreen and the resolution set for the screen
    // the window is on (settings::suited). A screen that cannot be read leaves the console's
    // picture and goes to the network.
    fn start_quick_setup(&mut self) {
        self.setup_screen = (0, 0);
        // SAFETY: the window, alive; SDL's own mode, or null.
        unsafe {
            let mode = sdl::SDL_GetDesktopDisplayMode(sdl::SDL_GetDisplayForWindow(self.window));
            if !mode.is_null() {
                let density = if (*mode).pixel_density > 0.0 { (*mode).pixel_density } else { 1.0 };
                self.setup_screen =
                    (((*mode).w as f32 * density).round() as u32, ((*mode).h as f32 * density).round() as u32);
            }
        }
        #[cfg(feature = "diagnostics")]
        if let Some((w, h)) = std::env::var("MW2_SETUP_SCREEN").ok().and_then(|size| {
            let (w, h) = size.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        }) {
            self.setup_screen = (w, h);
        }
        let suited = settings::suited(self.setup_screen.0, self.setup_screen.1);
        if let Some((ratio, row)) = suited {
            settings::set_fullscreen(true);
            settings::set_resolution(ratio, row);
        }
        self.setup_step = if suited.is_some() { 1 } else { 2 };
        self.message.clear();
        self.message_is_error = false;
        // On NEXT, or the second step's DONE, so that choosing straight away takes what was
        // picked.
        self.focus = if suited.is_some() { 3 } else { SETUP_DONE };
        self.focus_placed = true;
    }

    // Whether the quick setup has its first step: a screen read that a row fits.
    fn setup_has_picture(&self) -> bool {
        settings::suited(self.setup_screen.0, self.setup_screen.1).is_some()
    }

    // Out of the quick setup, to the shaders the install would have gone on to.
    fn end_quick_setup(&mut self) {
        self.setup_step = 0;
        self.first_install = false;
        self.focus_placed = false;
        // A setup that wrote nothing, no step for the picture and NONE kept, writes the
        // console's window, so that a later install does not offer it again.
        if !settings::picture_or_network_set() {
            settings::set_fullscreen(false);
        }
        if self.playable() {
            self.compile(Action::None, Vec::new());
        }
    }

    // Every shader of the game compiled for this computer, if they are not yet
    // (precompile.rs), and then `then`. `device` is the one the game said it draws on, or
    // empty.
    fn compile(&mut self, then: Action, device: Vec<u8>) {
        self.message.clear();
        self.message_is_error = false;
        self.job = Some(compile_job(then, device));
    }

    // A game started, once its shaders are compiled for the device `shaders_for`.
    fn launch(&mut self, action: Action, shaders_for: &[u8]) {
        match action {
            Action::PlayCampaign | Action::PlayMultiplayer => {
                let program = if action == Action::PlayCampaign { CAMPAIGN } else { MULTIPLAYER };
                match play::start(program, shaders_for) {
                    Ok(()) => self.quit = true,
                    Err(error) => {
                        self.message = cat!(program, " could not be started: ", error);
                        self.message_is_error = true;
                    }
                }
            }
            Action::ReportCampaign | Action::ReportMultiplayer => {
                let program = if action == Action::ReportCampaign { CAMPAIGN } else { MULTIPLAYER };
                match report::start(program, shaders_for) {
                    Ok(()) => {
                        self.recording = true;
                        self.recording_since = Instant::now();
                        self.message.clear();
                        self.focus_placed = false;
                    }
                    Err(error) => {
                        self.message = error.into_bytes();
                        self.message_is_error = true;
                    }
                }
                self.message_focus = self.focus;
            }
            _ => {}
        }
    }

    // The game can be started: installed, files in another language beside it or not.
    fn playable(&self) -> bool {
        matches!(self.state, State::Installed | State::Mixed)
    }

    fn act(&mut self, action: Action) {
        // While a job runs, it is all there is to do.
        if self.job.is_some() && action != Action::Cancel && action != Action::Quit {
            return;
        }
        match action {
            Action::PlayCampaign | Action::PlayMultiplayer => self.compile(action, Vec::new()),
            Action::Install => {
                // The disc's files are there already: the update is all that is missing.
                if self.state == State::NeedsUpdate {
                    self.install(PathBuf::new(), PathBuf::new());
                } else {
                    self.ask(Action::Install, c"Disc image", c"iso", false);
                }
            }
            Action::ChooseUpdate => self.ask(Action::ChooseUpdate, c"Title update", c"*", false),
            Action::Cancel => {
                if let Some(job) = &self.job {
                    job.cancel();
                }
            }
            Action::Quit => self.quit = true,
            Action::CheckUpdate => {
                self.message.clear();
                let mut release = self.release.clone();
                self.job = Some(Job::start(JobKind::CheckUpdate, Action::None, move |_, _| {
                    let (result, error) = match update::look_for(&mut release) {
                        Ok(Check::Newer) => (Outcome::Done, String::new()),
                        Ok(Check::UpToDate) => (Outcome::Cancelled, String::new()),
                        Ok(Check::Failed) => (Outcome::Failed, String::new()),
                        Err(error) => (Outcome::Failed, error),
                    };
                    Ended { release: Some(release), ..Ended::of(result, error) }
                }));
            }
            Action::InstallUpdate => {
                // Its programs cannot be replaced under it.
                if play::game_running() {
                    self.message = b"The game is running. Close it to update.".to_vec();
                    self.message_is_error = true;
                    return;
                }
                self.message.clear();
                let release = self.release.clone();
                self.job = Some(Job::start(JobKind::InstallUpdate, Action::None, move |progress, _| {
                    let (result, error) = update::install_release(&release, progress);
                    Ended::of(result, error)
                }));
            }
            Action::ReportCampaign | Action::ReportMultiplayer => {
                if play::game_running() {
                    self.message =
                        b"The game is running. Close it first: the report is of a run started here.".to_vec();
                    self.message_is_error = true;
                    self.message_focus = self.focus;
                } else {
                    self.compile(action, Vec::new());
                }
            }
            Action::Profile
            | Action::Report
            | Action::Graphics
            | Action::Network
            | Action::Maps
            | Action::MapPacks
            | Action::Mods
            | Action::Back => {
                let leaving_profile = self.profile_screen;
                self.game_running = action == Action::Profile && play::game_running();
                self.game_checked = Instant::now();
                self.profile_screen = action == Action::Profile;
                self.report_screen = action == Action::Report;
                self.graphics_screen = action == Action::Graphics;
                if self.graphics_screen {
                    self.microphones = microphone::names();
                }
                self.network_screen = action == Action::Network;
                self.maps_screen = action == Action::Maps;
                self.maps_warning = false;
                self.map_removing = false;
                self.map_index = 0;
                if self.maps_screen {
                    self.read_maps();
                }
                self.map_packs_screen = action == Action::MapPacks;
                self.pack_removing = None;
                self.mods_screen = action == Action::Mods;
                self.mods_warning = None;
                self.mod_removing = false;
                self.mod_index = 0;
                self.browsing = false;
                if self.mods_screen {
                    self.read_mods();
                }
                self.message.clear();
                self.message_is_error = false;
                self.focus_placed = false;
                self.player = 0;
                if leaving_profile {
                    self.keep_moved();
                }
                self.read_profile();
            }
            Action::SendPending => {
                self.pending_report = false;
                self.report_screen = true;
                self.finish_report();
            }
            Action::DiscardPending => {
                self.pending_report = false;
                report::discard();
                self.focus_placed = false;
            }
            Action::PlayAnyway | Action::DriverBack => {
                let then = self.driver_warned;
                self.driver_warned = Action::None;
                self.focus_placed = false;
                if action == Action::PlayAnyway {
                    let device = self.driver_device.clone();
                    self.launch(then, &device);
                }
            }
            Action::DriverPage => {
                if let Some(page) = driver::download_page(&self.driver_card) {
                    driver::open(page);
                }
            }
            Action::SetupNext => {
                self.setup_step = 2;
                // On DONE: a second press leaves the network and voice chat as they are.
                self.focus = SETUP_DONE;
                self.focus_placed = true;
            }
            Action::SetupBack => {
                if self.setup_has_picture() {
                    self.setup_step = 1;
                    self.focus = 3;
                    self.focus_placed = true;
                }
            }
            Action::SetupSkip => {
                // The console's picture, written, so that the setup is not offered again, and
                // the multiplayer on this computer only and the microphone off, as SKIP SETUP
                // says: a network or voice chat chosen on the second step and gone BACK from is
                // not kept.
                settings::set_fullscreen(false);
                settings::set_resolution(settings::Ratio::Wide, 0);
                settings::set_network(settings::Network::None);
                settings::set_voice(settings::Voice::Off);
                self.end_quick_setup();
            }
            Action::SetupDone => self.end_quick_setup(),
            Action::NextPlayer => self.player = (self.player + 1) % self.players.len(),
            Action::Fullscreen => settings::set_fullscreen(!settings::fullscreen()),
            Action::Stretch => settings::set_stretch(!settings::stretch()),
            Action::CustomMaps => {
                // Off at once; on only past the warning.
                if settings::custom_maps() {
                    settings::set_custom_maps(false);
                } else {
                    self.maps_warning = true;
                    self.focus_placed = false;
                }
            }
            Action::CustomMapsOn | Action::CustomMapsCancel => {
                if action == Action::CustomMapsOn {
                    settings::set_custom_maps(true);
                }
                self.maps_warning = false;
                self.focus_placed = false;
            }
            Action::PcGame => {
                self.message.clear();
                let game = maps::pc_game();
                self.ask_folder(Action::PcGame, &game);
            }
            Action::AddMap => {
                if self.maps_busy() {
                    return;
                }
                self.message.clear();
                self.ask(Action::AddMap, c"Map files", c"ff;arena;iwd", true);
            }
            Action::NextMap => {
                if !self.map_list.is_empty() {
                    self.map_index = (self.map_index + 1) % self.map_list.len();
                }
                self.message.clear();
            }
            Action::MapInGame => {
                if self.maps_busy() || self.map_index >= self.map_list.len() {
                    return;
                }
                let map = self.map_list[self.map_index].clone();
                self.message_is_error = !maps::set_in_game(&map, !map.in_game, &mut self.message);
                self.message_focus = self.focus;
                // The list is the game's first: find the map again where it went.
                self.read_maps();
                for (i, m) in self.map_list.iter().enumerate() {
                    if m.name == map.name {
                        self.map_index = i;
                    }
                }
            }
            Action::RemoveMap => {
                if self.maps_busy() {
                    return;
                }
                self.map_removing = true;
                self.focus_placed = false;
            }
            Action::RemoveMapYes | Action::RemoveMapNo => {
                self.map_removing = false;
                self.focus_placed = false;
                if action == Action::RemoveMapYes && self.map_index < self.map_list.len() && !self.maps_busy() {
                    let map = self.map_list[self.map_index].clone();
                    self.message_is_error = !maps::remove(&map, &mut self.message);
                    self.read_maps();
                    self.message_focus = -1;
                }
            }
            Action::MapPack1 | Action::MapPack2 | Action::AddMapPack => {
                if self.map_packs_busy() {
                    return;
                }
                self.message.clear();
                let index = usize::from(action == Action::MapPack2);
                if action != Action::AddMapPack && dlc::installed(index).is_some() {
                    self.pack_removing = Some(index);
                    self.focus_placed = false;
                } else {
                    self.ask(Action::AddMapPack, c"DLC", c"zip", false);
                }
            }
            Action::RemoveMapPackYes | Action::RemoveMapPackNo => {
                let removing = self.pack_removing.take();
                self.focus_placed = false;
                if action == Action::RemoveMapPackYes
                    && let Some(index) = removing
                    && !self.map_packs_busy()
                {
                    dlc::remove(index);
                    self.message_is_error = dlc::installed(index).is_some();
                    self.message = if self.message_is_error {
                        b"Its files could not all be deleted: the dlc folder beside the launcher has what is left.".to_vec()
                    } else {
                        cat!("The ", dlc::MAP_PACKS[index].name, " is removed. Adding its file again brings it back.")
                    };
                    self.message_focus = -1;
                }
            }
            Action::AddModFile | Action::AddModUrl => {
                if self.mods_busy() {
                    return;
                }
                self.message.clear();
                let next = if action == Action::AddModFile { ModsNext::Dialog } else { ModsNext::Typing };
                if self.mods_trusted {
                    self.add_mod(next);
                } else {
                    self.mods_warning = Some(next);
                    self.focus_placed = false;
                }
            }
            Action::ModsWarningOn | Action::ModsWarningCancel => {
                let next = self.mods_warning.take();
                self.focus_placed = false;
                if action == Action::ModsWarningOn
                    && let Some(next) = next
                {
                    // Back on the entry the add came from, whose pane shows the address
                    // typed or the add's message: ADD FROM WEB ADDRESS for the one, ADD
                    // FROM FILE for a file, INSTALL for a listed mod.
                    self.focus =
                        if matches!(next, ModsNext::Typing | ModsNext::Source(ModSource::Url(_))) { 2 } else { 1 };
                    self.focus_placed = true;
                    self.mods_trusted = true;
                    self.add_mod(next);
                }
            }
            Action::BrowseMods => {
                self.message.clear();
                self.message_focus = self.focus;
                self.job = Some(browse_job());
            }
            Action::BrowseBack => {
                self.browsing = false;
                self.message.clear();
                self.focus_placed = false;
            }
            Action::NextListed => {
                if !self.listed.is_empty() {
                    self.listed_index = (self.listed_index + 1) % self.listed.len();
                }
                self.message.clear();
            }
            Action::InstallListed => {
                if self.mods_busy() || self.listed_index >= self.listed.len() {
                    return;
                }
                self.message.clear();
                let about = &self.listed[self.listed_index].about;
                if mods::needs_newer(about) {
                    self.message = cat!("Not installed. ", mods::needs_text(about));
                    self.message_is_error = true;
                    return;
                }
                let next = ModsNext::Source(ModSource::Listed(Box::new(self.listed[self.listed_index].clone())));
                if self.mods_trusted {
                    self.add_mod(next);
                } else {
                    self.mods_warning = Some(next);
                    self.focus_placed = false;
                }
            }
            Action::NextMod => {
                if !self.mod_list.is_empty() {
                    self.mod_index = (self.mod_index + 1) % self.mod_list.len();
                }
                self.message.clear();
            }
            Action::ModOn => {
                if self.mod_index < self.mod_list.len() {
                    let m = self.mod_list[self.mod_index].clone();
                    if m.game.is_none() && m.needs_newer() {
                        self.message = cat!("Not enabled. ", mods::needs_text(&m.about));
                        self.message_is_error = true;
                        return;
                    }
                    mods::set_game(&m.name, next_game(m.game, m.made_for()));
                    self.message.clear();
                    self.read_mods();
                }
            }
            Action::RemoveMod => {
                if self.mods_busy() {
                    return;
                }
                self.mod_removing = true;
                self.focus_placed = false;
            }
            Action::RemoveModYes | Action::RemoveModNo => {
                self.mod_removing = false;
                self.focus_placed = false;
                if action == Action::RemoveModYes && self.mod_index < self.mod_list.len() && !self.mods_busy() {
                    let name = self.mod_list[self.mod_index].name.clone();
                    let removed = mods::remove(&name);
                    self.message_is_error = removed.is_err();
                    self.message = match removed {
                        Ok(()) => cat!(name, " is removed."),
                        Err(why) => cat!(name, " could not be removed: ", why),
                    };
                    self.read_mods();
                    self.message_focus = -1;
                }
            }
            Action::AspectRatio => settings::next_aspect_ratio(),
            Action::Resolution | Action::Antialiasing | Action::Anisotropy | Action::Shadows => {
                // Choosing goes one step up the slider, and round to its start.
                if let Some(steps) = steps_of(action) {
                    (steps.set)(steps.values[(steps.kept + 1) % steps.values.len()]);
                }
            }
            Action::FpsLimit => {
                // The choice after the one kept; one written by hand that is none of them
                // goes back to the first.
                let limits = self.fps_limits;
                let kept = limits.iter().position(|&limit| limit == settings::fps_limit());
                let next = match kept {
                    Some(at) if at + 1 < limits.len() => limits[at + 1],
                    _ => limits[0],
                };
                settings::set_fps_limit(next);
            }
            Action::Fov => {
                // Choosing goes one step wider, and round to the console's.
                let fov = settings::fov();
                settings::set_fov(if fov >= settings::WIDEST_FOV { settings::CONSOLE_FOV } else { fov + FOV_STEP });
            }
            Action::Rename => {
                let name = self.players[self.player].name.clone();
                self.start_typing(Field::Name, name);
            }
            Action::NextNetwork => {
                let next = match settings::current_network() {
                    settings::Network::None => settings::Network::Lan,
                    settings::Network::Lan => settings::Network::Server,
                    settings::Network::Server => settings::Network::Steam,
                    settings::Network::Steam => settings::Network::None,
                };
                settings::set_network(next);
            }
            Action::NextVoice => {
                let next = match settings::current_voice() {
                    settings::Voice::Off => settings::Voice::Open,
                    settings::Voice::Open => settings::Voice::Push,
                    settings::Voice::Push => settings::Voice::Off,
                };
                settings::set_voice(next);
            }
            Action::NextMicrophone => {
                // DEFAULT, then each device listed now, round; one kept that is not listed
                // goes to the first.
                self.microphones = microphone::names();
                let kept = settings::voice_device();
                let at = kept.as_ref().and_then(|name| self.microphones.iter().position(|each| each == name));
                let next = match at {
                    None if kept.is_none() => self.microphones.first(),
                    None => None,
                    Some(at) => self.microphones.get(at + 1),
                };
                settings::set_voice_device(next.map(Vec::as_slice));
            }
            Action::ServerAddress => self.start_typing(Field::Server, settings::server()),
            Action::ServerPassword => self.start_typing(Field::Password, settings::server_password()),
            // Left and right move them.
            Action::Rank | Action::Prestige => {}
            Action::PlayAs | Action::UnlockEverything | Action::UnlockMissions | Action::AllStars => self.edit(action),
            Action::None => {}
        }
    }

    fn start_typing(&mut self, what: Field, from: Vec<u8>) {
        self.typing = true;
        self.field = what;
        self.typed = from;
        self.message.clear();
        // SAFETY: the window, alive.
        unsafe { sdl::SDL_StartTextInput(self.window) };
    }

    // What a field takes: a name of letters, digits and spaces; an address or password of
    // anything printable but a space.
    fn takes(&self, c: u8) -> bool {
        match self.field {
            Field::Name => self.typed.len() < 15 && (c.is_ascii_alphanumeric() || c == b' '),
            Field::Server => self.typed.len() < 253 && c > b' ' && c < 0x7F,
            Field::Password => self.typed.len() < 63 && c > b' ' && c < 0x7F,
            Field::ModUrl => self.typed.len() < 2000 && c > b' ' && c < 0x7F,
        }
    }

    // The keyboard while something is typed.
    fn type_key(&mut self, event: &sdl::SDL_Event) {
        // SAFETY: the union's field that its type names; SDL's text, a C string.
        unsafe {
            let kind = sdl::SDL_EventType(event.r#type);
            if kind == sdl::SDL_EVENT_TEXT_INPUT {
                if !event.text.text.is_null() {
                    for &c in CStr::from_ptr(event.text.text).to_bytes() {
                        if self.takes(c) {
                            self.typed.push(c);
                        }
                    }
                }
                return;
            }
            if kind != sdl::SDL_EVENT_KEY_DOWN {
                return;
            }
            let (key, modifiers) = (event.key.key, event.key.r#mod.0);
            if key == sdl::SDLK_BACKSPACE && !self.typed.is_empty() {
                self.typed.pop();
            }
            // Ctrl+V or Shift+Insert pastes, as much of it as the field takes.
            let paste = (key == sdl::SDLK_V && modifiers & sdl::SDL_KMOD_CTRL.0 != 0)
                || (key == sdl::SDLK_INSERT && modifiers & sdl::SDL_KMOD_SHIFT.0 != 0);
            if paste {
                let clipboard = sdl::SDL_GetClipboardText();
                if !clipboard.is_null() {
                    for &c in CStr::from_ptr(clipboard).to_bytes() {
                        if c == b'\n' || c == b'\r' {
                            break;
                        }
                        if self.takes(c) {
                            self.typed.push(c);
                        }
                    }
                    sdl::SDL_free(clipboard.cast());
                }
            }
            let keep = key == sdl::SDLK_RETURN || key == sdl::SDLK_KP_ENTER;
            if !keep && key != sdl::SDLK_ESCAPE {
                return;
            }
            self.typing = false;
            sdl::SDL_StopTextInput(self.window);
            if !keep {
                return;
            }
        }
        match self.field {
            Field::Server => settings::set_server(&self.typed),
            Field::Password => settings::set_server_password(&self.typed),
            Field::ModUrl => {
                if mods::is_url(&self.typed) {
                    let url = std::mem::take(&mut self.typed);
                    self.add_mod(ModsNext::Source(ModSource::Url(url)));
                } else if !self.typed.is_empty() {
                    self.message = b"That is not a web address: it starts with https://.".to_vec();
                    self.message_is_error = true;
                    self.message_focus = self.focus;
                }
            }
            Field::Name => {
                let id = self.players[self.player].id;
                let done = profile::rename(id, &self.typed);
                self.message_is_error = done.is_err();
                self.message = match done {
                    Ok(()) => cat!("The profile is now ", self.typed, "."),
                    Err(error) => error.into_bytes(),
                };
                self.message_focus = self.focus;
                self.read_profile();
                for (i, p) in self.players.iter().enumerate() {
                    if p.id == id {
                        self.player = i;
                    }
                }
            }
        }
    }

    fn read_profile(&mut self) {
        self.players = profile::players();
        self.player = self.player.min(if self.players.is_empty() { 0 } else { self.players.len() - 1 });
        self.campaign = profile::read_campaign();
    }

    // The rank and prestige the player's rows show: as moved, or as the file has them.
    fn shown_level(&self, p: &Player) -> i32 {
        match self.moved.get(&p.file) {
            Some(moved) if moved.level != 0 => moved.level,
            _ => p.level,
        }
    }
    fn shown_prestige(&self, p: &Player) -> i32 {
        match self.moved.get(&p.file) {
            Some(moved) if moved.prestige >= 0 => moved.prestige,
            _ => p.prestige,
        }
    }

    // What was moved, written: a profile whose rank and prestige are where they were is
    // left untouched.
    fn keep_moved(&mut self) {
        if self.moved.is_empty() {
            return;
        }
        let keep = std::mem::take(&mut self.moved);
        self.read_profile();
        let mut changes: Vec<(Vec<PathBuf>, Moved)> = Vec::new();
        for (file, to) in &keep {
            for p in &self.players {
                if p.file == *file {
                    let change = Moved {
                        level: if to.level != 0 && to.level != p.level { to.level } else { 0 },
                        prestige: if to.prestige >= 0 && to.prestige != p.prestige { to.prestige } else { -1 },
                    };
                    if change.level != 0 || change.prestige >= 0 {
                        changes.push((files(p), change));
                    }
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        // The game writes the profile it has in memory as it ends, over the change.
        if play::game_running() {
            self.message = b"The game is running, so the rank and prestige were not changed. Close it first.".to_vec();
            self.message_is_error = true;
            self.message_focus = -1;
            return;
        }
        for (files, change) in &changes {
            if let Err(error) = profile::set_rank(files, change.level, change.prestige) {
                self.message = error.into_bytes();
                self.message_is_error = true;
                self.message_focus = -1;
            }
        }
        self.read_profile();
    }

    // One change to the profile, and what to say about it.
    fn edit(&mut self, action: Action) {
        let who = self.players.get(self.player).cloned();
        // The list is the newest first, and a change makes its file the newest: the player
        // is found again by the file.
        let file = who.as_ref().map(|p| p.file.clone()).unwrap_or_default();
        let id = who.as_ref().map_or(0, |p| p.id);
        let (done, said): (Result<(), String>, Vec<u8>) = match action {
            Action::PlayAs => (
                who.as_ref().map_or(Err(String::new()), |p| profile::play_as(p.id)),
                who.as_ref()
                    .map_or(Vec::new(), |p| cat!(p.name, " plays at the first controller from the game's next start.")),
            ),
            Action::UnlockEverything => (
                who.as_ref().map_or(Err(String::new()), |p| profile::unlock_everything(&files(p))),
                b"Every challenge is done, and every title, emblem and killstreak unlocked.".to_vec(),
            ),
            Action::UnlockMissions => (profile::unlock_missions(), b"Every campaign mission is unlocked.".to_vec()),
            Action::AllStars => (profile::all_stars(), b"Every Special Ops mission has its three stars.".to_vec()),
            _ => (Err(String::new()), Vec::new()),
        };
        self.message_is_error = done.is_err();
        self.message = match done {
            Ok(()) => said,
            Err(error) => error.into_bytes(),
        };
        self.message_focus = self.focus;
        self.read_profile();
        for (i, p) in self.players.iter().enumerate() {
            if if id != 0 { p.id == id } else { p.file == file } {
                self.player = i;
            }
        }
    }

    fn report_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        if self.recording {
            entries.push(Entry::new(
                Action::None,
                "RECORDING",
                "THE GAME IS RUNNING",
                "Play until the problem shows, then quit the game.\n\nThe report is made when the game has closed. \
                 If the game closes by itself, that is recorded too.",
            ));
            return entries;
        }
        let how = "The game starts and keeps a log of the run. Play until the problem shows, then quit the game.\n\n\
                   The launcher then writes one report file and opens the project's new-issue page on GitHub with your \
                   system's description filled in. You describe what happened, drag the file in, and submit. \
                   That needs a GitHub account.\n\n\
                   The report is public. Your name, network addresses and folder names are taken out of it.";
        let installed = self.playable();
        let mut campaign = Entry::new(Action::ReportCampaign, "CAMPAIGN", "REPORT A BUG IN THE CAMPAIGN", how);
        campaign.shown.enabled = installed && is_file(CAMPAIGN);
        let mut multiplayer =
            Entry::new(Action::ReportMultiplayer, "MULTIPLAYER", "REPORT A BUG IN THE MULTIPLAYER", how);
        multiplayer.shown.enabled = installed && is_file(MULTIPLAYER);
        for entry in [&mut campaign, &mut multiplayer] {
            if !entry.shown.enabled {
                entry.action = Action::None;
                entry.text = b"Install the game first.".to_vec();
            }
        }
        entries.push(campaign);
        entries.push(multiplayer);
        let mut back =
            Entry::new(Action::Back, "BACK", "", "Reports are kept in the reports folder beside the launcher.");
        back.shown.rule_above = true;
        entries.push(back);
        entries
    }

    // The reported run has ended: the file, the page, and what to do with them.
    fn finish_report(&mut self) {
        self.recording = false;
        self.read_profile(); // the run may have made the first profile, which the play entries' cards name
        self.focus_placed = false;
        self.message_focus = -1;
        match report::make() {
            Err(error) => {
                self.message = error.into_bytes();
                self.message_is_error = true;
            }
            Ok(made) => {
                self.message_is_error = false;
                let file = utf8(&made.file);
                self.message = if report::open(&made) {
                    cat!(
                        "The report is\n",
                        file,
                        "\n\nThe issue page has opened in your browser. Describe what happened, \
                         drag that file into the text box, and submit."
                    )
                } else {
                    cat!(
                        "The report is\n",
                        file,
                        "\n\nNo browser could be opened. Attach that file to a new issue at\n\
                         github.com/PaulCombal/mw2-recompiled/issues"
                    )
                };
            }
        }
    }

    fn profile_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        let add = |entries: &mut Vec<Entry>, action, label: Vec<u8>, enabled: bool, heading: &str, text: Vec<u8>| {
            let mut entry = Entry::new(if enabled { action } else { Action::None }, label, heading, text);
            entry.shown.enabled = enabled;
            entries.push(entry);
            entries.len() - 1
        };
        let running = self.game_running;
        // A profile made on the sign-in screen has no stats to change until its first
        // match has ended.
        let any = !self.players.is_empty() && !self.players[self.player].file.as_os_str().is_empty() && !running;
        let mut who: Vec<u8> = b"No multiplayer profile yet: play the multiplayer once first.".to_vec();
        let (mut level, mut prestige) = (1, 0);
        let (mut named, mut moved_here) = (false, false);
        if !self.players.is_empty() {
            let p = &self.players[self.player];
            level = self.shown_level(p);
            prestige = self.shown_prestige(p);
            moved_here = level != p.level || prestige != p.prestige;
            named = p.id != 0;
            let rank = |offline: bool, level: i32, prestige: i32, played: &str| {
                cat!(
                    if offline { "Offline" } else { "Online" },
                    ": rank ",
                    number(level),
                    ", prestige ",
                    number(prestige),
                    ", last played ",
                    played,
                    "."
                )
            };
            who = if named {
                cat!(p.name, if p.first { ", player 1." } else { "." })
            } else {
                b"Stats of no profile.".to_vec()
            };
            if p.file.as_os_str().is_empty() {
                who.extend_from_slice(b"\nNot played yet.");
            } else {
                who = cat!(who, "\n", rank(p.offline, p.level, p.prestige, &p.played));
            }
            for other in &p.also {
                who = cat!(who, "\n", rank(other.offline, other.level, other.prestige, &other.played));
            }
        }
        // The game keeps the profile in memory and writes it when it ends, over anything
        // changed here meanwhile.
        let close: &str = if running { "\n\nTHE GAME IS RUNNING. Close it to change the profile." } else { "" };
        if self.players.len() > 1 {
            add(
                &mut entries,
                Action::NextPlayer,
                cat!("PLAYER ", number(self.player + 1), " OF ", number(self.players.len())),
                true,
                "PLAYER",
                cat!(who, "\n\nSeveral players have played here. Choose to go to the next one."),
            );
        }
        let rename_text = if self.typing {
            cat!("New name: ", self.typed, "_\n\nENTER keeps it, ESC leaves the name as it was.")
        } else {
            cat!(
                who,
                "\n\n",
                if named {
                    "Type a new name for this profile with the keyboard. On Steam, other players see the Steam name."
                } else {
                    "No profile owns these stats any more: the profile was deleted, or they are from an early version of the game."
                },
                close
            )
        };
        add(&mut entries, Action::Rename, b"RENAME".to_vec(), named && !running, "NAME", rename_text);
        let is_first = named && self.players[self.player].first;
        add(
            &mut entries,
            Action::PlayAs,
            if is_first { b"PLAYER 1".to_vec() } else { b"PLAY AS".to_vec() },
            named && !is_first && !running,
            "PLAYER 1",
            cat!(
                who,
                "\n\n",
                if is_first {
                    "This profile plays at the first controller: the campaign's and the multiplayer's player. Choose another profile here to play as that one."
                } else if named {
                    "Puts this profile at the first controller, from the game's next start."
                } else {
                    "Only a profile can be put at the first controller."
                },
                close
            ),
        );
        // Moved, they are written as the screen is left.
        let kept: &str = if moved_here { "\n\nThe change is kept when you go BACK." } else { "" };
        let max_level = number(profile::MAX_LEVEL);
        add(
            &mut entries,
            Action::Rank,
            cat!("RANK ", number(level)),
            any,
            "MULTIPLAYER RANK",
            cat!(
                who,
                "\n\nLeft and right change it, from 1 to ",
                max_level,
                ", online and offline. A rank unlocks the weapons, perks and equipment of its level and those below; \
                 a lower one locks those above it again. ",
                max_level,
                " unlocks all of them. The attachments and camouflages are the challenges', and stay.",
                kept,
                close
            ),
        );
        add(
            &mut entries,
            Action::Prestige,
            cat!("PRESTIGE ", number(prestige)),
            any,
            "PRESTIGE",
            cat!(
                who,
                "\n\nLeft and right change it, from 0 to ",
                number(profile::MAX_PRESTIGE),
                ". The rank stays.",
                kept,
                close
            ),
        );
        add(
            &mut entries,
            Action::UnlockEverything,
            b"UNLOCK EVERYTHING".to_vec(),
            any,
            "CHALLENGES AND UNLOCKS",
            cat!(
                who,
                "\n\nMarks every challenge as done, which gives every attachment and camouflage, and unlocks every title, emblem and killstreak.",
                close
            ),
        );

        let progress: Vec<u8> = match self.campaign {
            Some((_, stars)) => cat!("Special Ops: ", number(stars), " of 69 stars."),
            None => b"No campaign profile yet: start the campaign once first.".to_vec(),
        };
        let found = self.campaign.is_some();
        let at = add(
            &mut entries,
            Action::UnlockMissions,
            b"UNLOCK ALL MISSIONS".to_vec(),
            found && !running,
            "CAMPAIGN",
            cat!(progress, "\n\nOpens every mission of the campaign in the mission list.", close),
        );
        entries[at].shown.rule_above = true;
        add(
            &mut entries,
            Action::AllStars,
            b"ALL SPEC OPS STARS".to_vec(),
            found && !running,
            "SPECIAL OPS",
            cat!(progress, "\n\nGives every Special Ops mission its three stars, which opens all of them.", close),
        );
        let at = add(
            &mut entries,
            Action::Back,
            b"BACK".to_vec(),
            true,
            "",
            b"A file is copied to <name>.backup, beside it under saves/, before its first change.".to_vec(),
        );
        entries[at].shown.rule_above = true;
        entries
    }

    // The graphics and audio screen.
    fn graphics_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        const NEXT_START: &str =
            "\n\nIt applies to the campaign and the multiplayer, from the next time either is started.";
        let fullscreen = settings::fullscreen();
        entries.push(Entry::new(
            Action::Fullscreen,
            cat!("FULLSCREEN ", if fullscreen { "ON" } else { "OFF" }),
            "FULLSCREEN",
            cat!(
                "Whether the game starts fullscreen: now ",
                if fullscreen { "it does, at the screen's own resolution." } else { "it starts in a window." },
                "\n\nChoose to switch it. While playing, F8 switches between the two.",
                NEXT_START
            ),
        ));
        let ratio = settings::aspect_ratio();
        entries.push(Entry::new(
            Action::AspectRatio,
            cat!("ASPECT RATIO ", ratio_name(ratio)),
            "ASPECT RATIO",
            cat!(
                "The shape of the game's picture: now ",
                ratio_name(ratio),
                if ratio == settings::Ratio::Wide { ", the console's own." } else { "." },
                "\n\nChoose to go to the next: 16:9, 16:10, 4:3, 21:9, 32:9. A screen or window of another shape shows \
                 black bars. The menus and the HUD follow the shape, the HUD to the screen's edges; 4:3 is the console's \
                 on a 4:3 TV. The videos show whole, between black bars on any shape but 16:9. On 16:10 and 4:3 the menus' full-screen \
                 pictures fill the screen, their sides cut; on 21:9 and 32:9 they are cut above and below, and a \
                 multiplayer map's loading picture shows whole, between black bars.",
                NEXT_START
            ),
        ));
        let resolution = settings::current_resolution();
        let sizes = settings::resolutions(ratio).iter().map(resolution_name).collect::<Vec<_>>().join(", ");
        let name = resolution_name(resolution);
        let consoles = resolution.width == 1280 && resolution.height == 720 && resolution.scale == 1;
        entries.push(Entry::new(
            Action::Resolution,
            cat!("RESOLUTION ", name),
            "RESOLUTION",
            cat!(
                "The size the game draws at, whatever the window's: now ",
                name,
                if consoles { ", the console's own." } else { "." },
                " Left and right change it: ",
                sizes,
                ".\n\nA larger one is sharper and needs a faster graphics card. \
                 The best is the screen's own: a smaller one is enlarged to fit it, a larger one made smaller.",
                NEXT_START
            ),
        ));
        let stretch = settings::stretch();
        entries.push(Entry::new(
            Action::Stretch,
            cat!("STRETCH ", if stretch { "ON" } else { "OFF" }),
            "STRETCH",
            cat!(
                "What a screen or window of another shape than the picture shows: now ",
                if stretch {
                    "the picture stretched to fill it."
                } else {
                    "the picture at its own shape, between black bars."
                },
                "\n\nChoose to switch it. Stretching suits a TV that is sent a widescreen picture and shows it at 4:3, \
                 as a CRT TV can: with ASPECT RATIO at 4:3, the picture then fills it at its right shape. \
                 On a screen of the picture's own shape, it changes nothing.",
                NEXT_START
            ),
        ));
        let msaa = settings::msaa();
        entries.push(Entry::new(
            Action::Antialiasing,
            cat!("ANTIALIASING ", if msaa != 0 { format!("{msaa}X") } else { "OFF".into() }),
            "ANTIALIASING",
            cat!(
                "How smooth the edges of what the game draws are: now ",
                if msaa == 2 {
                    "2x, the console's own.".to_string()
                } else if msaa != 0 {
                    format!("{msaa}x, where the console's is 2x.")
                } else {
                    "off, with jagged edges.".to_string()
                },
                " Left and right change it: off, 2x, 4x, 8x.\n\nMore is smoother and needs a faster graphics card; a graphics card \
                 that can't draw as many uses the most it can. Off is the fastest.",
                NEXT_START
            ),
        ));
        let filtering = settings::anisotropy();
        entries.push(Entry::new(
            Action::Anisotropy,
            cat!("ANISOTROPY ", if filtering > 1 { format!("{filtering}X") } else { "CONSOLE".into() }),
            "ANISOTROPIC FILTERING",
            cat!(
                "How sharp the ground, walls and roads stay as they go into the distance: now ",
                if filtering > 1 {
                    format!("{filtering}x.")
                } else {
                    "the console's own, 1x to 4x as each surface asks.".to_string()
                },
                " Left and right change it: console, 2x, 4x, 8x, 16x.\n\nMore is sharper at a slant, and costs little on most \
                 graphics cards. 16x is the PC game's highest.",
                NEXT_START
            ),
        ));
        // RESOLUTION draws the shadow maps at its own scale already, and the game takes
        // the larger of the two.
        let shadows = settings::shadow_scale();
        let drawn = shadows.max(resolution.scale);
        entries.push(Entry::new(
            Action::Shadows,
            cat!("SHADOWS ", if shadows > 1 { format!("{shadows}X") } else { "CONSOLE".into() }),
            "SHADOW RESOLUTION",
            cat!(
                "How sharp the edges of shadows are: now ",
                if drawn > 1 {
                    cat!(
                        "the shadow maps are drawn at ",
                        number(drawn),
                        "x the console's size",
                        if drawn > shadows { cat!(", as RESOLUTION ", name, " draws them.") } else { b".".to_vec() }
                    )
                } else {
                    b"the console's own.".to_vec()
                },
                " Left and right change it: console, 2x, 3x, 4x.\n\nMore makes shadows less jagged and needs a faster \
                 graphics card with more memory. A larger RESOLUTION draws them larger too, and the game takes the larger \
                 of the two. The PC game's are the console's size.",
                NEXT_START
            ),
        ));
        let limit = settings::fps_limit();
        let l = self.fps_limits;
        entries.push(Entry::new(
            Action::FpsLimit,
            cat!("FPS LIMIT ", if limit != 0 { number(limit) } else { "NONE".into() }),
            "FPS LIMIT",
            cat!(
                "How many frames a second the game draws at most: now ",
                if limit == settings::CONSOLE_FPS {
                    "60, the console's own.".to_string()
                } else if limit != 0 {
                    format!("{limit}.")
                } else {
                    "as many as the computer manages.".to_string()
                },
                "\n\nChoose to go to the next: ",
                format!("{}, {}, {}, none. This screen shows {} pictures a second.", l[0], l[1], l[2], self.screen_fps),
                " More than 60 makes the game answer the controller sooner, and looks smoother on a screen that shows more. It needs a faster \
                 computer, and the game was made for 60: if something misbehaves, go back to it.",
                NEXT_START
            ),
        ));
        let fov = settings::fov();
        entries.push(Entry::new(
            Action::Fov,
            cat!("FOV ", number(fov)),
            "FIELD OF VIEW",
            cat!(
                "How wide the game's view is: now ",
                number(fov),
                if fov == settings::CONSOLE_FOV { ", the console's own." } else { ", where the console's is 65." },
                "\n\nWider shows more and needs a faster computer."
            ),
        ));
        let voice = settings::current_voice();
        let mut chat = Entry::new(
            Action::NextVoice,
            cat!("VOICE CHAT ", voice_name(voice)),
            "VOICE CHAT",
            cat!(voice_text(voice), " It applies from the next time the multiplayer is started."),
        );
        chat.shown.rule_above = true;
        entries.push(chat);
        entries.push(self.microphone_entry());
        let mut back = Entry::new(Action::Back, "BACK", "", "");
        back.shown.rule_above = true;
        entries.push(back);
        entries
    }

    // MICROPHONE: which recording device voice chat uses, and, while chosen, its level.
    fn microphone_entry(&self) -> Entry {
        let kept = settings::voice_device();
        let listed = kept.as_ref().is_none_or(|name| self.microphones.contains(name));
        // In the list, a name without the words every device's name starts with (often
        // the sound card's), cut when still long; the text gives it whole.
        let shared = shared_words(&self.microphones);
        let short = |name: &[u8]| -> Vec<u8> {
            let prefix = self.microphones.first().map_or(&[][..], |first| &first[..shared]);
            let cut = if name.starts_with(prefix) && name.len() > shared { &name[shared..] } else { name };
            let upper = cut.to_ascii_uppercase();
            const LONGEST: usize = 20;
            if upper.len() > LONGEST { cat!(&upper[..LONGEST - 3], "...") } else { upper }
        };
        let now = match &kept {
            None => b"the system's default".to_vec(),
            Some(name) if listed => name.clone(),
            Some(name) => cat!(name, ", which is not plugged in: the game uses the default one"),
        };
        let others = self.microphones.iter().fold(b"DEFAULT".to_vec(), |all, name| cat!(all, ", ", name));
        let opened = match &self.meter {
            Some((_, Err(reason))) => cat!("\n\nIt cannot be opened: ", reason, "."),
            _ => b"\n\nWhile this entry is chosen, the bar shows what it hears: speak to see it move.".to_vec(),
        };
        let privacy: &str = if cfg!(windows) {
            " If it stays still, Windows' Settings, Privacy & security, Microphone must let desktop apps use it."
        } else {
            ""
        };
        Entry::new(
            Action::NextMicrophone,
            cat!("MICROPHONE ", kept.as_deref().map_or(b"DEFAULT".to_vec(), short)),
            "MICROPHONE",
            cat!(
                "The microphone voice chat records: now ",
                now,
                ".\n\nChoose to go to the next: ",
                others,
                ".",
                opened,
                privacy,
                " It applies from the next time the multiplayer is started."
            ),
        )
    }

    // The quick setup after the first install: the picture, then the network and voice chat.
    fn quick_setup_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        if self.setup_step == 1 {
            const HEADING: &str = "QUICK SETUP 1 OF 2: THE PICTURE";
            let fullscreen = settings::fullscreen();
            let ratio = settings::aspect_ratio();
            let resolution = resolution_name(settings::current_resolution());
            let (width, height) = self.setup_screen;
            let picked = cat!(
                "Your screen is ",
                number(width),
                "x",
                number(height),
                ". The game starts ",
                if fullscreen { "fullscreen" } else { "in a window" },
                ", drawn at ",
                resolution,
                " in ",
                ratio_name(ratio),
                ".\n\n"
            );
            const LATER: &str = "\n\nGRAPHICS & AUDIO has larger resolutions, which are sharper and need a faster graphics \
                                 card, and the rest: antialiasing, shadows, the frame rate and the field of view. \
                                 While playing, F8 switches between fullscreen and a window.";
            entries.push(Entry::new(
                Action::Fullscreen,
                cat!("FULLSCREEN ", if fullscreen { "ON" } else { "OFF" }),
                HEADING,
                cat!(picked, "Choose to switch between fullscreen and a window.", LATER),
            ));
            entries.push(Entry::new(
                Action::AspectRatio,
                cat!("ASPECT RATIO ", ratio_name(ratio)),
                HEADING,
                cat!(picked, "Choose to go to the next shape: 16:9, 16:10, 4:3, 21:9, 32:9.", LATER),
            ));
            entries.push(Entry::new(
                Action::Resolution,
                cat!("RESOLUTION ", resolution),
                HEADING,
                cat!(picked, "Left and right change it.", LATER),
            ));
            let mut next = Entry::new(Action::SetupNext, "NEXT", HEADING, cat!(picked, "Next: playing online.", LATER));
            next.shown.rule_above = true;
            entries.push(next);
            entries.push(Entry::new(
                Action::SetupSkip,
                "SKIP SETUP",
                HEADING,
                "Keeps the console's picture, 1280x720 in a window, plays the multiplayer on this computer only and \
                 leaves the microphone off.\n\nGRAPHICS & AUDIO and NETWORK change them any time.",
            ));
            return entries;
        }
        const HEADING: &str = "QUICK SETUP 2 OF 2: ONLINE AND VOICE CHAT";
        let network = settings::current_network();
        let about: &str = match network {
            settings::Network::None => {
                "NONE: the multiplayer plays on this computer only, in split screen. Nothing goes online."
            }
            settings::Network::Lan => "LAN: SYSTEM LINK finds the games on your home network.",
            settings::Network::Server => {
                "SERVER: a server someone runs for their group, where everyone on it plays together and FIND GAME \
                 finds public matches. Type its address and password under NETWORK."
            }
            settings::Network::Steam => {
                "STEAM: friends join through Steam invites, and FIND GAME finds public matches. Steam must be \
                 running; anyone on Steam can join the games you host."
            }
        };
        entries.push(Entry::new(
            Action::NextNetwork,
            cat!("NETWORK ", network_name(network)),
            HEADING,
            cat!(
                about,
                "\n\nChoose to go to the next: NONE, LAN, SERVER, STEAM. Everyone plays on the same one to meet. \
                 NETWORK changes it any time."
            ),
        ));
        let voice = settings::current_voice();
        entries.push(Entry::new(
            Action::NextVoice,
            cat!("VOICE CHAT ", voice_name(voice)),
            HEADING,
            cat!(voice_text(voice), " GRAPHICS & AUDIO changes it any time."),
        ));
        let mut done = Entry::new(
            Action::SetupDone,
            "DONE",
            HEADING,
            cat!(
                "The multiplayer plays on ",
                network_name(network),
                match voice {
                    settings::Voice::Off => ", with voice chat off",
                    settings::Voice::Open => ", with an open mic",
                    settings::Voice::Push => ", with push to talk on T",
                },
                ". The game's shaders are compiled next, once, and then it is ready to play."
            ),
        );
        done.shown.rule_above = true;
        debug_assert_eq!(entries.len(), SETUP_DONE as usize);
        entries.push(done);
        if self.setup_has_picture() {
            entries.push(Entry::new(Action::SetupBack, "BACK", HEADING, "Back to the picture."));
        }
        entries
    }

    // The network screen.
    fn network_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        let network = settings::current_network();
        let about: &str = match network {
            settings::Network::None => "The multiplayer plays on this computer only.",
            settings::Network::Lan => "SYSTEM LINK finds the games on your local network.",
            settings::Network::Server => {
                "Everyone on the same server plays together, wherever they are. Whoever runs it gives you its \
                 address and password, below. Anyone on it can join your games: play only with people you trust."
            }
            settings::Network::Steam => {
                "Plays through the Steam you run, as Spacewar; anyone on Steam can join your games. Without \
                 Steam running, it plays as LAN."
            }
        };
        entries.push(Entry::new(
            Action::NextNetwork,
            cat!("NETWORK ", network_name(network)),
            "NETWORK",
            cat!(
                about,
                "\n\nPlayers only meet on the same network mode. Restart the multiplayer for it to \
                 take effect."
            ),
        ));
        let server = network == settings::Network::Server;
        if !server {
            let mut back = Entry::new(Action::Back, "BACK", "", "");
            back.shown.rule_above = true;
            entries.push(back);
            return entries;
        }
        let typing_server = self.typing && self.field == Field::Server;
        let typing_password = self.typing && self.field == Field::Password;
        let address = settings::server();
        entries.push(Entry::new(
            Action::ServerAddress,
            cat!("SERVER ", if address.is_empty() { &b"NONE"[..] } else { &address[..] }),
            "SERVER",
            if typing_server {
                cat!("Address: ", self.typed, "_\n\nCTRL+V pastes. ENTER keeps it, ESC leaves it as it was.")
            } else {
                cat!(
                    "The server's address, such as mw2.example.com or mw2.example.com:3074: now ",
                    if address.is_empty() { b"none.".to_vec() } else { cat!(address, ".") },
                    "\n\nChoose to type it."
                )
            },
        ));
        let password = settings::server_password();
        entries.push(Entry::new(
            Action::ServerPassword,
            cat!("PASSWORD ", if password.is_empty() { "NONE" } else { "SET" }),
            "PASSWORD",
            if typing_password {
                cat!(
                    "Password: ",
                    vec![b'*'; self.typed.len()],
                    "_\n\nCTRL+V pastes. ENTER keeps it, ESC leaves it as it was."
                )
            } else {
                cat!(
                    "The password the server asks for: ",
                    if password.is_empty() { "none now." } else { "set." },
                    "\n\nChoose to type it; an empty one is none."
                )
            },
        ));
        let mut back = Entry::new(Action::Back, "BACK", "", "");
        back.shown.rule_above = true;
        entries.push(back);
        entries
    }

    // The maps screen.
    fn map_packs_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        if let Some(index) = self.pack_removing {
            let pack = &dlc::MAP_PACKS[index];
            let text = "Its files in the dlc folder beside the launcher are deleted, and its maps leave the game. \
                        The file you added it from stays where it is, and adding it again brings them back.";
            let heading = cat!("REMOVE THE ", upper(pack.name.as_bytes()), "?");
            let mut keep = Entry::new(Action::RemoveMapPackNo, "KEEP IT", "", text);
            let mut remove = Entry::new(Action::RemoveMapPackYes, "REMOVE", "", text);
            for entry in [&mut keep, &mut remove] {
                entry.heading = heading.clone();
            }
            remove.shown.rule_above = true;
            entries.push(keep);
            entries.push(remove);
            return entries;
        }
        for (index, action) in [(0, Action::MapPack1), (1, Action::MapPack2)] {
            let pack = &dlc::MAP_PACKS[index];
            let installed = dlc::installed(index).is_some();
            let mut entry = Entry::new(
                action,
                upper(pack.name.as_bytes()),
                "",
                cat!(
                    pack.maps,
                    ".\n\n",
                    if installed {
                        "Installed: its maps are in the multiplayer's private matches and system link. Choose to remove it: \
                         a question comes first."
                    } else {
                        "Not installed. Choose to add it from its file: the Xbox 360 package Modern Warfare 2's \
                         Marketplace downloaded, or a zip file holding it. Dropping the file on this window adds it too."
                    }
                ),
            );
            entry.shown.tag = if installed { b"INSTALLED".to_vec() } else { b"NOT INSTALLED".to_vec() };
            entries.push(entry);
        }
        let mut add = Entry::new(
            Action::AddMapPack,
            "ADD DLC",
            "ADD DLC",
            "Choose a DLC's file: the Xbox 360 package Modern Warfare 2's Marketplace downloaded, a file with a \
             long name of letters and digits, or a zip file holding it. The launcher takes its files out into the dlc \
             folder beside it, and the file you chose stays where it is. Dropping the file on this window adds it too.\n\n\
             The game finds its DLC as it starts: what is added while it runs is in it from the next start. Find Game \
             finds only players with the same DLC installed.",
        );
        add.shown.rule_above = true;
        entries.push(add);
        let mut back = Entry::new(Action::Back, "BACK", "", "");
        back.shown.rule_above = true;
        entries.push(back);
        entries
    }

    fn maps_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        let back = |entries: &mut Vec<Entry>| {
            let mut back = Entry::new(Action::Back, "BACK", "", "");
            back.shown.rule_above = true;
            entries.push(back);
        };
        if self.maps_warning {
            let warning = "The game's own maps are signed, and the multiplayer checks each one before it loads it: a file \
                           somebody changed is refused. A custom map is made by somebody else, and nothing checks it.\n\n\
                           A map is not only pictures and sounds. It holds scripts the game runs, and data the game reads \
                           as it is, trusting that nothing in it is wrong. A map made to do harm, or only a broken one, can \
                           crash the game or change how a match plays. At worst it can take the game over, and with it \
                           reach whatever your account on this computer can: your files and your network.\n\n\
                           Only add maps from people you trust, downloaded from where they published them. The game's own \
                           maps stay checked, and turning custom maps off again makes the game refuse the others.";
            entries.push(Entry::new(Action::CustomMapsCancel, "GO BACK", "BEFORE CUSTOM MAPS ARE ON", warning));
            let mut on = Entry::new(Action::CustomMapsOn, "TURN ON", "BEFORE CUSTOM MAPS ARE ON", warning);
            on.shown.rule_above = true;
            entries.push(on);
            return entries;
        }
        if self.map_removing && self.map_index < self.map_list.len() {
            let map = &self.map_list[self.map_index];
            let text = "The launcher's copy of it is deleted. The files you added it from stay where they are, \
                        and adding them again brings it back.";
            let heading = cat!("REMOVE ", upper(&map.longname), "?");
            let mut keep = Entry::new(Action::RemoveMapNo, "KEEP IT", "", text);
            let mut remove = Entry::new(Action::RemoveMapYes, "REMOVE", "", text);
            for entry in [&mut keep, &mut remove] {
                entry.heading = heading.clone();
                entry.picture = utf8(&map.picture);
            }
            remove.shown.rule_above = true;
            entries.push(keep);
            entries.push(remove);
            return entries;
        }
        let on = settings::custom_maps();
        entries.push(Entry::new(
            Action::CustomMaps,
            cat!("CUSTOM MAPS ", if on { "ON" } else { "OFF" }),
            "CUSTOM MAPS",
            cat!(
                "Whether the multiplayer loads maps other people made, such as maps converted from the PC \
                 game: now ",
                if on { "it does." } else { "it loads only the game's own." },
                "\n\nChoose to switch it",
                if on { "." } else { ": a warning comes first, about what a map from somebody else can do." },
                "\n\nIt applies to the multiplayer from the next time it is started."
            ),
        ));
        {
            let game = maps::pc_game();
            let empty = game.as_os_str().is_empty();
            entries.push(Entry::new(
                Action::PcGame,
                cat!("PC GAME ", if empty { "NONE" } else { "SET" }),
                "PC GAME",
                cat!(
                    "Maps made for the PC game often use pictures and sounds of the PC game's own maps without \
                     carrying them, as every PC player has them. When you have the PC game too (Call of Duty: Modern \
                     Warfare 2 on Steam), a map added here takes them from it; without it, plain ones stand in: \
                     magenta for a picture, silence for a sound.\n\n",
                    if !empty {
                        cat!("The PC game's files used: ", utf8(&game), ".")
                    } else if settings::pc_game().is_some() {
                        b"None is used: MW2_PC_GAME is left empty in the .env file beside the launcher.".to_vec()
                    } else {
                        b"No copy of the PC game was found in Steam's folders.".to_vec()
                    },
                    "\n\nChoose to pick the folder of another copy, the one with main in it."
                ),
            ));
        }
        entries.push(Entry::new(
            Action::AddMap,
            "ADD MAP",
            "ADD MAP",
            cat!(
                "Choose one of the map's files: its others, <map>.ff, <map>_load.ff, <map>.iwd and, if it has one, \
                 <map>.arena, are taken from the same folder. A map made for the PC game (IW4x) is converted for the Xbox 360, which takes a minute or \
                 so; one converted already is added as it is. The .iwd gives its pictures, and its picture here; \
                 what the map takes from the PC game itself comes from PC GAME. The launcher keeps a copy of the map: \
                 the files you chose stay where they are.\n\n\
                 The game has room for ",
                number(maps::IN_GAME),
                " custom maps. A map added while it has them \
                 waits in the maps folder beside the launcher until another is taken out."
            ),
        ));
        if self.map_list.is_empty() {
            back(&mut entries);
            return entries;
        }

        // One map at a time, and what can be done with it.
        let map = &self.map_list[self.map_index.min(self.map_list.len() - 1)];
        let in_game = maps::in_game(&self.map_list);
        let mut about: Vec<u8> = if map.description.is_empty() { Vec::new() } else { cat!(map.description, "\n\n") };
        about.extend_from_slice(if map.in_game {
            if on {
                &b"In the game: in a private match, GAME SETUP, the map, then BONUS MAPS."[..]
            } else {
                b"In the game, once custom maps are on."
            }
        } else {
            b"Not in the game: its files wait in the maps folder beside the launcher."
        });
        about = cat!(about, "\n", number(in_game), " of the game's ", number(maps::IN_GAME), " places are taken.");
        let heading = upper(&map.longname);
        let mut pick = Entry::new(Action::NextMap, heading.clone(), "", about.clone());
        pick.shown.tag = cat!(number(self.map_index + 1), " OF ", number(self.map_list.len()));
        pick.shown.rule_above = true;
        let mut place = Entry::new(
            Action::MapInGame,
            cat!("IN THE GAME ", if map.in_game { "YES" } else { "NO" }),
            "",
            cat!(
                about,
                "\n\nChoose to ",
                if map.in_game {
                    b"take it out of the game. Its files are kept.".to_vec()
                } else if in_game >= maps::IN_GAME {
                    cat!(
                        "put it in the game: first take another out, the game has room for ",
                        number(maps::IN_GAME),
                        "."
                    )
                } else {
                    b"put it in the game.".to_vec()
                }
            ),
        );
        let mut remove = Entry::new(
            Action::RemoveMap,
            "REMOVE",
            "",
            "Deletes the launcher's copy of the map. The files you added it from stay \
             where they are. A question comes first.",
        );
        for entry in [&mut pick, &mut place, &mut remove] {
            entry.heading = heading.clone();
            entry.picture = utf8(&map.picture);
        }
        entries.push(pick);
        entries.push(place);
        entries.push(remove);
        back(&mut entries);
        entries
    }

    // The mods screen.
    fn mods_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        let back = |entries: &mut Vec<Entry>| {
            let mut back = Entry::new(Action::Back, "BACK", "", "");
            back.shown.rule_above = true;
            entries.push(back);
        };
        if self.mods_warning.is_some() {
            let warning = "A mod is made by somebody else, and nothing checks it. It can hold scripts the game runs and \
                           data the game reads as it is, trusting that nothing in it is wrong: unlike the game's own \
                           files, which are signed, a mod's are loaded without a check. A mod made to do harm, or only a \
                           broken one, can crash the game or change how it plays. At worst it can take the game over, \
                           and with it reach whatever your account on this computer can: your files and your network.\n\n\
                           Only add mods from people you trust, downloaded from where they published them. A mod that is \
                           off is not loaded.";
            entries.push(Entry::new(Action::ModsWarningCancel, "GO BACK", "BEFORE ADDING A MOD", warning));
            let mut on = Entry::new(Action::ModsWarningOn, "ADD IT", "BEFORE ADDING A MOD", warning);
            on.shown.rule_above = true;
            entries.push(on);
            return entries;
        }
        if self.mod_removing && self.mod_index < self.mod_list.len() {
            let m = &self.mod_list[self.mod_index];
            let text = "Its folder in the mods folder beside the launcher is deleted.";
            let heading = cat!("REMOVE ", upper(&m.name), "?");
            let mut keep = Entry::new(Action::RemoveModNo, "KEEP IT", "", text);
            let mut remove = Entry::new(Action::RemoveModYes, "REMOVE", "", text);
            for entry in [&mut keep, &mut remove] {
                entry.heading = heading.clone();
            }
            remove.shown.rule_above = true;
            entries.push(keep);
            entries.push(remove);
            return entries;
        }
        if self.browsing && !self.listed.is_empty() {
            return self.browse_entries();
        }
        entries.push(Entry::new(
            Action::BrowseMods,
            "BROWSE",
            "BROWSE",
            "The mods the MW2 Recompiled project has looked at and lists, downloaded from its list of mods: one at a \
             time, what each does, and INSTALL.",
        ));
        let mut file = Entry::new(
            Action::AddModFile,
            "ADD FROM FILE",
            "ADD FROM FILE",
            "Choose the mod's zip file, or drop it on this window. The launcher unpacks it into the mods folder \
             beside it, in a folder named after the mod, and enables it for both games; the zip file stays where it is. A mod \
             of the same name is replaced by it.",
        );
        file.shown.rule_above = true;
        entries.push(file);
        let typing = self.typing && self.field == Field::ModUrl;
        entries.push(Entry::new(
            Action::AddModUrl,
            "ADD FROM WEB ADDRESS",
            "ADD FROM WEB ADDRESS",
            if typing {
                cat!("Address: ", self.typed, "_\n\nCTRL+V pastes. ENTER downloads it, ESC leaves it.")
            } else {
                b"Type or paste the web address of the mod's zip file, such as https://example.com/mod.zip, and the \
                  launcher downloads it and adds it as ADD FROM FILE does."
                    .to_vec()
            },
        ));
        if self.mod_list.is_empty() {
            back(&mut entries);
            return entries;
        }

        // One mod at a time, and what can be done with it.
        let m = &self.mod_list[self.mod_index.min(self.mod_list.len() - 1)];
        let on_count = self.mod_list.iter().filter(|m| m.game.is_some()).count();
        let mut about = Vec::new();
        for (lines, title) in [(m.campaign_settings, "the campaign"), (m.multiplayer_settings, "the multiplayer")] {
            if lines != 0 {
                about = cat!(
                    about,
                    "Settings for ",
                    title,
                    ": ",
                    number(lines),
                    if lines == 1 { " line" } else { " lines" },
                    ".\n"
                );
            }
        }
        if !m.files.is_empty() {
            let shown: Vec<&[u8]> = m.files.iter().take(6).map(Vec::as_slice).collect();
            about = cat!(
                about,
                "Files in place of the game's: ",
                shown.join(&b", "[..]),
                if m.files.len() > 6 { cat!(" and ", number(m.files.len() - 6), " more") } else { Vec::new() },
                ".\n"
            );
        }
        if about.is_empty() {
            about = b"Its folder holds nothing the game loads.\n".to_vec();
        }
        // What its mod.toml says, a curated mod's.
        if !m.about.version.is_empty() {
            about = cat!("Version ", m.about.version, ".\n", about);
        }
        if !m.about.description.is_empty() {
            about = cat!(m.about.description, "\n\n", about);
        }
        if m.needs_newer() {
            about = cat!(about, mods::needs_text(&m.about), "\n");
        }
        about = cat!(
            about,
            "\n",
            match m.game {
                Some(game) if on_count > 1 => cat!(
                    "Enabled for ",
                    game_name(game),
                    ", ",
                    number(m.order),
                    " of ",
                    number(on_count),
                    " enabled: a mod later in that order decides over an earlier one."
                ),
                Some(game) => cat!("Enabled for ", game_name(game), "."),
                None => b"Disabled: neither game loads it.".to_vec(),
            },
            " A change applies from the next time the game is started.\n\nOnline, with mods enabled, you only play \
             with people who have the same mods enabled."
        );
        let heading = upper(&m.name);
        let mut pick = Entry::new(Action::NextMod, heading.clone(), "", about.clone());
        pick.shown.tag = cat!(number(self.mod_index + 1), " OF ", number(self.mod_list.len()));
        pick.shown.rule_above = true;
        let place = Entry::new(
            Action::ModOn,
            if m.game.is_none() && m.needs_newer() {
                cat!("NEEDS ", mw2_launcher::shown(&String::from_utf8_lossy(&m.about.min_version)))
            } else {
                game_label(m.game).as_bytes().to_vec()
            },
            "",
            cat!(
                about,
                "\n\nChoose to ",
                match next_game(m.game, m.made_for()) {
                    Some(_) if m.game.is_none() && m.needs_newer() => b"see why it cannot be enabled.".to_vec(),
                    Some(game) if m.game.is_none() =>
                        cat!("enable it for ", game_name(game), ", after the others that are enabled."),
                    Some(game) => cat!("enable it for ", game_name(game), " instead."),
                    None => b"disable it.".to_vec(),
                }
            ),
        );
        let remove = Entry::new(
            Action::RemoveMod,
            "REMOVE",
            "",
            "Deletes the mod's folder in the mods folder beside the launcher. A question comes first.",
        );
        entries.push(pick);
        entries.push(place);
        entries.push(remove);
        for entry in entries.iter_mut().rev().take(3) {
            entry.heading = heading.clone();
        }
        back(&mut entries);
        entries
    }

    // BROWSE: the curated mods, one at a time, and INSTALL.
    fn browse_entries(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        let listed = &self.listed[self.listed_index.min(self.listed.len() - 1)];
        let about = &listed.about;
        let installed = self.mod_list.iter().find(|m| m.name == listed.name);
        let mut text = about.description.clone();
        let game = match about.game.as_slice() {
            b"campaign" => "For the campaign and Special Ops.",
            b"multiplayer" => "For the multiplayer.",
            b"both" => "For the campaign, Special Ops and the multiplayer.",
            _ => "",
        };
        let mut facts = game.as_bytes().to_vec();
        if !about.version.is_empty() {
            facts = cat!(facts, if facts.is_empty() { "" } else { " " }, "Version ", about.version, ".");
        }
        if !about.author.is_empty() {
            facts = cat!(facts, if facts.is_empty() { "" } else { " " }, "By ", about.author, ".");
        }
        if !facts.is_empty() {
            text = cat!(text, if text.is_empty() { "" } else { "\n\n" }, facts);
        }
        let same = installed.is_some_and(|m| m.about.version == about.version);
        let state = match installed {
            None => b"Not installed.".to_vec(),
            Some(m) if same => match m.game {
                Some(game) => cat!("Installed, enabled for ", game_name(game), "."),
                None => b"Installed, disabled.".to_vec(),
            },
            Some(m) if m.about.version.is_empty() => b"A mod of that name is installed, of no version.".to_vec(),
            Some(m) => cat!("Installed: version ", m.about.version, "."),
        };
        text = cat!(text, "\n\n", state);
        let too_new = mods::needs_newer(about);
        if too_new {
            text = cat!(text, " ", mods::needs_text(about));
        }
        let heading = upper(if about.title.is_empty() { &listed.name } else { &about.title });
        let mut pick = Entry::new(Action::NextListed, heading.clone(), heading.clone(), text.clone());
        pick.shown.tag = cat!(number(self.listed_index + 1), " OF ", number(self.listed.len()));
        let needs = format!("NEEDS {}", mw2_launcher::shown(&String::from_utf8_lossy(&about.min_version)));
        let (label, does) = match installed {
            _ if too_new => (needs.as_str(), "It cannot be installed on this version."),
            None => (
                "INSTALL",
                "Downloads it, checks that it is the archive the list names, and adds it to the mods folder beside \
                 the launcher, enabled for the game it is for.",
            ),
            Some(_) if same => ("INSTALL AGAIN", "Downloads it again in place of the one installed."),
            Some(_) => (
                "UPDATE",
                "Downloads this version in place of the one installed, which stays enabled or disabled as it is.",
            ),
        };
        let install = Entry::new(Action::InstallListed, label, heading, cat!(text, "\n\n", does));
        entries.push(pick);
        entries.push(install);
        let mut back = Entry::new(Action::BrowseBack, "BACK", "", "");
        back.shown.rule_above = true;
        entries.push(back);
        entries
    }

    // A file the dialog returned, or one dropped on the window.
    fn take(&mut self, for_action: Action, path: &[u8], paths: &[Vec<u8>]) {
        if self.job.is_some() {
            return;
        }
        if for_action == Action::AddMap {
            let files: Vec<PathBuf> = paths.iter().map(|file| path_of(file)).collect();
            if files.is_empty() {
                return;
            }
            self.message_focus = self.focus;
            if maps::converts(&files) {
                // A map made for the PC game is converted first: a minute or so.
                self.message.clear();
                self.job = Some(add_map_job(files, true));
                return;
            }
            let mut said = std::mem::take(&mut self.message);
            self.message_is_error = maps::add(&files, &mut said, None, Path::new("")) != maps::Added::All;
            self.message = said;
            self.read_maps();
            return;
        }
        if path.is_empty() {
            return;
        }
        if for_action == Action::AddModFile {
            self.add_mod(ModsNext::Source(ModSource::File(path_of(path))));
            return;
        }
        if for_action == Action::AddMapPack {
            self.add_map_pack(path_of(path));
            return;
        }
        if for_action == Action::PcGame {
            self.message_focus = self.focus;
            let mut said = std::mem::take(&mut self.message);
            self.message_is_error = !maps::set_pc_game(&path_of(path), &mut said);
            self.message = said;
            return;
        }
        if for_action == Action::ChooseUpdate {
            let disc = if self.state == State::NeedsUpdate { PathBuf::new() } else { self.disc.clone() };
            self.install(disc, path_of(path));
        } else {
            self.disc = path_of(path);
            self.install(self.disc.clone(), PathBuf::new());
        }
    }

    fn poll(&mut self) {
        let mut taken: Option<(Action, Vec<u8>, Vec<Vec<u8>>)> = None;
        {
            let mut p = lock(&self.picked);
            if p.answered {
                p.answered = false;
                self.dialog_open = false;
                let for_action = p.for_action.unwrap_or(Action::None);
                taken = Some((for_action, p.path.clone(), p.paths.clone()));
                if p.failed {
                    // SAFETY: SDL's own string.
                    let error = unsafe { CStr::from_ptr(sdl::SDL_GetError()) }.to_bytes().to_vec();
                    self.message = cat!(
                        "No file dialog could be opened (",
                        error,
                        ").",
                        match for_action {
                            Action::AddMap =>
                                " Copy the map's three files into the game folder beside the launcher instead.",
                            Action::AddModFile => " Drop the mod's zip file on this window instead.",
                            Action::AddMapPack => " Drop the DLC's file on this window instead.",
                            Action::PcGame =>
                                " Write MW2_PC_GAME=<the PC game's folder> in the .env file beside the launcher instead.",
                            _ =>
                                " Drop the file on this window, or install from a terminal:\nmw2-launcher --install path/to/disc.iso",
                        }
                    );
                    self.message_is_error = true;
                    self.message_focus = self.focus;
                }
            }
        }
        if let Some((for_action, path, paths)) = taken
            && for_action != Action::None
        {
            self.take(for_action, &path, &paths);
        }

        // Two seconds in, the game has had time to appear among the processes; the title
        // one starts from its menus is running before it ends itself.
        if self.recording && self.game_checked.elapsed() > Duration::from_secs(1) {
            self.game_checked = Instant::now();
            if self.game_checked.duration_since(self.recording_since) > Duration::from_secs(2) && !play::game_running()
            {
                self.finish_report();
            }
        }

        if self.profile_screen && self.game_checked.elapsed() > Duration::from_secs(1) {
            let was = self.game_running;
            self.game_running = play::game_running();
            self.game_checked = Instant::now();
            // It has ended and written its files: read them again.
            if was && !self.game_running {
                self.read_profile();
            }
        }

        if self.job.as_ref().is_some_and(|job| job.finished() && job.kind == JobKind::Compile) {
            let mut job = self.job.take().unwrap();
            let ended = job.join();
            let result = ended.compiled;
            let compiling = job.compile.checked.load(Ordering::SeqCst);
            let then = job.then;
            // CANCEL pressed while the look was taken: the game is not started even when
            // the look found every shader compiled before it saw the press.
            let stopped = job.compile.cancel.load(Ordering::SeqCst);
            drop(job);
            self.focus_placed = false;
            // A card a newer driver would help is warned of at every start; any other
            // only when the shaders are looked at anew.
            let warn = result.no_libraries && (!result.current || driver::warn_every_start(&result.card));
            if result.ok {
                if warn {
                    self.message = cat!(
                        "The graphics driver for ",
                        result.device,
                        " cannot prepare the game's shaders ahead, so the game may stutter. A newer driver usually can."
                    );
                } else if !result.current {
                    self.message = b"Every shader of the game is compiled for this computer.".to_vec();
                }
                self.message_is_error = false;
                // Asked first: the start goes on past the question, or not.
                if then == Action::None || stopped {
                } else if warn {
                    self.message.clear();
                    self.driver_warned = then;
                    self.driver_device = result.device_id.clone();
                    self.driver_card = result.card.clone();
                } else {
                    self.launch(then, &result.device_id);
                }
            } else if result.cancelled && !compiling {
                self.message.clear(); // the start was cancelled before any compiling
            } else if result.cancelled {
                self.message = if then == Action::None {
                    b"The shaders were not compiled. The game compiles them before it is played.".to_vec()
                } else {
                    b"The shaders were not compiled, so the game was not started: it is \
                      played only with all of them compiled."
                        .to_vec()
                };
                self.message_is_error = true;
            } else {
                self.message = cat!("The shaders could not be compiled, so the game cannot be played: ", result.error);
                self.message_is_error = true;
            }
            // A game that started this launcher for its shaders left it what the game before
            // it handed on: the level to start and its log to go on with. They are for the
            // start this pass ends in, or the one the question about the driver ends in, and
            // not for a game the player starts from the window later.
            if !self.quit && self.driver_warned == Action::None {
                for name in [c"MW2_LAUNCH_DATA", c"MW2_LOG_APPEND"] {
                    // SAFETY: a C string; no job runs (the one that ended was joined), and
                    // nothing but this thread starts one or a game.
                    unsafe { sdl::SDL_unsetenv_unsafe(name.as_ptr()) };
                }
            }
        }

        if self.job.as_ref().is_some_and(|job| job.finished() && job.kind == JobKind::AddMap) {
            let ended = self.job.take().unwrap().join();
            self.message = ended.error;
            self.message_is_error = ended.result != Outcome::Done;
            self.read_maps();
            // Back on ADD MAP, which the message is shown on.
            self.focus = self.message_focus.max(0);
            self.focus_placed = true;
        }

        if self.job.as_ref().is_some_and(|job| job.finished() && job.kind == JobKind::AddMapPack) {
            let ended = self.job.take().unwrap().join();
            self.message = ended.error;
            self.message_is_error = ended.result == Outcome::Failed;
            self.focus = self.message_focus.max(0);
            self.focus_placed = true;
        }

        if self.job.as_ref().is_some_and(|job| job.finished() && job.kind == JobKind::BrowseMods) {
            let ended = self.job.take().unwrap().join();
            self.message_is_error = ended.result == Outcome::Failed;
            self.message = ended.error;
            if let Some(listed) = ended.listed {
                self.listed = listed;
                self.listed_index = 0;
                self.browsing = true;
                self.read_mods();
                self.focus = 0;
            } else {
                self.focus = self.message_focus.max(0);
            }
            self.focus_placed = true;
        }

        if self.job.as_ref().is_some_and(|job| job.finished() && job.kind == JobKind::AddMod) {
            let ended = self.job.take().unwrap().join();
            self.message = ended.error;
            self.message_is_error = ended.result == Outcome::Failed;
            self.read_mods();
            // A new mod is on, after the others; one updated keeps how it was (settle). Shown.
            if let Some(added) = ended.added {
                mods::settle(&added);
                self.read_mods();
                if let Some(at) = self.mod_list.iter().position(|m| m.name == added.name) {
                    self.mod_index = at;
                }
            }
            self.focus = self.message_focus.max(0);
            self.focus_placed = true;
        }

        if self.job.as_ref().is_some_and(|job| job.finished() && job.kind != JobKind::Install) {
            let mut job = self.job.take().unwrap();
            let ended = job.join();
            let result = ended.result;
            self.message_is_error = result == Outcome::Failed;
            if job.kind == JobKind::CheckUpdate {
                if let Some(release) = ended.release {
                    self.release = release;
                }
                self.newer = result == Outcome::Done;
                self.message = if self.newer {
                    Vec::new()
                } else if result == Outcome::Failed {
                    ended.error
                } else {
                    cat!("This is the newest version, ", mw2_launcher::current(), ".")
                };
            } else if result == Outcome::Done {
                // The new launcher takes over from here.
                if play::start(LAUNCHER, b"").is_ok() {
                    self.quit = true;
                } else {
                    self.message = b"The new version is installed. Start the launcher again.".to_vec();
                }
                self.newer = false;
            } else {
                self.message = if result == Outcome::Cancelled {
                    b"The update was stopped. Nothing was changed.".to_vec()
                } else {
                    ended.error
                };
            }
        }

        if self.job.as_ref().is_some_and(|job| job.finished()) {
            let ended = self.job.take().unwrap().join();
            let result = ended.result;
            self.needs_update_file = result == Outcome::NoUpdate;
            self.message_is_error = result == Outcome::Failed || result == Outcome::NoUpdate;
            self.message = match result {
                Outcome::Done => b"The game is installed.".to_vec(),
                Outcome::Cancelled => {
                    b"The install was stopped. Starting it again carries on where it left off.".to_vec()
                }
                _ => ended.error,
            };
            if self.needs_update_file {
                self.message = cat!(
                    self.message,
                    "\n\nDownload it yourself from\n",
                    setup::update_address(),
                    "\nthen choose the file with CHOOSE UPDATE FILE."
                );
            }
            self.state = setup::state();
            sound::load();
            self.focus_placed = false;
            // Then every shader of the game, while the player is here, past the quick setup
            // after a first install: the resolution it picks is one the shaders are
            // compiled for.
            if result == Outcome::Done && self.first_install && self.playable() {
                self.start_quick_setup();
            } else if result == Outcome::Done {
                self.compile(Action::None, Vec::new());
            }
        }
    }

    // A look at the compiled shaders that finds them up to date is over in a moment: the
    // screen stays as it was meanwhile, unless it starts a game.
    fn job_shown(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.kind != JobKind::Compile || job.compile.checked.load(Ordering::SeqCst))
    }
    // A start the player asked for, while that look is taken: said at once, so that the
    // press is seen to have done something.
    fn starting(&self) -> bool {
        self.job.as_ref().is_some_and(|job| {
            job.kind == JobKind::Compile && !job.compile.checked.load(Ordering::SeqCst) && job.then != Action::None
        })
    }
    fn starts_campaign(&self) -> bool {
        let then = self.job.as_ref().map_or(Action::None, |job| job.then);
        then == Action::PlayCampaign || then == Action::ReportCampaign
    }

    fn entries(&self) -> Vec<Entry> {
        if self.pending_report {
            // The launcher was ended with the game, as Steam's "Exit game" does.
            let text = "The game was recorded for a bug report, and the report was not sent. Send it now?\n\n\
                        YES makes the report and opens the page to send it on. NO throws the recording away.";
            return vec![
                Entry::new(Action::SendPending, "YES", "A BUG REPORT WASN'T SENT", text),
                Entry::new(Action::DiscardPending, "NO", "A BUG REPORT WASN'T SENT", text),
            ];
        }
        if self.driver_warned != Action::None {
            let mut text = cat!(
                "The graphics driver for ",
                self.driver_card.name,
                " cannot prepare the game's shaders \
                 before it is played. The game then prepares each one the first time it is needed, \
                 and stutters while it does.\n\n"
            );
            let page = driver::download_page(&self.driver_card);
            let heading = if driver::no_newer_driver(&self.driver_card) {
                text.extend_from_slice(b"No driver for this graphics card can, so the game stutters on it.");
                "YOUR GRAPHICS CARD IS TOO OLD"
            } else {
                text.extend_from_slice(if page.is_some() {
                    b"A newer driver from the maker of your graphics card can. Download it and install it, \
                      then start the game again."
                } else {
                    b"A newer driver from the maker of your graphics card usually can. Install it, then \
                      start the game again."
                });
                "UPDATE YOUR GRAPHICS DRIVER"
            };
            let mut entries = vec![Entry::new(Action::DriverBack, "GO BACK", heading, text.clone())];
            if page.is_some() {
                entries.push(Entry::new(Action::DriverPage, "DOWNLOAD A NEWER DRIVER", heading, text.clone()));
            }
            let mut anyway = Entry::new(Action::PlayAnyway, "PLAY ANYWAY", heading, text);
            anyway.shown.rule_above = true;
            entries.push(anyway);
            return entries;
        }
        let mut entries: Vec<Entry> = Vec::with_capacity(MOST_ENTRIES);
        let add = |entries: &mut Vec<Entry>, action, label: &str, enabled: bool, heading: &str, text: Vec<u8>| {
            let mut entry = Entry::new(if enabled { action } else { Action::None }, label, heading, text);
            entry.shown.enabled = enabled;
            entries.push(entry);
            entries.len() - 1
        };
        if self.starting() {
            let campaign = self.starts_campaign();
            add(
                &mut entries,
                Action::Cancel,
                "CANCEL",
                true,
                if campaign { "CAMPAIGN" } else { "MULTIPLAYER" },
                if campaign { b"Starting the campaign...".to_vec() } else { b"Starting the multiplayer...".to_vec() },
            );
            return entries;
        }
        if self.job_shown() {
            let heading = match self.job.as_ref().map(|job| job.kind) {
                Some(JobKind::Install) => "INSTALLING",
                Some(JobKind::Compile) => "SHADERS",
                Some(JobKind::AddMap) => "ADDING A MAP",
                Some(JobKind::AddMapPack) => "ADDING DLC",
                Some(JobKind::AddMod) => "ADDING A MOD",
                Some(JobKind::BrowseMods) => "BROWSE",
                _ => "UPDATES",
            };
            add(&mut entries, Action::Cancel, "CANCEL", true, heading, Vec::new());
            return entries;
        }
        if self.setup_step != 0 {
            return self.quick_setup_entries();
        }
        if self.profile_screen {
            return self.profile_entries();
        }
        if self.report_screen {
            return self.report_entries();
        }
        if self.graphics_screen {
            return self.graphics_entries();
        }
        if self.network_screen {
            return self.network_entries();
        }
        if self.maps_screen {
            return self.maps_entries();
        }
        if self.map_packs_screen {
            return self.map_packs_entries();
        }
        if self.mods_screen {
            return self.mods_entries();
        }
        let installed = self.playable();
        let (campaign, multiplayer) = (is_file(CAMPAIGN), is_file(MULTIPLAYER));
        let play_text = |present: bool, program: &str, what: &str| -> Vec<u8> {
            if !installed {
                b"Install the game first.".to_vec()
            } else if !present {
                cat!(program, " is not beside the launcher.")
            } else {
                what.as_bytes().to_vec()
            }
        };
        add(
            &mut entries,
            Action::PlayCampaign,
            "PLAY CAMPAIGN",
            installed && campaign,
            "CAMPAIGN",
            play_text(campaign, CAMPAIGN, "The campaign and Special Ops, alone or in split screen."),
        );
        add(
            &mut entries,
            Action::PlayMultiplayer,
            "PLAY MULTIPLAYER",
            installed && multiplayer,
            "MULTIPLAYER",
            play_text(multiplayer, MULTIPLAYER, "Multiplayer: split screen, system link and private matches."),
        );

        // Until the game is whole, installing it is the next thing to do.
        let install = |entries: &mut Vec<Entry>| -> usize {
            if self.needs_update_file {
                return add(
                    entries,
                    Action::ChooseUpdate,
                    "CHOOSE UPDATE FILE",
                    true,
                    "TITLE UPDATE 6",
                    b"The update could not be downloaded. Choose the file you downloaded yourself.".to_vec(),
                );
            }
            if self.state == State::NeedsUpdate {
                return add(
                    entries,
                    Action::Install,
                    "UPDATE GAME",
                    true,
                    "UPDATE",
                    b"The game is installed from the disc, and this version plays title update 6.\n\n\
                      The update is downloaded (2 MB) and applied to the installed game. Your disc is not needed."
                        .to_vec(),
                );
            }
            if self.state == State::Mixed {
                let odd = setup::odd_fastfiles_found();
                let named = match odd.len() {
                    0..=4 => odd.join(", "),
                    more => format!("{} and {} more", odd[..3].join(", "), more - 3),
                };
                return add(
                    entries,
                    Action::Install,
                    "REINSTALL",
                    true,
                    "INSTALL",
                    format!(
                        "The game folder has files in another language than the game's, which it stops on when \
                         it loads them: {named}.\n\nChoose the image of your disc (.iso), or drop it on this \
                         window: its files replace them. A file your disc does not have stays; remove it from \
                         the game folder."
                    )
                    .into_bytes(),
                );
            }
            add(
                entries,
                Action::Install,
                if installed { "REINSTALL" } else { "INSTALL GAME" },
                true,
                "INSTALL",
                cat!(
                    "Choose the image of your Xbox 360 disc (.iso), or drop it on this window.\n\n\
                     Its files, about 7 GB, are copied into the game folder beside the launcher",
                    if setup::USES_UPDATE { ", and title update 6 is downloaded (2 MB) and applied." } else { "." },
                    "\n\nThe disc is the ",
                    setup::DISC_NAMES,
                    " one, version 1.0.557."
                ),
            )
        };
        let reinstall = installed && !self.needs_update_file && self.state != State::Mixed;
        if !reinstall {
            let at = install(&mut entries);
            entries[at].shown.rule_above = true;
        }

        // What the game is played with.
        let at = add(
            &mut entries,
            Action::Graphics,
            "GRAPHICS & AUDIO",
            true,
            "GRAPHICS & AUDIO",
            b"Fullscreen or a window, the size the game draws at, its antialiasing, texture filtering and shadows, how many frames a second and how wide its view is; and voice chat.".to_vec(),
        );
        entries[at].shown.rule_above = true;
        add(
            &mut entries,
            Action::Network,
            "NETWORK",
            true,
            "NETWORK",
            cat!(
                "How the multiplayer reaches other players: on this computer only, the local network, a server, or Steam. Now ",
                network_name(settings::current_network()),
                "."
            ),
        );
        add(
            &mut entries,
            Action::Profile,
            "PROFILES",
            true,
            "PROFILES",
            b"Set the multiplayer rank and prestige, unlock everything, and open the campaign's and Special Ops' missions.".to_vec(),
        );
        add(
            &mut entries,
            Action::MapPacks,
            "DOWNLOADABLE CONTENT",
            true,
            "DOWNLOADABLE CONTENT",
            cat!(
                "The multiplayer's DLC, its two map packs, the Stimulus Package and the Resurgence Package, from their \
                 Xbox 360 downloads: add each from its file or a zip holding it. Now ",
                match (dlc::installed(0).is_some(), dlc::installed(1).is_some()) {
                    (true, true) => "both are installed.",
                    (true, false) => "the Stimulus Package is installed.",
                    (false, true) => "the Resurgence Package is installed.",
                    (false, false) => "none is installed.",
                }
            ),
        );
        let at = add(
            &mut entries,
            Action::Maps,
            "MAPS",
            true,
            "MAPS",
            b"Custom maps: maps other people made, such as maps converted from the PC game, in the multiplayer. \
              In beta: some maps don't convert, and some that do don't play yet."
                .to_vec(),
        );
        entries[at].shown.tag = b"BETA".to_vec();
        add(
            &mut entries,
            Action::Mods,
            "MODS",
            true,
            "MODS",
            b"Mods change the game without changing its files: settings it starts with, or files it loads in place \
              of its own, such as new game modes. Browse the curated ones, add others from a zip file or a web \
              address, and enable each for the campaign, the multiplayer or both. Online, with mods enabled, you only play with people who have the \
              same mods enabled."
                .to_vec(),
        );

        // The copy itself. A build nobody released has no version to compare.
        let current = mw2_launcher::current();
        let released = !current.is_empty();
        if self.newer {
            let version = &self.release.version;
            let label = format!("UPDATE TO {version}");
            let at = add(
                &mut entries,
                Action::InstallUpdate,
                &label,
                true,
                "UPDATES",
                cat!(
                    "Version ",
                    version,
                    " is out; this is ",
                    current,
                    ".\n\nIt is downloaded (",
                    number((self.release.size + 500000) / 1000000),
                    " MB) and put in place of this one, \
                     and the launcher starts again. The game's files and your saves stay as they are."
                ),
            );
            entries[at].shown.rule_above = true;
        } else {
            let at = add(
                &mut entries,
                Action::CheckUpdate,
                "CHECK FOR UPDATES",
                released,
                "UPDATES",
                if released {
                    cat!("Look for a newer version than this one, ", current, ".")
                } else {
                    b"This build was not made as a release, so there is no version to compare.".to_vec()
                },
            );
            entries[at].shown.rule_above = true;
        }
        if reinstall {
            install(&mut entries);
        }
        add(
            &mut entries,
            Action::Report,
            "REPORT A BUG",
            true,
            "REPORT A BUG",
            b"Something wrong with the game? Send the game's report data to GitHub.\n\nA GitHub account is required."
                .to_vec(),
        );
        let at = add(&mut entries, Action::Quit, "QUIT", true, "", Vec::new());
        entries[at].shown.rule_above = true;
        entries
    }
}

const FOV_STEP: i32 = 5;

const DOWN: [Key; 3] = [Key::DownArrow, Key::GamepadDpadDown, Key::GamepadLStickDown];
const UP: [Key; 3] = [Key::UpArrow, Key::GamepadDpadUp, Key::GamepadLStickUp];
const LEFT: [Key; 3] = [Key::LeftArrow, Key::GamepadDpadLeft, Key::GamepadLStickLeft];
const RIGHT: [Key; 3] = [Key::RightArrow, Key::GamepadDpadRight, Key::GamepadLStickRight];
const CHOOSE: [Key; 4] = [Key::Enter, Key::KeypadEnter, Key::Space, Key::GamepadFaceDown];
const BACK: [Key; 2] = [Key::Escape, Key::GamepadFaceRight];

fn error_text() -> String {
    // SAFETY: SDL's own string.
    unsafe { CStr::from_ptr(sdl::SDL_GetError()) }.to_string_lossy().into_owned()
}

/// The window; `then` is what to do at once, `device` the one the game draws on (--play).
pub fn run(updated: String, then: Action, device: Vec<u8>) -> i32 {
    // SAFETY: SDL's calls, on this, the main thread; every pointer handed over is SDL's
    // own or this function's, alive across the call.
    unsafe {
        if !sdl::SDL_Init(sdl::SDL_INIT_VIDEO | sdl::SDL_INIT_GAMEPAD) {
            eprintln!(
                "No window could be opened ({}). Install from a terminal: mw2-launcher --install <disc>",
                error_text()
            );
            return 1;
        }
        // The design is 1280x720; a smaller desktop gets it scaled down.
        let mut scale = 1.0f32;
        let mut bounds = sdl::SDL_Rect::default();
        if sdl::SDL_GetDisplayUsableBounds(sdl::SDL_GetPrimaryDisplay(), &mut bounds) {
            scale = ui::std_min(1.0, ui::std_min(bounds.w as f32 / 1320.0, bounds.h as f32 / 780.0));
        }
        let (mut window, mut renderer) = (std::ptr::null_mut(), std::ptr::null_mut());
        if !sdl::SDL_CreateWindowAndRenderer(
            c"Modern Warfare 2".as_ptr(),
            crate::draw::int(1280.0 * scale),
            crate::draw::int(720.0 * scale),
            sdl::SDL_WindowFlags::default(),
            &mut window,
            &mut renderer,
        ) {
            sdl::SDL_ShowSimpleMessageBox(
                sdl::SDL_MESSAGEBOX_ERROR,
                c"Modern Warfare 2".as_ptr(),
                sdl::SDL_GetError(),
                std::ptr::null_mut(),
            );
            return 1;
        }
        let mut app = App::new(window);
        let icon = sdl::SDL_LoadBMP_IO(sdl::SDL_IOFromConstMem(ICON.as_ptr().cast(), ICON.len()), true);
        if !icon.is_null() {
            sdl::SDL_SetWindowIcon(window, icon);
            sdl::SDL_DestroySurface(icon);
        }
        sdl::SDL_SetRenderVSync(renderer, 1);
        // In front, with the keyboard's focus: SDL hears no controller for a window that
        // has not got it, and a window the system opened behind another -- it does when
        // the program starting it was not in front -- answers to nothing but the mouse
        // until it is clicked.
        sdl::SDL_RaiseWindow(window);
        app.find_screen_rate();
        app.read_profile(); // the main screen's cards name the first profile

        let mut input = Input::new(window);
        let (atlas, fonts) = ui::load_fonts(scale).expect("the launcher's own fonts");
        let font = present::atlas_texture(renderer, &atlas);
        let backdrop = ui::Backdrop::new(renderer);
        let mut pictures = Pictures { loaded: BTreeMap::new() };
        let mut preview = Preview::new();
        let font_texture = font.unwrap_or(Texture(0));
        let mut list = DrawList::new(&atlas, font_texture, point(0.0, 0.0));
        let mut colours = Vec::new();

        app.state = setup::state();
        sound::load();
        app.updated = updated;
        app.pending_report = report::pending() && !play::game_running();
        if then != Action::None && app.playable() {
            app.compile(then, device);
        }
        // In a diagnostics build, MW2_QUICK_SETUP=1 opens the quick setup at the start, as
        // a first install's end does; MW2_SETUP_SCREEN=<w>x<h> stands in for the screen.
        #[cfg(feature = "diagnostics")]
        if app.job.is_none() && std::env::var("MW2_QUICK_SETUP").is_ok_and(|value| value == "1") {
            app.start_quick_setup();
        }
        while !app.quit {
            let was_typing = app.typing;
            let mut event: sdl::SDL_Event = std::mem::zeroed();
            while sdl::SDL_PollEvent(&mut event) {
                input.event(&event);
                let kind = sdl::SDL_EventType(event.r#type);
                if kind == sdl::SDL_EVENT_QUIT || kind == sdl::SDL_EVENT_WINDOW_CLOSE_REQUESTED {
                    if let Some(job) = &app.job {
                        job.cancel();
                    }
                    app.quit = true;
                }
                // A profile's new name, or the server's address or password, typed.
                if app.typing && !app.dialog_open {
                    app.type_key(&event);
                }
                // A disc image dropped on the window installs from it; while the update
                // is what is asked for, the file is the update.
                // Not during the quick setup, which follows an install just made.
                if kind == sdl::SDL_EVENT_DROP_FILE
                    && !event.drop.data.is_null()
                    && !app.dialog_open
                    && app.setup_step == 0
                {
                    let path = CStr::from_ptr(event.drop.data).to_bytes().to_vec();
                    // A map pack's file, on any screen: added, on the map packs screen.
                    if app.playable() && app.job.is_none() && dlc::looks_like_pack(&path_of(&path)) {
                        if !app.map_packs_screen {
                            app.act(Action::MapPacks);
                        }
                        app.add_map_pack(path_of(&path));
                    // On the mods screen, a mod's archive to add.
                    } else if app.mods_screen {
                        if app.job.is_none() && !app.mods_busy() {
                            let source = ModsNext::Source(ModSource::File(path_of(&path)));
                            if app.mods_trusted {
                                app.add_mod(source);
                            } else {
                                app.mods_warning = Some(source);
                                app.focus_placed = false;
                            }
                        }
                    } else {
                        let for_action = if app.needs_update_file { Action::ChooseUpdate } else { Action::Install };
                        app.take(for_action, &path, &[]);
                    }
                }
            }
            app.poll();
            // Another start of the launcher asked for this one (single.rs).
            if single::system::woken() {
                // A window minimized on X11 is a hidden one to SDL, which restores only
                // what it shows.
                if sdl::SDL_GetWindowFlags(window).0 & sdl::SDL_WINDOW_MINIMIZED.0 != 0 {
                    sdl::SDL_ShowWindow(window);
                    sdl::SDL_RestoreWindow(window);
                }
                sdl::SDL_RaiseWindow(window);
            }
            // The key that ended the typing is not also a choice.
            let typed = was_typing && !app.typing;

            input.hold(app.dialog_open);
            input.new_frame();
            let (size, pixel_scale) = input.display();
            list.clear(font_texture, size);

            let entries = app.entries();
            let count = entries.len() as i32;
            let placed = app.focus_placed;
            if !app.focus_placed {
                // The first thing a player can do.
                app.focus = entries.iter().position(|entry| entry.shown.enabled).unwrap_or(0) as i32;
                app.focus_placed = true;
            }
            let focus_before = app.focus;
            if input.pressed(&DOWN, true) {
                app.focus = (app.focus + 1) % count;
            }
            if input.pressed(&UP, true) {
                app.focus = (app.focus + count - 1) % count;
            }
            app.focus = app.focus.clamp(0, count - 1);
            let mut chosen = if input.pressed(&CHOOSE, false) { app.focus } else { -1 };
            // While a name is typed the keys are its letters, and the entry stays: in this
            // frame's list, which the key that ended the typing may have shortened (a mod's
            // address starts its download).
            if app.typing || typed {
                app.focus = focus_before.clamp(0, count - 1);
                chosen = -1;
            } else if (app.job_shown() || app.starting()) && input.pressed(&BACK, false) {
                if let Some(job) = &app.job {
                    job.cancel();
                }
            } else if app.setup_step == 2 && app.setup_has_picture() && input.pressed(&BACK, false) {
                sound::play(Clip::Click);
                app.act(Action::SetupBack);
                input.end_frame();
                continue;
            } else if app.driver_warned != Action::None && input.pressed(&BACK, false) {
                sound::play(Clip::Click);
                app.act(Action::DriverBack);
                input.end_frame();
                continue;
            } else if (app.profile_screen
                || app.graphics_screen
                || app.network_screen
                || app.maps_screen
                || app.map_packs_screen
                || app.mods_screen
                || (app.report_screen && !app.recording))
                && input.pressed(&BACK, false)
            {
                sound::play(Clip::Click);
                app.act(if app.maps_warning {
                    Action::CustomMapsCancel
                } else if app.map_removing {
                    Action::RemoveMapNo
                } else if app.mods_warning.is_some() {
                    Action::ModsWarningCancel
                } else if app.mod_removing {
                    Action::RemoveModNo
                } else if app.browsing {
                    Action::BrowseBack
                } else {
                    Action::Back
                });
                input.end_frame();
                continue;
            }

            let mut frame =
                Frame { entries: entries.iter().map(|entry| entry.shown.clone()).collect(), ..Frame::default() };
            frame.focus = app.focus;
            let current = &entries[app.focus as usize];
            frame.heading = current.heading.clone();
            if current.action == Action::NextVoice {
                // Every mode of voice chat, the one kept marked, and what it does.
                let voice = settings::current_voice();
                frame.cards = VOICES
                    .iter()
                    .map(|&each| {
                        let chosen = each == voice;
                        voice_card(each, if chosen { b"ACTIVE" } else { b"" }, Some(chosen))
                    })
                    .collect();
                frame.features = voice_features(voice).iter().map(|feature| feature.as_bytes().to_vec()).collect();
            } else if app.network_screen || app.setup_step == 2 {
                // Every network, the one the multiplayer plays on marked, and what it allows.
                let network = settings::current_network();
                frame.cards = NETWORKS
                    .iter()
                    .map(|&each| {
                        let chosen = each == network;
                        network_card(each, if chosen { b"ACTIVE" } else { b"" }, Some(chosen))
                    })
                    .collect();
                frame.features = network_features(network).iter().map(|feature| feature.as_bytes().to_vec()).collect();
            }
            // MICROPHONE's meter: the kept device opened while the entry is chosen, and
            // again when the choice changes; closed as soon as another is.
            if current.action == Action::NextMicrophone {
                let wanted = settings::voice_device();
                if app.meter.as_ref().is_none_or(|(opened, _)| *opened != wanted) {
                    app.meter = None;
                    app.microphones = microphone::names();
                    app.meter = Some((wanted.clone(), Meter::open(wanted.as_deref())));
                }
                if let Some((_, Ok(meter))) = &mut app.meter {
                    frame.meter = meter.level();
                }
            } else {
                app.meter = None;
            }
            if (current.action == Action::PlayCampaign || current.action == Action::PlayMultiplayer)
                && current.shown.enabled
            {
                // Who and on what the game will play, so a player who meant to join
                // friends sees before starting that it is set otherwise.
                let network = settings::current_network();
                frame.cards.push(network_card(network, b"NETWORK SETTING", None));
                // On Steam the others see Steam's name for the player, which the launcher
                // does not know; the stats are still the profile's.
                let first = app.players.iter().find(|p| p.first && !p.name.is_empty());
                let steam = network == settings::Network::Steam;
                let profile = |name: Vec<u8>, title: Vec<u8>| Card {
                    emblem: Emblem::Profile,
                    name,
                    title,
                    label: b"DEFAULT PROFILE".to_vec(),
                    chosen: None,
                };
                frame.cards.push(match first {
                    None => profile(
                        if steam { b"STEAM PROFILE".to_vec() } else { b"NEW PROFILE".to_vec() },
                        if steam { b"PLAYER 1".to_vec() } else { b"PLAYER 1, MADE AT THE FIRST START".to_vec() },
                    ),
                    Some(first) => profile(
                        if steam { b"STEAM PROFILE".to_vec() } else { first.name.clone() },
                        if current.action == Action::PlayMultiplayer && !first.offline {
                            cat!(
                                "PLAYER 1 \u{b7} RANK ",
                                number(first.level),
                                if first.prestige != 0 {
                                    cat!(" \u{b7} PRESTIGE ", number(first.prestige))
                                } else {
                                    Vec::new()
                                }
                            )
                        } else {
                            b"PLAYER 1".to_vec()
                        },
                    ),
                });
            }
            // The message, when it belongs to what is chosen.
            let shown_here = app.message_focus < 0 || app.focus == app.message_focus;
            let shows_message = if app.report_screen {
                !app.message.is_empty() && !app.recording && shown_here
            } else if app.profile_screen || app.maps_screen || app.map_packs_screen || app.mods_screen {
                !app.message.is_empty() && shown_here
            } else {
                !app.message.is_empty()
                    && (matches!(
                        current.action,
                        Action::Install | Action::ChooseUpdate | Action::CheckUpdate | Action::InstallUpdate
                    ) || app.message_is_error)
            };
            if app.job_shown() && app.job.as_ref().is_some_and(|job| job.kind == JobKind::Compile) {
                // The game's files read, then their shaders compiled.
                let job = app.job.as_ref().unwrap();
                let progress = &job.compile;
                let titles = titles_for(job.then);
                let at = job.title.load(Ordering::SeqCst).min(titles.len() - 1);
                let whose = match titles[at] {
                    Title::Campaign => "campaign",
                    Title::Multiplayer => "multiplayer",
                };
                let shaders = progress.shaders.load(Ordering::SeqCst);
                let compiled = progress.compiled.load(Ordering::SeqCst);
                let files = progress.files.load(Ordering::SeqCst);
                let read = progress.files_read.load(Ordering::SeqCst);
                frame.busy = true;
                frame.steps = 2 * titles.len() as i32;
                frame.step = 2 * at as i32 + if shaders != 0 { 2 } else { 1 };
                frame.step_title = if shaders != 0 {
                    cat!("Compiling the ", whose, "'s shaders")
                } else {
                    cat!("Reading the ", whose, "'s files")
                };
                frame.amount = if shaders != 0 {
                    cat!(number(compiled), " of ", number(shaders))
                } else {
                    cat!(number(read), " of ", number(files))
                };
                frame.fraction = if shaders != 0 {
                    compiled as f32 / shaders as f32
                } else if files != 0 {
                    read as f32 / files as f32
                } else {
                    -1.0
                };
                frame.text = if progress.cancel.load(Ordering::SeqCst) {
                    b"Stopping...".to_vec()
                } else {
                    let why = progress.why.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
                    cat!(
                        why,
                        "\n\nEvery shader of the game is compiled for this computer before it is played, \
                         so that none is compiled in play, where it would stutter. It is done again \
                         when the game, the graphics driver, the graphics card, the resolution or \
                         the game's files change."
                    )
                };
            } else if app.job_shown() {
                let job = app.job.as_ref().unwrap();
                let progress = job.progress.state();
                frame.busy = progress.steps > 0;
                frame.step = progress.step;
                frame.steps = progress.steps;
                frame.step_title = progress.title.clone();
                frame.detail = progress.detail.clone();
                frame.amount = amount(progress.done, progress.total).into_bytes();
                frame.fraction =
                    if progress.total != 0 { (progress.done as f64 / progress.total as f64) as f32 } else { -1.0 };
                frame.text = if job.progress.cancelled() {
                    b"Stopping...".to_vec()
                } else {
                    match job.kind {
                        JobKind::CheckUpdate => b"Looking for a newer version...".to_vec(),
                        JobKind::InstallUpdate => b"The launcher starts again when it is done.".to_vec(),
                        JobKind::BrowseMods => b"Looking for the list of mods...".to_vec(),
                        JobKind::AddMod => b"The mod is added to the mods folder beside the launcher. A download \
                                             being made is let finish before CANCEL stops it."
                            .to_vec(),
                        JobKind::AddMapPack => b"Its files are taken out into the dlc folder beside the launcher.".to_vec(),
                        JobKind::AddMap => {
                            b"The map was made for the PC game: it is converted for the Xbox 360, with what it needs \
                                             from the game's own files. It takes a minute or so."
                                .to_vec()
                        }
                        _ => b"Stopping and starting again later carries on where it left off.".to_vec(),
                    }
                };
            } else if shows_message {
                frame.text = app.message.clone();
                frame.error = app.message_is_error;
            } else {
                frame.text = current.text.clone();
            }
            frame.status = match app.state {
                State::Installed => b"The game is installed.".to_vec(),
                State::NeedsUpdate => b"The game is installed from the disc and needs title update 6.".to_vec(),
                State::NotInstalled => b"The game is not installed.".to_vec(),
                State::Mixed => b"The game is installed, beside files in another language that it refuses.".to_vec(),
            };
            frame.corner =
                if setup::USES_UPDATE { b"TITLE UPDATE 6".to_vec() } else { b"DISC VERSION 1.0.557".to_vec() };
            if !mw2_launcher::current().is_empty() {
                frame.corner = cat!(mw2_launcher::current(), "   ", frame.corner);
            }
            if !app.updated.is_empty() {
                frame.status = cat!("Updated to ", app.updated, ". ", frame.status);
            }
            let screen = app.profile_screen
                || app.report_screen
                || app.graphics_screen
                || app.network_screen
                || app.maps_screen
                || app.map_packs_screen
                || app.mods_screen
                || (app.setup_step == 2 && app.setup_has_picture());
            frame.hint = if app.recording {
                Vec::new()
            } else if screen {
                b"ENTER OR (A) TO CHOOSE, ESC OR (B) TO GO BACK".to_vec()
            } else {
                b"ENTER OR (A) TO CHOOSE".to_vec()
            };

            if current.action == Action::NextMap && app.map_list.len() > 1 {
                // Left and right go through the maps, as a choice goes to the next.
                let count = app.map_list.len();
                if input.pressed(&LEFT, true) {
                    app.map_index = (app.map_index + count - 1) % count;
                    app.message.clear();
                    sound::play(Clip::Over);
                }
                if input.pressed(&RIGHT, true) {
                    app.map_index = (app.map_index + 1) % count;
                    app.message.clear();
                    sound::play(Clip::Over);
                }
                frame.hint = b"LEFT AND RIGHT FOR ANOTHER MAP, ESC OR (B) TO GO BACK".to_vec();
            }
            if current.action == Action::NextListed && app.listed.len() > 1 {
                let count = app.listed.len();
                if input.pressed(&LEFT, true) {
                    app.listed_index = (app.listed_index + count - 1) % count;
                    app.message.clear();
                    sound::play(Clip::Over);
                }
                if input.pressed(&RIGHT, true) {
                    app.listed_index = (app.listed_index + 1) % count;
                    app.message.clear();
                    sound::play(Clip::Over);
                }
                frame.hint = b"LEFT AND RIGHT FOR ANOTHER MOD, ESC OR (B) TO GO BACK".to_vec();
            }
            if current.action == Action::NextMod && app.mod_list.len() > 1 {
                let count = app.mod_list.len();
                if input.pressed(&LEFT, true) {
                    app.mod_index = (app.mod_index + count - 1) % count;
                    app.message.clear();
                    sound::play(Clip::Over);
                }
                if input.pressed(&RIGHT, true) {
                    app.mod_index = (app.mod_index + 1) % count;
                    app.message.clear();
                    sound::play(Clip::Over);
                }
                frame.hint = b"LEFT AND RIGHT FOR ANOTHER MOD, ESC OR (B) TO GO BACK".to_vec();
            }
            frame.picture = pictures.get(renderer, &current.picture);

            let steps = steps_of(current.action);
            if let Some(steps) = &steps {
                frame.slider = steps.kept as f32 / (steps.values.len() - 1) as f32;
                frame.hint = if app.setup_step == 1 {
                    b"LEFT AND RIGHT TO CHANGE".to_vec()
                } else {
                    b"LEFT AND RIGHT TO CHANGE, ESC OR (B) TO GO BACK".to_vec()
                };
            }
            if current.action == Action::Fov {
                let range = settings::WIDEST_FOV - settings::CONSOLE_FOV;
                frame.slider = (settings::fov() - settings::CONSOLE_FOV) as f32 / range as f32;
                frame.fov = settings::fov() as f32;
                frame.aspect = aspect();
                frame.hint = b"LEFT AND RIGHT TO CHANGE, ESC OR (B) TO GO BACK".to_vec();
            }
            // RANK and PRESTIGE: the same, over what the player's stats can hold.
            let rank_row = current.action == Action::Rank || current.action == Action::Prestige;
            let rank_low = if current.action == Action::Rank { 1 } else { 0 };
            let rank_high = if current.action == Action::Rank { profile::MAX_LEVEL } else { profile::MAX_PRESTIGE };
            if rank_row {
                let p = &app.players[app.player];
                let value = if current.action == Action::Rank { app.shown_level(p) } else { app.shown_prestige(p) };
                frame.slider = (value - rank_low) as f32 / (rank_high - rank_low) as f32;
                frame.hint = b"LEFT AND RIGHT TO CHANGE, ESC OR (B) TO GO BACK".to_vec();
            }

            let mut slid = -1.0f32;
            let pointer = Pointer {
                pos: input.mouse_pos(),
                delta: input.mouse_delta(),
                clicked: input.clicked(),
                down: input.mouse_down(),
                time: input.time(),
                delta_time: input.delta_time(),
            };
            let pointed = ui::draw(
                &mut list,
                &atlas,
                &fonts,
                backdrop.steam(),
                &frame,
                scale,
                &mut app.focus,
                &mut slid,
                &pointer,
                &mut preview,
            );
            if let Some(steps) = &steps {
                // A step a press to either side, or the one nearest where the pointer holds it.
                let last = steps.values.len() as i32 - 1;
                let mut step = steps.kept as i32;
                if input.pressed(&LEFT, true) {
                    step -= 1;
                }
                if input.pressed(&RIGHT, true) {
                    step += 1;
                }
                if slid >= 0.0 {
                    step = (slid * last as f32).round() as i64 as i32;
                }
                let step = step.clamp(0, last);
                if step != steps.kept as i32 {
                    (steps.set)(steps.values[step as usize]);
                    sound::play(Clip::Over);
                }
            }
            if current.action == Action::Fov {
                // The slider: a step a press to either side, or wherever the pointer holds it.
                let mut fov = settings::fov();
                if input.pressed(&LEFT, true) {
                    fov -= FOV_STEP;
                }
                if input.pressed(&RIGHT, true) {
                    fov += FOV_STEP;
                }
                if slid >= 0.0 {
                    let range = (settings::WIDEST_FOV - settings::CONSOLE_FOV) as f32;
                    fov = settings::CONSOLE_FOV + ((slid * range / FOV_STEP as f32).round() as i64 as i32) * FOV_STEP;
                }
                let fov = fov.clamp(settings::CONSOLE_FOV, settings::WIDEST_FOV);
                if fov != settings::fov() {
                    settings::set_fov(fov);
                    sound::play(Clip::Over);
                }
            }
            if rank_row {
                let p = app.players[app.player].clone();
                let rank = current.action == Action::Rank;
                let was = if rank { app.shown_level(&p) } else { app.shown_prestige(&p) };
                let mut value = was;
                if input.pressed(&LEFT, true) {
                    value -= 1;
                }
                if input.pressed(&RIGHT, true) {
                    value += 1;
                }
                if slid >= 0.0 {
                    value = rank_low + (slid * (rank_high - rank_low) as f32).round() as i64 as i32;
                }
                let value = value.clamp(rank_low, rank_high);
                if value != was {
                    let to = app.moved.entry(p.file.clone()).or_default();
                    if rank {
                        to.level = value;
                    } else {
                        to.prestige = value;
                    }
                    app.message.clear();
                    sound::play(Clip::Over);
                }
            }
            if pointed >= 0 {
                chosen = pointed;
            }
            // The game's menus tick as another entry is reached and sound a choice; a
            // screen that has just come up has reached nothing.
            if app.focus != focus_before && placed {
                sound::play(Clip::Over);
            }
            if chosen >= 0 && entries[chosen as usize].shown.enabled {
                sound::play(Clip::Click);
            }
            // Reading a message dismisses it: the next move shows the entries' own text
            // again.
            if chosen >= 0 && !app.message_is_error {
                app.message.clear();
            }
            if chosen >= 0 && chosen != app.focus {
                app.focus = chosen;
            }
            if chosen >= 0 {
                app.act(entries[chosen as usize].action);
            }

            input.end_frame();
            sdl::SDL_SetRenderDrawColor(renderer, 40, 40, 38, 255);
            sdl::SDL_RenderClear(renderer);
            backdrop.draw(renderer, sdl::SDL_GetTicks() as f64 / 1000.0);
            present::present(renderer, &list, size, pixel_scale, &mut colours);
            sdl::SDL_RenderPresent(renderer);
        }
        app.keep_moved(); // the window closed on the profile screen
        app.job = None; // waits for a job that was told to stop

        drop(input);
        if let Some(font) = font {
            sdl::SDL_DestroyTexture(present::sdl_texture(font));
        }
        drop(backdrop);
        drop(pictures);
        sdl::SDL_DestroyRenderer(renderer);
        sdl::SDL_DestroyWindow(window);
        sdl::SDL_Quit();
    }
    0
}
