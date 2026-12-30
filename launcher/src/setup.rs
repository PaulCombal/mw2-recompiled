// Installing the game: the files from the player's disc into game/ beside the launcher,
// and title update 6 applied to the two executables, which is the version the game
// executables are built from. A build of the disc version (mw2_version_tu0) installs the
// disc as it is.
//
// The window and the terminal mode run it on a thread of their own (window.rs,
// terminal.rs); it reports its progress to the Progress they draw or print, and its
// error as the text a player reads. The disc, the
// package and the executables are read with the install crate (install/), as the game
// and cargo xtask read them.
#![deny(unsafe_code)]

#[cfg(not(mw2_version_tu0))]
use crate::download::download;
use mw2_install::xdvdfs::Disc;
use mw2_install::{arena, crypto, language, xex};
#[cfg(not(mw2_version_tu0))]
use mw2_install::{patch, stfs};
#[cfg(not(mw2_version_tu0))]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(crate) const GAME_FOLDER: &str = "game";
const TITLE_ID: u32 = 0x41560817;

/// The discs an install takes, as a player reads them after "the" (DISCS).
pub(crate) const DISC_NAMES: &str = "USA/Europe, French, German, Italian or Spanish";

// The disc's two executables, and what the update makes of them, by the SHA-256 of
// the image each decrypts to, which build.rs reads from mw2/. The game executables run
// only the code they were recompiled from, so another version is refused here rather
// than there. Every region's disc has that code; only the signed headers differ.
struct Title {
    xex: &'static str,
    // The update's patch for it, which a disc-version build does not apply.
    #[cfg_attr(mw2_version_tu0, allow(dead_code))]
    patch: &'static str,
    disc: &'static str,
    installed: &'static str,
}

const TITLES: [Title; 2] = [
    Title {
        xex: "default.xex",
        patch: "default.xexp",
        disc: env!("MW2_DISC_SHA256_SP"),
        installed: env!("MW2_XEX_SHA256_SP"),
    },
    Title {
        xex: "default_mp.xex",
        patch: "default_mp.xexp",
        disc: env!("MW2_DISC_SHA256_MP"),
        installed: env!("MW2_XEX_SHA256_MP"),
    },
];

/// True in a build that installs an update at all.
pub(crate) const USES_UPDATE: bool = cfg!(not(mw2_version_tu0));

// The discs whose update is known, by the media id in their executables' headers. Each
// language's update is its own package, for its disc alone: the same patches to the
// code, and fastfiles in its language, which the title refuses beside a disc in another
// ("Language mismatch on download content").
#[cfg(not(mw2_version_tu0))]
struct KnownDisc {
    media_id: u32,
    name: &'static str,
    // The package's name, which it keeps beside the launcher too.
    update_name: &'static str,
    update_url: &'static str,
    // The fastfiles the update adds, which go beside the disc's, by their SHA-256.
    added: [(&'static str, &'static str); 3],
}

// Title update 6, from the CoD Xenon project's archive of title updates (its
// maintainer's suggestion) -- for now from a fork of it that adds the other languages'
// (codxenon/xbox360-title-updates#1) -- at a commit of our choosing so a file cannot
// change under its checksum. The path in the archive is URL-encoded.
#[cfg(not(mw2_version_tu0))]
macro_rules! update_url {
    ($path:literal) => {
        concat!(
            "https://raw.githubusercontent.com/PaulCombal/xbox360-title-updates/",
            "b053668bfd9d3b59314f04a348004c186f6bf29b/games/",
            $path
        )
    };
}

