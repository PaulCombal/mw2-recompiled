// A newer release of these programs: looked for when the player asks, and put in place of
// the running ones.
//
// GitHub describes the newest published release at a fixed address: its tag, and each
// archive's name, size, SHA-256 and address, which release.rs reads and compares with
// this build's (the launcher's library target, so that its tests run). The archive for
// this build's system is downloaded (download.rs), checked, unpacked with the system's
// tar, and its files swapped in; the ones they replace wait in update/ until the next
// start removes it, since a running program can be moved aside but not deleted. Starting the new launcher,
// and its waiting for this one to end (MW2_LAUNCHER_TAKES_OVER), are the window's
// (play.rs, single.rs).
//
// The window and the terminal mode call it (window.rs, terminal.rs), the install from a
// thread of its own, reporting to the same Progress an install does (setup.rs). All of it
// works in the launcher's folder, which main.rs makes the current one first.
#![deny(unsafe_code)]

use crate::download::download;
use crate::setup::{Outcome, Progress, Shown, message};
use mw2_install::crypto::Sha256;
use mw2_launcher::{Check, Newest, Release, judge, read_description};
use mw2_shaders::shader_build::CACHE_FOLDER;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

// GitHub's description of the newest published release: its tag, and for each archive
// its name, size, SHA-256 and address.
const NEWEST: &str = "https://api.github.com/repos/PaulCombal/mw2-recompiled/releases/latest";
const FOLDER: &str = "update";

// Holds the version, for the next start to say.
fn done_file() -> PathBuf {
    Path::new(FOLDER).join("installed")
}

// MW2_UPDATE_URL names another description of the same form, a mirror's or a test's file.
fn newest_url() -> String {
    std::env::var("MW2_UPDATE_URL").ok().filter(|url| !url.is_empty()).unwrap_or_else(|| NEWEST.to_string())
}

// The release the description gives, none when it could not be had.
fn look() -> (Option<Release>, Result<Check, String>) {
    let _ = fs::create_dir_all(FOLDER);
    let file = Path::new(FOLDER).join("newest.json");
    let json = match described(&file) {
        Ok(json) => json,
        Err(why) => return (None, Err(why)),
    };
    let _ = fs::remove_dir_all(FOLDER);
    let release = read_description(&json);
    keep(&release);
    let check = judge(&release);
    (Some(release), check)
}

// GitHub's description of the newest release, downloaded into `file`, which is removed
// afterwards.
fn described(file: &Path) -> Result<String, String> {
    if let Err(why) = download(&newest_url(), file) {
        return Err(format!("The newest version could not be looked up: {why}."));
    }
    // Not UTF-8 is no description: the tag found in it is then none.
    let json = fs::read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    let _ = fs::remove_file(file);
    Ok(json)
}

// What the last look found, for the game's question (--newest): in cache/ with the
// pipeline caches (shader_build.rs), not in update/, which a look and an update clear.
const NEWEST_FILE: &str = "cache/newest-release.txt";

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

// Kept whole or not at all: written aside, then put in place, so that a game asking at
// the same time reads the last one or this one.
fn keep(release: &Release) {
    let Some(newest) = Newest::of(release, now()) else { return };
    let _ = fs::create_dir_all(CACHE_FOLDER);
    let aside = format!("{NEWEST_FILE}.{}", std::process::id());
    if fs::write(&aside, newest.written()).is_err() || fs::rename(&aside, NEWEST_FILE).is_err() {
        let _ = fs::remove_file(&aside);
    }
}

