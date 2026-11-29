// The mods screen's work outside the window: the mods in mods/ beside the launcher, which
// MW2_MODS enables in the order it names them, each for one game or both (the game reads both: src/runtime/mods.rs,
// docs/mods.md); a mod added from a zip file or from a URL; one turned on or off; one
// removed.
//
// Adding runs on a job's thread and touches only mods/. Turning on writes .env, which
// only the window's thread does.

use crate::boundary::{path_of, utf8};
use crate::catalogue::{self, About};
use crate::download;
use crate::settings;
use crate::setup::Progress;
use mw2_mapport::text;
use mw2_mapport::zip::Zip;
use std::fs;
use std::path::{Path, PathBuf};

/// Beside the launcher, next to game/: where the game looks for them.
pub fn folder() -> PathBuf {
    PathBuf::from("mods")
}

pub use mw2_shaders::marker::ModGame;

#[derive(Clone)]
pub struct Mod {
    pub name: Vec<u8>,
    /// The game that loads it, or Both; None while it is disabled.
    pub game: Option<ModGame>,
    /// Its place among those enabled, from 1: a later one decides over an earlier one.
    pub order: usize,
    pub campaign_settings: usize, // lines of sp.cfg
    pub multiplayer_settings: usize,
    pub files: Vec<Vec<u8>>, // the others, by their path in the mod's folder
    pub about: About,        // its mod.toml's, which a curated mod has (catalogue.rs)
}

// Whether MW2_MODS's name is the folder's: as the system compares names, without case
// on Windows.
fn same_name(a: &[u8], b: &[u8]) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

// MW2_MODS's entries, in its order: each mod's name and the game that loads it. A name
// written twice by hand counts once, where it first is, as the game's lookup takes it
// (marker::mod_folders).
fn named() -> Vec<(Vec<u8>, ModGame)> {
    let mut entries: Vec<(Vec<u8>, ModGame)> = Vec::new();
    for (name, game) in mw2_shaders::marker::mod_entries(&settings::mods()) {
        if !entries.iter().any(|(n, _)| same_name(n, name)) {
            entries.push((name.to_vec(), game));
        }
    }
    entries
}

fn setting_lines(file: &Path) -> usize {
    fs::read(file)
        .map_or(0, |text| text.split(|&byte| byte == b'\n').filter(|line| !line.trim_ascii().is_empty()).count())
}

// Every file below `folder`, by its path from `root`, '/' between names.
fn files_below(root: &Path, folder: &Path, out: &mut Vec<Vec<u8>>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // A real folder only: a link to one could lead back up and never end.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            files_below(root, &path, out);
        } else if !path.is_file() {
            continue;
        } else if let Ok(relative) = path.strip_prefix(root) {
            let mut name = utf8(relative);
            for byte in &mut name {
                if *byte == b'\\' {
                    *byte = b'/';
                }
            }
            out.push(name);
        }
    }
}

/// The mods in mods/, by name; a folder whose name starts with '.' is the launcher's own.
pub fn list() -> Vec<Mod> {
    let on = named();
    let mut mods = Vec::new();
    let Ok(entries) = fs::read_dir(folder()) else { return mods };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = utf8(Path::new(&entry.file_name()));
        // Nor one MW2_MODS could not name: a comma ends a name, a colon names its game, and
        // spaces around it go.
        if !path.is_dir()
            || name.first() == Some(&b'.')
            || name.contains(&b',')
            || name.contains(&b':')
            || name.trim_ascii() != name
        {
            continue;
        }
        let mut files = Vec::new();
        files_below(&path, &path, &mut files);
        files.retain(|file| file != b"sp.cfg" && file != b"mp.cfg" && file != b"mod.toml");
        files.sort();
        let at = on.iter().position(|(n, _)| same_name(n, &name));
        mods.push(Mod {
            game: at.map(|at| on[at].1),
            order: at.map_or(0, |at| at + 1),
            campaign_settings: setting_lines(&path.join("sp.cfg")),
            multiplayer_settings: setting_lines(&path.join("mp.cfg")),
            files,
            about: catalogue::about(&path),
            name,
        });
    }
    mods.sort_by_key(|m| m.name.to_ascii_lowercase());
    mods
}

/// Enables a mod for a game, or Both, or disables it (None). One enabled keeps its place
/// among the others; one newly enabled goes after them.
pub fn set_game(name: &[u8], game: Option<ModGame>) {
    let mut entries = named();
    match (entries.iter().position(|(n, _)| same_name(n, name)), game) {
        (Some(at), Some(game)) => entries[at].1 = game,
        (Some(at), None) => {
            entries.remove(at);
        }
        (None, Some(game)) => entries.push((name.to_vec(), game)),
        (None, None) => {}
    }
    let list: Vec<Vec<u8>> = entries
        .into_iter()
        .map(|(name, game)| match game {
            ModGame::Both => name,
            ModGame::Campaign => [&name[..], b":sp"].concat(),
            ModGame::Multiplayer => [&name[..], b":mp"].concat(),
        })
        .collect();
    settings::set_mods(&list.join(&b','));
}