#[cfg(not(mw2_version_tu0))]
const DISCS: [KnownDisc; 5] = [
    // The disc the build is made from: its update's files are in mw2/update, which
    // build.rs hashes.
    KnownDisc {
        media_id: 0x2C8C0267,
        name: "USA/Europe",
        update_name: "TU_10LC20N_0000018000000.00000000001GA",
        update_url: update_url!(
            "Call%20of%20Duty%20-%20Modern%20Warfare%202%20%28USA%2C%20Europe%29/TU6/TU_10LC20N_0000018000000.00000000001GA"
        ),
        added: [
            ("patch_mp.ff", env!("MW2_UPDATE_SHA256_PATCH_MP")),
            ("dlc1_ui_mp.ff", env!("MW2_UPDATE_SHA256_DLC1_UI_MP")),
            ("dlc2_ui_mp.ff", env!("MW2_UPDATE_SHA256_DLC2_UI_MP")),
        ],
    },
    KnownDisc {
        media_id: 0x2BC527C6,
        name: "French",
        update_name: "TU_10LC20N_000001C000000.00000000001GB",
        update_url: update_url!(
            "Call%20of%20Duty%20-%20Modern%20Warfare%202%20%28France%29/TU6/TU_10LC20N_000001C000000.00000000001GB"
        ),
        added: [
            ("patch_mp.ff", "d25b196758bd85f3d1a4d8bc1f37635c0458937cbeccfa08e4f7eeb1b573b7f5"),
            ("dlc1_ui_mp.ff", "7e22438805f25c3c7e13c903c13a06d8898f264edddfa33841720b434a6bc1f1"),
            ("dlc2_ui_mp.ff", "6f2c4f1dea7e791ba6f174d500a0b3c7977f4030c0c4652e947cdfcce65feab1"),
        ],
    },
    KnownDisc {
        media_id: 0x4BA1F097,
        name: "German",
        update_name: "TU_10LC20N_000001K000000.00000000001GD",
        update_url: update_url!(
            "Call%20of%20Duty%20-%20Modern%20Warfare%202%20%28Germany%29/TU6/TU_10LC20N_000001K000000.00000000001GD"
        ),
        added: [
            ("patch_mp.ff", "e70906e2ffa7fb196fefe86852001ca51e1d40f31f2a159089963383b868fe2e"),
            ("dlc1_ui_mp.ff", "06d87ee7f27ec80ac7a01a67b61bdf60e5eae5ee88cb0fd954a7233168e588fc"),
            ("dlc2_ui_mp.ff", "7f26979599d4485bb9e31e39ba08e49dfe98ffa06114d1437110d19664d42e04"),
        ],
    },
    KnownDisc {
        media_id: 0x6F02EF28,
        name: "Italian",
        update_name: "TU_10LC20N_000001G000000.00000000001GC",
        update_url: update_url!(
            "Call%20of%20Duty%20-%20Modern%20Warfare%202%20%28Italy%29/TU6/TU_10LC20N_000001G000000.00000000001GC"
        ),
        added: [
            ("patch_mp.ff", "7750b57353d332be35ebf699d570bb82a0509bf2b0254c1bfbc0c23e170bb69c"),
            ("dlc1_ui_mp.ff", "2811d3ed3c68b661c23442a19e05782ccfe82d5e7a9d85eeaef8e722d3323f31"),
            ("dlc2_ui_mp.ff", "d0362f4dccd272b0016b8ec63d69c810ace9b7ebb8c687a1ea542cbdb25e5bbb"),
        ],
    },
    KnownDisc {
        media_id: 0x11D15B16,
        name: "Spanish",
        update_name: "TU_10LC20N_000001O000000.00000000001GE",
        update_url: update_url!(
            "Call%20of%20Duty%20-%20Modern%20Warfare%202%20%28Spain%29/TU6/TU_10LC20N_000001O000000.00000000001GE"
        ),
        added: [
            ("patch_mp.ff", "ecf3e1c4aa8aad35d3ab6b974a6794def2cc2c5b015710738af79a8506971e4a"),
            ("dlc1_ui_mp.ff", "35d619573063714eb4e4c114bd945d85769d85ca3f02a931ebaf0fb395a5da63"),
            ("dlc2_ui_mp.ff", "0120e9001fc82ef774c76e6559bf05ff573a078e2b16f75b777dd806d623f41a"),
        ],
    },
];

// The disc of the last install, by its place in DISCS, whose update a player may have
// to fetch: the first until an install has read one.
#[cfg(not(mw2_version_tu0))]
static LAST_DISC: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Where the update of the last install's disc is downloaded from; empty in a build
/// that installs none.
fn update_url() -> &'static str {
    #[cfg(not(mw2_version_tu0))]
    return DISCS[LAST_DISC.load(std::sync::atomic::Ordering::Relaxed).min(DISCS.len() - 1)].update_url;
    #[cfg(mw2_version_tu0)]
    return "";
}