/// The game's question: whether a newer release than this build is out, from what was
/// found less than a day ago (NEWEST_KEPT_FOR), or else from GitHub. "newer <version>",
/// "current", or "unknown" when it could not be looked up; a build nobody released is
/// never behind. In a folder of its own, since a look of the window's may run at the
/// same time.
pub fn newest_answer() -> String {
    if mw2_launcher::current().is_empty() {
        return "current".into();
    }
    // An older release's cache goes to cache/ before this one writes there.
    mw2_shaders::shader_build::move_former_cache();
    let kept = fs::read(NEWEST_FILE).ok().and_then(|bytes| Newest::read(&String::from_utf8_lossy(&bytes)));
    let newest = match kept.filter(|kept| kept.fresh(now())) {
        Some(kept) => kept,
        None => {
            let _ = fs::create_dir_all(CACHE_FOLDER);
            let file = Path::new(CACHE_FOLDER).join(format!("newest-{}.json", std::process::id()));
            let Ok(json) = described(&file) else { return "unknown".into() };
            let release = read_description(&json);
            keep(&release);
            let Some(newest) = Newest::of(&release, now()) else { return "unknown".into() };
            newest
        }
    };
    match newest.newer() {
        Some(version) => format!("newer {version}"),
        None => "current".into(),
    }
}

fn sha256_of(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut block) {
            Ok(0) => return Some(hash.finish_hex()),
            Ok(read) => hash.update(&block[..read]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

// Whether this program has this standard stream to hand on. A Windows program opened
// from the desktop has none, and one it would pass on that is not there fails the start
// (as spawn.rs does for the game it starts): those are left unconnected
// instead. Elsewhere a stream is always handed on.
#[cfg(windows)]
#[allow(unsafe_code)]
fn has_stream(which: u32) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetFileType(handle: *mut c_void) -> u32;
        fn SetLastError(code: u32);
        fn GetLastError() -> u32;
    }
    const FILE_TYPE_UNKNOWN: u32 = 0;
    // SAFETY: plain calls on this process's own standard handles; GetFileType only
    // reads the handle it is given, which may be any value.
    unsafe {
        let handle = GetStdHandle(which);
        if handle.is_null() || handle as isize == -1 {
            return false;
        }
        SetLastError(0);
        GetFileType(handle) != FILE_TYPE_UNKNOWN || GetLastError() == 0
    }
}

fn stream(which: u32) -> std::process::Stdio {
    #[cfg(windows)]
    if !has_stream(which) {
        return std::process::Stdio::null();
    }
    let _ = which;
    std::process::Stdio::inherit()
}

// Windows 10 and later have tar as every other system does, and theirs reads a .zip.
fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    use std::process::Command;
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE: (DWORD)-10, -11, -12.
    let status = Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .stdin(stream(-10i32 as u32))
        .stdout(stream(-11i32 as u32))
        .stderr(stream(-12i32 as u32))
        .status()
        .map_err(|_| "The update could not be unpacked: there is no tar program on this system.".to_string())?;
    // As SDL's process wait reports one a signal ended: the signal's number, negated.
    #[cfg(unix)]
    let code = {
        use std::os::unix::process::ExitStatusExt;
        status.code().or(status.signal().map(|signal| -signal)).unwrap_or(-1)
    };
    #[cfg(not(unix))]
    let code = status.code().unwrap_or(-1);
    if code != 0 {
        return Err(format!("The update could not be unpacked (tar's exit code {code})."));
    }
    Ok(())
}

// Why an update stopped: what Install returns but Done, and what the player reads.
enum Stop {
    Cancelled,
    Failed(String),
}

fn install(release: &Release, shown: Shown<'_>) -> Result<(), Stop> {
    let _ = fs::remove_dir_all(FOLDER);
    let folder = Path::new(FOLDER);
    let (fresh, old, archive) = (folder.join("new"), folder.join("old"), folder.join(&release.archive));
    if let Err(e) = fs::create_dir_all(&fresh).and_then(|()| fs::create_dir_all(&old)) {
        return Err(Stop::Failed(format!("Cannot write beside the launcher: {}", message(&e))));
    }
    // What a stop leaves: nothing.
    let result = swap_in(release, shown, &fresh, &old, &archive);
    if result.is_err() {
        let _ = fs::remove_dir_all(FOLDER);
    }
    result
}