/// A mod just added, enabled for the game its mod.toml names (a curated mod's), else for
/// both.
pub fn enable_new(name: &[u8]) {
    let game = match catalogue::about(&folder().join(path_of(name))).game.as_slice() {
        b"campaign" => ModGame::Campaign,
        b"multiplayer" => ModGame::Multiplayer,
        _ => ModGame::Both,
    };
    set_game(name, Some(game));
}

// A name MW2_MODS can carry and a folder can have: letters, digits, '-', '_' and '.', the
// rest made one '_', not starting with '.' or '_' nor ending with '_'; at most 64 bytes.
fn clean_name(name: &[u8]) -> Vec<u8> {
    let mut clean: Vec<u8> = name
        .iter()
        .take(64)
        .map(|&byte| if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') { byte } else { b'_' })
        .collect();
    clean.dedup_by(|a, b| *a == b'_' && *b == b'_');
    while clean.first().is_some_and(|&byte| byte == b'.' || byte == b'_') {
        clean.remove(0);
    }
    while clean.last() == Some(&b'_') {
        clean.pop();
    }
    clean
}

// An entry's path below the mod's folder, its names the zip's; None for one that would
// leave the folder (an absolute path, a drive, a "..") or is a folder itself.
fn entry_path(name: &[u8]) -> Option<Vec<Vec<u8>>> {
    if name.ends_with(b"/") || name.ends_with(b"\\") {
        return None;
    }
    let parts: Vec<Vec<u8>> = name
        .split(|&byte| byte == b'/' || byte == b'\\')
        .filter(|part| !part.is_empty() && *part != b".")
        .map(<[u8]>::to_vec)
        .collect();
    let refused = |part: &Vec<u8>| part == b".." || part.contains(&b':') || part.contains(&0);
    if parts.is_empty() || name.starts_with(b"/") || name.starts_with(b"\\") || parts.iter().any(refused) {
        return None;
    }
    Some(parts)
}

// Whether the game folder beside the launcher has a folder of that name, in any case.
fn game_has_folder(name: &[u8]) -> bool {
    let Ok(entries) = fs::read_dir("game") else { return false };
    entries
        .flatten()
        .any(|entry| entry.path().is_dir() && utf8(Path::new(&entry.file_name())).eq_ignore_ascii_case(name))
}

/// What adding a mod came to.
pub struct Added {
    pub name: Vec<u8>,
    pub replaced: bool, // a mod of that name was there, and this one took its place
}

/// The mod a zip archive holds put in mods/: the archive's one folder when everything in it
/// is in one (a mod zipped with its folder, a repository's archive), named after that
/// folder; else everything, named `name` (the archive's own name). A mod of the same name is
/// replaced. macOS's __MACOSX folder is left out. With `must_be`, an archive whose mod is
/// named otherwise is refused before anything is unpacked.
pub fn add_zip(
    zip_file: &Path,
    name: &[u8],
    must_be: Option<&[u8]>,
    progress: Option<&Progress>,
) -> Result<Added, Vec<u8>> {
    let zip = Zip::open(zip_file).map_err(|error| error.text().as_bytes().to_vec())?;
    let mut entries: Vec<(usize, Vec<Vec<u8>>)> = Vec::new();
    for (index, entry) in zip.names().iter().enumerate() {
        let bytes = text::bytes(entry);
        let Some(parts) = entry_path(&bytes) else {
            if !bytes.ends_with(b"/") && !bytes.ends_with(b"\\") {
                return Err([&b"The archive has a file outside its folder: "[..], &bytes].concat());
            }
            continue;
        };
        if parts[0] == b"__MACOSX" {
            continue;
        }
        entries.push((index, parts));
    }
    if entries.is_empty() {
        return Err(b"The archive is empty.".to_vec());
    }
    let first = entries[0].1[0].clone();
    // Not a folder of the game's, whose files the mod would stand in for at that path.
    let in_one_folder =
        entries.iter().all(|(_, parts)| parts.len() > 1 && parts[0] == first) && !game_has_folder(&first);
    let name = clean_name(if in_one_folder { &first } else { name });
    if name.is_empty() {
        return Err(b"The archive gives the mod no name.".to_vec());
    }
    if let Some(must_be) = must_be
        && name != must_be
    {
        return Err(cat(&[b"The archive holds the mod ", &name, b", not ", must_be, b". Nothing was changed."]));
    }

    // Unpacked beside, then put in place, so that a failure leaves the mod there as it was.
    let root = folder();
    let unpacking = root.join(".adding");
    let _ = fs::remove_dir_all(&unpacking);
    let unpacked = (|| -> Result<(), Vec<u8>> {
        for (index, parts) in &entries {
            let parts = if in_one_folder { &parts[1..] } else { &parts[..] };
            if let Some(progress) = progress {
                if progress.cancelled() {
                    return Err(b"stopped".to_vec());
                }
                progress.detail(&parts.join(&b'/'));
            }
            let mut path = unpacking.clone();
            for part in parts {
                path.push(path_of(part));
            }
            let bytes = zip.read(*index).map_err(|error| error.text().as_bytes().to_vec())?;
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string().into_bytes())?;
            }
            fs::write(&path, bytes).map_err(|error| error.to_string().into_bytes())?;
        }
        Ok(())
    })();
    if let Err(why) = unpacked {
        let _ = fs::remove_dir_all(&unpacking);
        return Err(why);
    }
    // The one it replaces is moved aside first, and back should the new one not go in.
    let target = root.join(path_of(&name));
    let replaced = target.exists();
    let aside = root.join(".replaced");
    let _ = fs::remove_dir_all(&aside);
    if replaced && let Err(error) = fs::rename(&target, &aside) {
        let _ = fs::remove_dir_all(&unpacking);
        return Err(format!("The mod there could not be replaced: {error}").into_bytes());
    }
    if let Err(error) = fs::rename(&unpacking, &target) {
        if replaced {
            let _ = fs::rename(&aside, &target);
        }
        let _ = fs::remove_dir_all(&unpacking);
        return Err(format!("The mod could not be put in place: {error}").into_bytes());
    }
    let _ = fs::remove_dir_all(&aside);
    Ok(Added { name, replaced })
}