// What game/ holds, by the executables in it, and how an install or an update ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    NotInstalled,
    NeedsUpdate,
    Installed,
    // Installed, with fastfiles in another language than the game's, which the title
    // refuses when it loads them (odd_fastfiles_found): an install from the disc replaces
    // its own. Playable all the same, as a file loaded only for one level stops no other.
    Mixed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    Cancelled,
    Failed,
    NoUpdate,
}

// Why an install stopped: what Run returns but Done, and what the player reads.
enum Stop {
    Cancelled,
    Failed(String),
    // The update could not be downloaded: the player supplies the file.
    #[cfg_attr(mw2_version_tu0, allow(dead_code))]
    NoUpdate(String),
}

use Stop::{Cancelled, Failed};

/// How a job is going, for the window to draw and the terminal mode to print: the
/// install's, the self-update's, a map's conversion (maps.rs). The steps are taken under the lock; CANCEL sets `cancel`, which the job
/// looks at.
#[derive(Default)]
pub struct Progress {
    pub state: Mutex<Step>,
    pub cancel: AtomicBool,
}

#[derive(Clone, Default)]
pub struct Step {
    pub step: i32, // 1-based, of how many
    pub steps: i32,
    pub title: Vec<u8>,  // what the step does
    pub detail: Vec<u8>, // the file being copied, when there is one
    pub done: u64,       // bytes, when the step has an amount
    pub total: u64,
}

impl Progress {
    pub fn state(&self) -> MutexGuard<'_, Step> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The steps a run takes, none taken yet.
    pub fn begin(&self, steps: i32) {
        let mut state = self.state();
        state.step = 0;
        state.steps = steps;
    }

    /// A step begun: its title, nothing copied yet.
    pub fn step(&self, step: i32, title: &[u8]) {
        let mut state = self.state();
        state.step = step;
        state.title = title.to_vec();
        state.detail.clear();
        state.done = 0;
        state.total = 0;
    }

    pub fn detail(&self, text: &[u8]) {
        self.state().detail = text.to_vec();
    }
}

// The install's handle on it, which every call below is handed with; the self-update
// (update.rs) reports through it too.
#[derive(Clone, Copy)]
pub(crate) struct Shown<'a>(pub(crate) &'a Progress);

impl Shown<'_> {
    pub(crate) fn begin(self, steps: i32) {
        self.0.begin(steps);
    }
    pub(crate) fn step(self, step: i32, title: &str) {
        self.0.step(step, title.as_bytes());
    }
    pub(crate) fn detail(self, text: &str) {
        self.0.detail(text.as_bytes());
    }
    fn total(self, total: u64) {
        self.0.state().total = total;
    }
    fn add(self, done: u64) {
        self.0.state().done += done;
    }
    pub(crate) fn cancelled(self) -> bool {
        self.0.cancelled()
    }
}

// The steps, numbered as they are taken.
struct Steps<'a> {
    shown: Shown<'a>,
    taken: i32,
}

impl Steps<'_> {
    fn next(&mut self, title: &str) {
        self.taken += 1;
        self.shown.step(self.taken, title);
    }
}

// ---- the install -----------------------------------------------------------------

fn sha256(bytes: &[u8]) -> String {
    crypto::sha256_hex(bytes)
}

// Of the image an executable decrypts to; none for what is not one.
fn image_sha256(xex: &[u8]) -> Option<String> {
    xex::image(xex).ok().map(|image| sha256(&image))
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

// The system's words for an error, without the " (os error N)" Rust adds.
pub(crate) fn message(error: &io::Error) -> String {
    let text = error.to_string();
    match text.rfind(" (os error ") {
        Some(at) if text.ends_with(')') => text[..at].to_string(),
        _ => text,
    }
}

// The path with ".part" after its name.
fn partial(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

// Through a temporary name, so a file present is a file written whole.
fn write_file(to: &Path, bytes: &[u8]) -> Result<(), Stop> {
    let part = partial(to);
    if fs::write(&part, bytes).and_then(|()| fs::rename(&part, to)).is_err() {
        return Err(Failed(format!("Could not write {} (disk full?).", absolute(to).display())));
    }
    Ok(())
}

// What to tell a player whose executable is not the disc's.
fn wrong_disc(name: &str, file: &[u8]) -> String {
    let Some(info) = xex::info(file) else { return format!("{name} is not an Xbox 360 executable.") };
    if info.title_id != TITLE_ID {
        return format!("This is not Modern Warfare 2 (title {:08X}).", info.title_id);
    }
    format!(
        "This is Modern Warfare 2, but not the version this build was made from (executable version {}, disc \
         {:08X}). Use an image of the {DISC_NAMES} disc, version 1.0.557.",
        info.version, info.media_id
    )
}

// The fastfiles, the image archives and the Bink movies.
fn is_game_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".ff", ".pak", ".bik"].iter().any(|end| lower.ends_with(end))
}