fn swap_in(release: &Release, shown: Shown<'_>, fresh: &Path, old: &Path, archive: &Path) -> Result<(), Stop> {
    shown.begin(3);
    shown.step(1, "Downloading the new version");
    shown.detail(&format!("{:.0} MB", release.size as f64 / 1e6));
    if let Err(why) = download(&release.url, archive) {
        return Err(Stop::Failed(format!("The new version could not be downloaded: {why}.")));
    }
    if shown.cancelled() {
        return Err(Stop::Cancelled);
    }

    shown.step(2, "Checking it");
    if sha256_of(archive).is_none_or(|sha256| sha256 != release.sha256) {
        return Err(Stop::Failed("The download is not the file the release describes. Try again.".into()));
    }
    unpack(archive, fresh).map_err(Stop::Failed)?;
    // The archive holds one folder, with the files in it.
    let nothing = || Stop::Failed("The update holds nothing to install.".into());
    let folder = fs::read_dir(fresh)
        .ok()
        .and_then(|entries| entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).last())
        .ok_or_else(nothing)?;
    if shown.cancelled() {
        return Err(Stop::Cancelled);
    }

    // Past here nothing is asked: a swap is quick, and half of one is no place to stop.
    shown.step(3, "Installing");
    // The name, and whether one was there before.
    let mut swapped: Vec<(PathBuf, bool)> = Vec::new();
    let undo = |swapped: &[(PathBuf, bool)]| {
        for (name, there) in swapped.iter().rev() {
            let _ = fs::remove_file(name);
            if *there {
                let _ = fs::rename(old.join(name), name);
            }
        }
    };
    let entries = fs::read_dir(&folder).map(|entries| entries.flatten().collect::<Vec<_>>()).unwrap_or_default();
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = PathBuf::from(entry.file_name());
        let there = name.exists();
        let mut failed = if there { fs::rename(&name, old.join(&name)).err() } else { None };
        if failed.is_none() {
            failed = fs::rename(&path, &name).err();
            if failed.is_some() && there {
                let _ = fs::rename(old.join(&name), &name);
            }
        }
        if let Some(e) = failed {
            undo(&swapped);
            return Err(Stop::Failed(format!("Cannot replace {}: {}", name.to_string_lossy(), message(&e))));
        }
        swapped.push((name, there));
    }
    if swapped.is_empty() {
        return Err(nothing());
    }
    let _ = fs::write(done_file(), &release.version);
    Ok(())
}

// What the last update left goes: the version it installed when this is the first start
// since.
fn finish() -> String {
    // The first word of the file.
    let version = fs::read(done_file())
        .map(|bytes| String::from_utf8_lossy(&bytes).split_whitespace().next().unwrap_or("").to_string())
        .unwrap_or_default();
    // The launcher this one replaced may still be closing, and its file cannot go
    // before it has: the next start tries again.
    let _ = fs::remove_dir_all(FOLDER);
    version
}

// ---- what the window and the terminal mode call --------------------------------

/// Looks for a newer release. A description that could not be had changes
/// nothing in `release`, and one without this system's archive only the version. The
/// error is the text a player reads.
pub fn look_for(release: &mut Release) -> Result<Check, String> {
    let (found, check) = look();
    if let Some(found) = found {
        release.version = found.version;
        // A matched archive's name is never empty.
        if !found.archive.is_empty() {
            release.archive = found.archive;
            release.sha256 = found.sha256;
            release.url = found.url;
            release.size = found.size;
        }
    }
    check
}

/// Blocks until the release is in place, or says why not. The caller starts the new
/// launcher.
pub fn install_release(release: &Release, progress: &Progress) -> (Outcome, String) {
    match install(release, Shown(progress)) {
        Ok(()) => (Outcome::Done, String::new()),
        Err(Stop::Cancelled) => (Outcome::Cancelled, String::new()),
        Err(Stop::Failed(text)) => (Outcome::Failed, text),
    }
}

/// Removes what the last update left: the version it installed when this is the first
/// start since.
pub fn finish_last() -> String {
    finish()
}
