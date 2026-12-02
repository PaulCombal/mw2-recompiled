// Mods: MW2_MODS="<name>,<name>" names folders in mods/, beside the game folder, that
// change the game without changing its files (docs/mods.md).
//
// A mod is two things, either or both:
//   - settings: sp.cfg (the campaign) or mp.cfg (the multiplayer), console commands
//     the title runs after its own startup configs (hooks/mods.rs);
//   - files: every other file of the folder stands in for the game's file of the same
//     path, or is one the game asks for and has not got -- a fastfile, a movie -- by
//     the lookup every open goes through (kernel/files.rs). A fastfile so served may be
//     unsigned, as a fastfile anyone else makes is (hooks/unsigned_fastfiles.rs); a
//     script (.gsc), which the title compiles out of its zones without an open, by the
//     same lookup (hooks/mod_scripts.rs), and its scripts can call functions the title has
//     not, to drive bots and to read and write its scriptdata/ (hooks/script_functions.rs).
//
// The list is in the order it is given, and a later mod decides over an earlier one:
// its settings run after, and its file is the one a path finds.

use crate::env;
use crate::log::{c_string, log_info, log_warn};
use crate::runtime::kernel::files;
use mw2_install::crypto::Sha256;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Mod {
    pub name: CString,
    pub folder: PathBuf,
}

use mw2_shaders::marker::{self, ModGame};

// This game, as MW2_MODS names it ("name:sp", "name:mp").
const THIS_GAME: ModGame = if cfg!(mw2_title_mp) { ModGame::Multiplayer } else { ModGame::Campaign };

fn named(game: ModGame) -> Vec<Mod> {
    let Some(list) = env::text(c"MW2_MODS") else { return Vec::new() };
    marker::mod_folders(&files::game_root(), list.to_bytes(), game)
        .into_iter()
        .map(|folder| Mod { name: c_string(folder.file_name().unwrap_or_default().as_encoded_bytes()), folder })
        .collect()
}

/// The mods MW2_MODS names for this game (`name`, or `name:sp` in the campaign and
/// `name:mp` in the multiplayer) whose folder is there, in its order. Read at the first
/// look, after the game folder is known (run.rs).
pub fn mods() -> &'static [Mod] {
    static MODS: OnceLock<Vec<Mod>> = OnceLock::new();
    MODS.get_or_init(|| {
        let mods = named(THIS_GAME);
        if let Some(list) = env::text(c"MW2_MODS") {
            for (name, game) in marker::mod_entries(list.to_bytes()) {
                if (game == ModGame::Both || game == THIS_GAME) && !mods.iter().any(|m| m.name.as_bytes() == name) {
                    log_warn!("mods: no folder mods/%s beside the game folder", c_string(name).as_c_str());
                }
            }
        }
        for m in &mods {
            log_info!(
                "mods: %s, from %s",
                m.name.as_c_str(),
                c_string(m.folder.as_os_str().as_encoded_bytes()).as_c_str()
            );
        }
        mods
    })
}

/// Every mod MW2_MODS names, for either game: the shader cache holds both games' shaders,
/// and the launcher's compile pass reads them all (shaders/src/marker.rs).
pub fn shader_folders() -> Vec<PathBuf> {
    named(ModGame::Both).into_iter().map(|m| m.folder).collect()
}

// The settings file of this title.
const SETTINGS: &str = if cfg!(mw2_title_mp) { "mp.cfg" } else { "sp.cfg" };

/// Each mod's settings, the lines of its sp.cfg or mp.cfg, in the order they run: the
/// mod's name and one line, without its line end. Blank lines are left out. Read once.
pub fn settings() -> &'static [(&'static CStr, CString)] {
    static LINES: OnceLock<Vec<(&'static CStr, CString)>> = OnceLock::new();
    LINES.get_or_init(|| {
        let mut lines = Vec::new();
        for m in mods() {
            let Ok(text) = fs::read(m.folder.join(SETTINGS)) else { continue };
            // Notepad's "UTF-8 with BOM" starts the first line with one.
            let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&text);
            for line in text.split(|&byte| byte == b'\n') {
                let line = line.strip_suffix(b"\r").unwrap_or(line).trim_ascii();
                if let Ok(line) = CString::new(line)
                    && !line.is_empty()
                {
                    lines.push((m.name.as_c_str(), line));
                }
            }
        }
        lines
    })
}

// The other title's settings file, which this one never reads; and what the mod keeps for
// itself (marker::mods_own_file): a copy that edited its waypoints, which only the host's
// scripts read, still plays with the others.
const OTHER_SETTINGS: &[u8] = if cfg!(mw2_title_mp) { b"sp.cfg" } else { b"mp.cfg" };

// Every file below `folder`, by its path from `root`: lowercase, '/' between names, as
// the lookup finds it whatever the case of the title's path.
fn files_below(root: &Path, folder: &Path, out: &mut Vec<(Vec<u8>, PathBuf)>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // A real folder only: a link to one could lead back up and never end.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            files_below(root, &path, out);
        } else if !path.is_file() {
            continue;
        } else if let Ok(relative) = path.strip_prefix(root) {
            let mut name = relative.as_os_str().as_encoded_bytes().to_ascii_lowercase();
            for byte in &mut name {
                if *byte == b'\\' {
                    *byte = b'/';
                }
            }
            out.push((name, path));
        }
    }
}