// The first bytes of a file, fewer when it is shorter; none when it cannot be read.
fn head(path: &Path, length: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(length);
    if let Ok(file) = fs::File::open(path) {
        let _ = file.take(length as u64).read_to_end(&mut bytes);
    }
    bytes
}

// How much of a file's start is compared with the disc's before it is kept: a fastfile's
// header, which holds its language (mw2_install::language).
const COMPARED_HEAD: usize = 0x20;

// Copies the disc's game files into game/. What is already there, whole and with the
// disc's header, is kept: an install cut short resumes. The size alone does not do: a
// fastfile of another language's disc can be its size to the byte, with only its
// language in the header differing (35 of the Spanish disc's are the USA/Europe one's), and
// the title refuses the two languages side by side.
fn copy_game(disc: &mut Disc, from: &Path, shown: Shown<'_>) -> Result<(), Stop> {
    let folder = Path::new(GAME_FOLDER);
    let mut copy = Vec::new();
    for file in disc.files().iter().filter(|file| is_game_file(&file.name)).cloned().collect::<Vec<_>>() {
        let to = folder.join(&file.name);
        if fs::metadata(&to).is_ok_and(|kept| kept.is_file() && kept.len() == file.size) {
            let mut wanted = vec![0u8; COMPARED_HEAD.min(file.size as usize)];
            if disc.read(&file, 0, &mut wanted).is_err() {
                return Err(Failed(format!("Could not read {} from {}.", file.name, from.display())));
            }
            if head(&to, wanted.len()) == wanted {
                continue;
            }
        }
        copy.push(file);
    }
    let needed: u64 = copy.iter().map(|file| file.size).sum();
    shown.total(needed);
    // Where the free space cannot be told, the copy is tried.
    if let Some(free) = space::available(folder)
        && free < needed
    {
        return Err(Failed(format!(
            "Not enough disk space: {:.1} GB needed, {:.1} GB free.",
            needed as f64 / 1e9,
            free as f64 / 1e9
        )));
    }

    let mut buffer = vec![0u8; 8 << 20];
    for file in &copy {
        shown.detail(&file.name);
        let to = folder.join(&file.name);
        let part = partial(&to);
        let Ok(mut out) = fs::File::create(&part) else {
            return Err(Failed(format!("Cannot write {}", absolute(&part).display())));
        };
        let mut at = 0u64;
        while at < file.size {
            if shown.cancelled() {
                drop(out);
                let _ = fs::remove_file(&part);
                return Err(Cancelled);
            }
            // At most the buffer, which fits a usize.
            let take = (file.size - at).min(buffer.len() as u64) as usize;
            if disc.read(file, at, &mut buffer[..take]).is_err() {
                return Err(Failed(format!("Could not read {} from {}.", file.name, from.display())));
            }
            if out.write_all(&buffer[..take]).is_err() {
                return Err(Failed(format!("Could not write {} (disk full?).", absolute(&part).display())));
            }
            at += take as u64;
            shown.add(take as u64);
        }
        drop(out);
        if let Err(error) = fs::rename(&part, &to) {
            return Err(Failed(format!("Cannot rename {}: {}", part.display(), message(&error))));
        }
    }
    Ok(())
}

// The files of a title update's package, by name, as the update's folder would hold
// them; why not, for what is not such a package.
#[cfg(not(mw2_version_tu0))]
fn package_files(data: Vec<u8>) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let package = stfs::Package::parse(data)?;
    let mut files = BTreeMap::new();
    for file in package.files() {
        files.insert(file.name.clone(), package.read(file)?);
    }
    Ok(files)
}