/// The name a URL gives its file: its last name, decoded, without the query, the fragment or
/// ".zip".
fn url_name(url: &[u8]) -> Vec<u8> {
    let end = url.iter().position(|&byte| byte == b'?' || byte == b'#').unwrap_or(url.len());
    let path = &url[..end];
    let last = path.rsplit(|&byte| byte == b'/').find(|part| !part.is_empty()).unwrap_or(b"mod");
    // %XX as the byte it stands for.
    let mut name = Vec::new();
    let mut i = 0;
    while i < last.len() {
        let hex = |at: usize| last.get(at).and_then(|&byte| (byte as char).to_digit(16));
        if last[i] == b'%'
            && let (Some(high), Some(low)) = (hex(i + 1), hex(i + 2))
        {
            name.push((high * 16 + low) as u8);
            i += 3;
        } else {
            name.push(last[i]);
            i += 1;
        }
    }
    name.strip_suffix(b".zip").map(<[u8]>::to_vec).unwrap_or(name)
}

/// Whether the text is a URL the download takes: http or https.
pub fn is_url(text: &[u8]) -> bool {
    let lower = text.to_ascii_lowercase();
    (lower.starts_with(b"https://") || lower.starts_with(b"http://")) && lower.len() > 8
}

/// A zip archive downloaded and added as add_zip adds one.
pub fn add_url(url: &[u8], progress: Option<&Progress>) -> Result<Added, Vec<u8>> {
    add_url_checked(url, None, progress)
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// What a listed mod's archive must be: its SHA-256 (lowercase hex) and its mod's name.
pub struct Expected<'a> {
    pub sha256: &'a [u8],
    pub name: &'a [u8],
}

/// The same, the archive refused unless it is what `expected` says when that is given.
pub fn add_url_checked(url: &[u8], expected: Option<Expected>, progress: Option<&Progress>) -> Result<Added, Vec<u8>> {
    if !is_url(url) && !(expected.is_some() && url.starts_with(b"file://")) {
        return Err(b"That is not a web address: it starts with https://.".to_vec());
    }
    if let Some(progress) = progress {
        progress.begin(2);
        progress.step(1, b"Downloading");
        progress.detail(url);
    }
    fs::create_dir_all(folder()).map_err(|error| error.to_string().into_bytes())?;
    let archive = folder().join(".download.zip");
    let text = String::from_utf8_lossy(url).into_owned();
    download::download(&text, &archive).map_err(|why| format!("The download failed: {why}.").into_bytes())?;
    if let Some(progress) = progress {
        if progress.cancelled() {
            let _ = fs::remove_file(&archive);
            return Err(b"stopped".to_vec());
        }
        progress.step(2, b"Unpacking");
    }
    if let Some(expected) = &expected
        && catalogue::sha256_of(&archive).as_deref() != Some(expected.sha256)
    {
        let _ = fs::remove_file(&archive);
        return Err(
            b"The downloaded archive is not the one the list of mods names (its SHA-256 differs). Nothing was \
                     changed."
                .to_vec(),
        );
    }
    let added = add_zip(&archive, &url_name(url), expected.map(|expected| expected.name), progress);
    let _ = fs::remove_file(&archive);
    added
}

/// A zip file added, its name the file's.
pub fn add_file(zip_file: &Path, progress: Option<&Progress>) -> Result<Added, Vec<u8>> {
    if let Some(progress) = progress {
        progress.begin(1);
        progress.step(1, b"Unpacking");
    }
    let stem = zip_file.file_stem().map(|stem| utf8(Path::new(stem))).unwrap_or_default();
    fs::create_dir_all(folder()).map_err(|error| error.to_string().into_bytes())?;
    add_zip(zip_file, &stem, None, progress)
}

/// The mod's folder deleted, and the mod turned off.
pub fn remove(name: &[u8]) -> Result<(), Vec<u8>> {
    set_game(name, None);
    fs::remove_dir_all(folder().join(path_of(name))).map_err(|error| error.to_string().into_bytes())
}