// The file's SHA-256, in hex, read a block at a time: a mod's fastfile can be large.
fn sha256_of(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut block) {
            Ok(0) => return Some(hash.finish_hex()),
            Ok(read) => hash.update(&block[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

// The files' hashes kept from the last start, in mods/.hashes, so that a start hashes
// only a file that changed: a line a file, "<sha256> <size> <modified, ns> <path from
// mods/>", the path last as it may hold spaces. Both games keep theirs in it; one that is
// gone is dropped. A file the folder cannot take is not kept, and every start hashes all.
struct Hashes {
    file: PathBuf,
    known: BTreeMap<PathBuf, (u64, u128, String)>,
    changed: bool,
}

impl Hashes {
    fn read(root: &Path) -> Hashes {
        let file = root.join(".hashes");
        let mut known = BTreeMap::new();
        if let Ok(text) = fs::read_to_string(&file) {
            for line in text.lines() {
                let mut fields = line.splitn(4, ' ');
                if let (Some(hash), Some(size), Some(modified), Some(path)) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                    && let (Ok(size), Ok(modified)) = (size.parse(), modified.parse())
                    && hash.len() == 64
                {
                    known.insert(root.join(path), (size, modified, hash.to_string()));
                }
            }
        }
        Hashes { file, known, changed: false }
    }

    fn of(&mut self, path: &Path) -> Option<String> {
        let metadata = fs::metadata(path).ok()?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        if let Some((size, when, hash)) = self.known.get(path)
            && *size == metadata.len()
            && *when == modified
        {
            return Some(hash.clone());
        }
        let hash = sha256_of(path)?;
        self.known.insert(path.to_path_buf(), (metadata.len(), modified, hash.clone()));
        self.changed = true;
        Some(hash)
    }

    fn write(mut self) {
        let before = self.known.len();
        self.known.retain(|path, _| path.is_file());
        if !self.changed && self.known.len() == before {
            return;
        }
        let Some(root) = self.file.parent() else { return };
        let mut text = String::new();
        for (path, (size, modified, hash)) in &self.known {
            let Ok(relative) = path.strip_prefix(root) else { continue };
            let Some(relative) = relative.to_str() else { continue };
            if !relative.contains('\n') {
                text.push_str(&format!("{hash} {size} {modified} {relative}\n"));
            }
        }
        // Written beside and renamed, so that the other game never reads half of it.
        let partial = root.join(format!(".hashes.{}", std::process::id()));
        if fs::write(&partial, text).is_err() || fs::rename(&partial, &self.file).is_err() {
            let _ = fs::remove_file(&partial);
        }
    }
}

// What the mods come to online: the fingerprint, and the mods it counts.
struct Online {
    fingerprint: Option<String>,
    #[cfg_attr(not(T_NET_OutOfBandPrint), allow(dead_code))]
    counted: Vec<Vec<u8>>,
}

fn online() -> &'static Online {
    static ONLINE: OnceLock<Online> = OnceLock::new();
    ONLINE.get_or_init(|| {
        let started = std::time::Instant::now();
        let mut hash = Sha256::new();
        let mut counted = Vec::new();
        let mut hashes = Hashes::read(&files::game_root().parent().unwrap_or(Path::new("")).join("mods"));
        for m in mods() {
            let mut files = Vec::new();
            files_below(&m.folder, &m.folder, &mut files);
            files.retain(|(name, _)| name.as_slice() != OTHER_SETTINGS && !marker::mods_own_file(name));
            files.sort();
            if files.is_empty() {
                continue;
            }
            counted.push(m.name.as_bytes().to_vec());
            hash.update(b"mod\0");
            for (name, path) in files {
                hash.update(&name);
                hash.update(&[0]);
                match hashes.of(&path) {
                    Some(file_hash) => hash.update(file_hash.as_bytes()),
                    None => log_warn!(
                        "mods: %s could not be read",
                        c_string(path.as_os_str().as_encoded_bytes()).as_c_str()
                    ),
                }
            }
        }
        hashes.write();
        let fingerprint = (!counted.is_empty()).then(|| hash.finish_hex());
        if let Some(fingerprint) = &fingerprint {
            log_info!(
                "mods: online, this copy plays only with copies of the same mods (%s, hashed in %u ms)",
                c_string(fingerprint.as_bytes()).as_c_str(),
                started.elapsed().as_millis() as u32
            );
        }
        Online { fingerprint, counted }
    })
}

/// What two copies must share to play together online: a SHA-256, in hex, over every
/// file of the mods that are on that this title can load -- its settings file and the
/// files that stand in for the game's -- by path and contents (each file's own SHA-256,
/// kept from start to start while its size and date stay: Hashes), mod after mod in
/// their order. None without one: a copy without mods plays with every copy of its
/// release, as before mods were. Read once, at the first look (version::network).
pub fn fingerprint() -> Option<&'static str> {
    online().fingerprint.as_deref()
}

/// The names of the mods the fingerprint counts, separated by commas.
#[cfg(T_NET_OutOfBandPrint)]
pub fn names() -> Vec<u8> {
    online().counted.join(&b", "[..])
}