// The update's files, by name: from the package the player chose or a folder holding
// them, from a package left beside the launcher, or downloaded.
#[cfg(not(mw2_version_tu0))]
fn get_update(disc: &KnownDisc, given: &Path) -> Result<BTreeMap<String, Vec<u8>>, Stop> {
    if given.is_dir() {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(given).into_iter().flatten().flatten() {
            if fs::metadata(entry.path()).is_ok_and(|metadata| metadata.is_file()) {
                let name = entry.file_name().to_string_lossy().into_owned();
                files.insert(name, fs::read(entry.path()).unwrap_or_default());
            }
        }
        return Ok(files);
    }
    if !given.as_os_str().is_empty() {
        let Ok(data) = fs::read(given) else { return Err(Failed(format!("Cannot read {}.", given.display()))) };
        let name = given.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        return package_files(data).map_err(|why| Failed(format!("{name} cannot be used: {why}.")));
    }
    if let Some(files) = fs::read(disc.update_name).ok().and_then(|data| package_files(data).ok()) {
        return Ok(files);
    }

    // Downloaded to a temporary name beside the launcher, read, and removed.
    let part = partial(Path::new(disc.update_name));
    let got = download(disc.update_url, &part)
        .and_then(|()| fs::read(&part).map_err(|e| message(&e)))
        .and_then(package_files);
    let _ = fs::remove_file(&part);
    got.map_err(|why| Stop::NoUpdate(format!("Title update 6 could not be downloaded: {why}.")))
}

// The fastfile every multiplayer start loads, whose language the game's others must
// share: the update's patch, or the disc's common fastfile in a build without the update.
const LANGUAGE_OF: &str = if USES_UPDATE { "patch_mp.ff" } else { "common_mp.ff" };

// The fastfiles of the custom maps in game/: those beside an .arena, as the launcher adds
// them, whatever the map's name.
fn custom_maps() -> BTreeSet<PathBuf> {
    arena::installed(Path::new(GAME_FOLDER))
        .iter()
        .filter_map(|file| Some((file, file.file_stem()?)))
        .flat_map(|(file, stem)| [".ff", "_load.ff", "_preview.ff"].map(|ending| arena::beside(file, stem, ending)))
        .collect()
}

// Whether the title refuses a fastfile of game/ for its language: it shares none with the
// game's, and is not a custom map -- one of `custom`, or a multiplayer map by its name; and
// unsigned, as none of the disc's multiplayer files is -- that the game reads as made for
// its disc (src/runtime/kernel/files.rs).
fn is_refused(path: &Path, game: u32, custom: &BTreeSet<PathBuf>) -> bool {
    let Some((signed, languages)) = language::of(path) else { return false };
    let named = || path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase().starts_with("mp_");
    let custom_map = !signed && (custom.contains(path) || named());
    languages & game == 0 && !(custom_map && language::read_as(path, game, Path::new(GAME_FOLDER)).is_some())
}

// The fastfiles of game/ that the title refuses beside the one every multiplayer start
// loads, by name, sorted: a later fastfile that shares no language with the first stops
// the start, or the level, that loads it ("Language mismatch on download content"). An
// install from one disc over another's left them, keeping the files whose sizes matched
// (copy_game, before it compared headers); a fastfile the disc does not have, which no
// install replaces, is named too, for the player to remove.
fn odd_fastfiles() -> Vec<String> {
    let folder = Path::new(GAME_FOLDER);
    let Some((_, game)) = language::of(&folder.join(LANGUAGE_OF)) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let custom = custom_maps();
    let mut odd: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.to_ascii_lowercase().ends_with(".ff") && is_refused(&folder.join(name), game, &custom))
        .collect();
    odd.sort();
    odd
}

// What the last look at game/ found odd_fastfiles, for the window to name.
static ODD_FASTFILES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The fastfiles in another language than the game's that the last `state` found; empty
/// but for State::Mixed.
pub fn odd_fastfiles_found() -> Vec<String> {
    ODD_FASTFILES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// What game/ holds, by the executables in it and the languages of its fastfiles.
fn detect() -> State {
    // The window asks before its first frame, and each executable's image takes about
    // half a second to decrypt and hash: the two are hashed side by side.
    ODD_FASTFILES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();

    // None for an executable missing; then none for one that is not an executable.
    fn hash(title: &Title) -> Option<Option<String>> {
        fs::read(Path::new(GAME_FOLDER).join(title.xex)).ok().map(|file| image_sha256(&file))
    }
    let hashes = std::thread::scope(|scope| {
        // A thread that cannot be started leaves its executable to this one.
        let other = std::thread::Builder::new().spawn_scoped(scope, || hash(&TITLES[1])).ok();
        let first = hash(&TITLES[0]);
        let second = match other.map(|thread| thread.join()) {
            Some(Ok(second)) => second,
            _ => hash(&TITLES[1]),
        };
        [first, second]
    });
    // Each executable is the installed one, or the disc's and waiting for the update,
    // or something else.
    let (mut installed, mut known) = (true, true);
    for (title, hash) in TITLES.iter().zip(hashes) {
        let Some(hash) = hash else { return State::NotInstalled };
        let is_installed = hash.as_deref() == Some(title.installed);
        installed &= is_installed;
        known &= is_installed || hash.as_deref() == Some(title.disc);
    }
    if installed {
        // Mixed is installed and playable, so only a whole install is looked at for it.
        let odd = odd_fastfiles();
        let mixed = !odd.is_empty();
        *ODD_FASTFILES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = odd;
        if mixed { State::Mixed } else { State::Installed }
    } else if known {
        State::NeedsUpdate
    } else {
        State::NotInstalled
    }
}

/// Installs from `disc` (an image or an extracted folder), or brings the install already
/// in game/ up to date when `disc` is empty. `update` is the title update's package or a
/// folder with its files; empty finds or downloads it.
fn run(disc_path: &Path, update: &Path, shown: Shown<'_>) -> Result<(), Stop> {
    let copies = !disc_path.as_os_str().is_empty();
    shown.begin(if copies { 3 } else { 1 } + if USES_UPDATE { 2 } else { 0 });
    let mut steps = Steps { shown, taken: 0 };
    let folder = Path::new(GAME_FOLDER);
    if let Err(error) = fs::create_dir_all(folder) {
        return Err(Failed(format!("Cannot create {}: {}", absolute(folder).display(), message(&error))));
    }

    // The disc's executables: from the disc, or already in game/ when only the update
    // is to be applied.
    let mut source = None;
    if copies {
        steps.next("Checking the disc");
        source = Some(Disc::open(disc_path).map_err(Failed)?);
    }
    let mut executables: [Vec<u8>; 2] = Default::default();
    let mut updated = [false; 2];
    for (i, title) in TITLES.iter().enumerate() {
        let read = match &mut source {
            Some(disc) => disc.find(title.xex).and_then(|file| disc.read_all(&file).ok()),
            None => fs::read(folder.join(title.xex)).ok(),
        };
        let Some(file) = read else {
            let place = if copies { disc_path.to_path_buf() } else { absolute(folder) };
            return Err(Failed(format!(
                "There is no {} in {}: it is not a Modern Warfare 2 disc.",
                title.xex,
                place.display()
            )));
        };
        let hash = image_sha256(&file);
        // An update cut short between the two leaves one of them done already.
        updated[i] = !copies && hash.as_deref() == Some(title.installed);
        if !updated[i] && hash.as_deref() != Some(title.disc) {
            return Err(Failed(wrong_disc(title.xex, &file)));
        }
        executables[i] = file;
    }

    #[cfg(not(mw2_version_tu0))]
    let (known, files) = {
        // Which disc, for its update: an executable the update was applied to keeps the
        // disc's media id.
        let infos = [xex::info(&executables[0]), xex::info(&executables[1])];
        let known = match infos {
            [Some(first), Some(second)] if first.media_id == second.media_id => {
                DISCS.iter().position(|disc| disc.media_id == first.media_id)
            }
            _ => None,
        };
        let Some(known) = known else {
            return Err(Failed(format!(
                "This disc ({:08X}) has the right game, but its title update 6 is not one this launcher knows. Use \
                 an image of the {DISC_NAMES} disc.",
                infos[0].map_or(0, |info| info.media_id)
            )));
        };
        LAST_DISC.store(known, std::sync::atomic::Ordering::Relaxed);
        let known = &DISCS[known];

        // The update, and the executables it makes, before anything is copied: what can
        // fail fails in the first seconds.
        steps.next("Getting title update 6");
        let files = get_update(known, update)?;
        for (name, hash) in known.added {
            if sha256(files.get(name).map_or(&[][..], Vec::as_slice)) != hash {
                return Err(Failed(format!(
                    "This is not the {} disc's title update 6: its {name} is missing or another version's or \
                     language's.",
                    known.name
                )));
            }
        }

        steps.next("Updating the executables");
        for (i, title) in TITLES.iter().enumerate() {
            if updated[i] {
                continue;
            }
            let patched = match files.get(title.patch) {
                Some(patch) if !patch.is_empty() => patch::apply(&executables[i], patch).ok(),
                _ => None,
            };
            match patched {
                Some(patched) if image_sha256(&patched).as_deref() == Some(title.installed) => {
                    executables[i] = patched
                }
                _ => {
                    return Err(Failed(format!(
                        "This is not title update 6: its {} does not make the expected {}.",
                        title.patch, title.xex
                    )));
                }
            }
        }
        (known, files)
    };
    #[cfg(mw2_version_tu0)]
    let _ = update;
    if shown.cancelled() {
        return Err(Cancelled);
    }

    if let Some(disc) = &mut source {
        steps.next("Copying the game files");
        copy_game(disc, disc_path, shown)?;
    }

    // The executables go last: both present, and the right ones, is what an install
    // that finished looks like.
    steps.next("Finishing");
    #[cfg(not(mw2_version_tu0))]
    for (name, _) in known.added {
        write_file(&folder.join(name), files.get(name).map_or(&[][..], Vec::as_slice))?;
    }
    for (title, executable) in TITLES.iter().zip(&executables) {
        write_file(&folder.join(title.xex), executable)?;
    }
    Ok(())
}

// ---- free disk space ---------------------------------------------------------------

#[allow(unsafe_code)]
mod space {
    use std::path::Path;

    // glibc's struct statvfs on a 64-bit system: every count a 64-bit word.
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    #[repr(C)]
    #[derive(Default)]
    struct StatVfs {
        block_size: u64,
        fragment_size: u64,
        blocks: u64,
        blocks_free: u64,
        blocks_available: u64,
        files: u64,
        files_free: u64,
        files_available: u64,
        id: u64,
        flags: u64,
        name_max: u64,
        spare: [i32; 6],
    }

    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    pub fn available(folder: &Path) -> Option<u64> {
        use std::ffi::{CString, c_char, c_int};
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn statvfs(path: *const c_char, out: *mut StatVfs) -> c_int;
        }
        let path = CString::new(folder.as_os_str().as_bytes()).ok()?;
        let mut out = StatVfs::default();
        // SAFETY: a C string, and a statvfs to fill.
        if unsafe { statvfs(path.as_ptr(), &mut out) } != 0 {
            return None;
        }
        // The blocks an unprivileged user may still write, as libstdc++ counts them.
        Some(out.blocks_available.saturating_mul(out.fragment_size))
    }

    #[cfg(windows)]
    pub fn available(folder: &Path) -> Option<u64> {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDiskFreeSpaceExW(path: *const u16, caller: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        let (mut caller, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: a NUL-terminated wide string, and three counts to fill.
        if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut caller, &mut total, &mut free) } == 0 {
            return None;
        }
        // What this user may write, quotas counted.
        Some(caller)
    }

    #[cfg(not(any(windows, all(target_os = "linux", target_pointer_width = "64"))))]
    pub fn available(_folder: &Path) -> Option<u64> {
        None
    }
}

// ---- what the window and the terminal mode call ----------------------------------

/// What game/ holds, by the executables in it.
pub fn state() -> State {
    detect()
}

/// Installs from `disc` (an image or an extracted folder), or brings the install already
/// in game/ up to date when `disc` is empty. `update` is the title update's package or a
/// folder with its files; empty downloads it. The error is the text a player reads, for
/// Failed and NoUpdate.
pub fn install(disc: &Path, update: &Path, progress: &Progress) -> (Outcome, String) {
    match run(disc, update, Shown(progress)) {
        Ok(()) => (Outcome::Done, String::new()),
        Err(Cancelled) => (Outcome::Cancelled, String::new()),
        Err(Failed(text)) => (Outcome::Failed, text),
        Err(Stop::NoUpdate(text)) => (Outcome::NoUpdate, text),
    }
}

/// Where the update of the last install's disc is downloaded from, to tell a player who
/// has to fetch it.
pub fn update_address() -> &'static str {
    update_url()
}
