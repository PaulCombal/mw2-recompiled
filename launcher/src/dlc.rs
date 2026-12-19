// The map packs: the multiplayer's downloadable content, Xbox 360 content packages of the
// Marketplace's (type 2) for the title 41560817, which the DOWNLOADABLE CONTENT screen adds, lists and
// removes. A pack is added from the package itself or from a zip holding it, and installed
// by taking its files out into `dlc/<its file name>/` beside the game folder, with
// `dlc/<its file name>.txt` beside that: the package's display name on the first line, its
// licence mask in hexadecimal on the second. The game lists those as the console's
// downloaded content and mounts each as a drive, as the title asks
// (src/runtime/kernel/content.rs); its shaders are compiled with the game's, as the
// compile pass reads the packs' fastfiles too (mw2_shaders::marker::dlc_folders).
//
// A pack is known by what it is, not by its file's name: a package (LIVE or PIRS) of the
// title's, of the Marketplace's type, holding the dlc<n>.id file the title names a map pack
// by.

use crate::boundary::utf8;
use crate::setup::Progress;
use mw2_install::stfs::Package;
use mw2_shaders::marker;
use mw2_mapport::zip::Zip;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

// Text of any of the kinds a message is made of, one after the other, as bytes.
macro_rules! cat {
    ($($part:expr),* $(,)?) => {{
        let mut text: Vec<u8> = Vec::new();
        $(text.extend_from_slice(AsRef::<[u8]>::as_ref(&$part));)*
        text
    }};
}

const TITLE: u32 = 0x4156_0817;
const MARKETPLACE: u32 = 2;
// Where a package's header keeps what is looked at.
const LICENCES: usize = 0x22C; // 16 of { licensee u64, bits u32, flags u32 }
const CONTENT_ID: usize = 0x32C; // 20 bytes
const CONTENT_TYPE: usize = 0x344;
const TITLE_ID: usize = 0x360;
const DISPLAY_NAME: usize = 0x411; // UTF-16BE, 64 characters for the first language
const HEADER: usize = 0x971A;
// The longest file name the console's content data holds.
const FILE_NAME_MAX: usize = 42;

/// A map pack the game knows: the file in its package that names it, its name, its maps.
pub struct MapPack {
    pub id: &'static str,
    pub name: &'static str,
    pub maps: &'static str,
}

pub const MAP_PACKS: [MapPack; 2] = [
    MapPack { id: "dlc1.id", name: "Stimulus Package", maps: "Bailout, Crash, Overgrown, Salvage and Storm" },
    MapPack { id: "dlc2.id", name: "Resurgence Package", maps: "Carnival, Fuel, Strike, Trailer Park and Vacant" },
];

fn root() -> PathBuf {
    PathBuf::from("dlc")
}

/// The installed package that is MAP_PACKS[index], by its file name; None when it is not
/// installed.
pub fn installed(index: usize) -> Option<String> {
    let root = root();
    let entries = fs::read_dir(&root).ok()?;
    let mut found: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| marker::is_dlc_folder(&root, name) && root.join(name).join(MAP_PACKS[index].id).is_file())
        .collect();
    found.sort();
    found.into_iter().next()
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

// What makes a package one of the title's downloadable ones: an error says what it is not.
fn check_header(data: &[u8]) -> Result<(), &'static str> {
    if data.len() < HEADER || !(data.starts_with(b"LIVE") || data.starts_with(b"PIRS")) {
        return Err("It is not an Xbox 360 content package.");
    }
    if be32(data, TITLE_ID) != TITLE {
        return Err("It is an Xbox 360 content package of another game.");
    }
    if be32(data, CONTENT_TYPE) != MARKETPLACE {
        return Err("It is a content package of Modern Warfare 2's, but not downloadable content.");
    }
    Ok(())
}

// The zip entry holding the package: the one whose path is the console's for the title's
// downloadable content, 41560817/00000002/<file>, or else the only one.
fn zip_entry(zip: &Zip) -> Option<usize> {
    let names = zip.names();
    let wanted = |name: &String| name.replace('\\', "/").to_ascii_uppercase().contains("41560817/00000002/");
    names.iter().position(wanted).or_else(|| (names.len() == 1).then_some(0))
}

/// Whether the file dropped is a map pack's, a package or a zip holding one, by its first
/// bytes and, for a zip, its entries' names: cheap, as a drop on any screen asks it.
pub fn looks_like_pack(path: &Path) -> bool {
    let mut head = [0u8; TITLE_ID + 4];
    let Ok(mut file) = fs::File::open(path) else { return false };
    if file.read_exact(&mut head).is_ok() && (head.starts_with(b"LIVE") || head.starts_with(b"PIRS")) {
        return be32(&head, TITLE_ID) == TITLE && be32(&head, CONTENT_TYPE) == MARKETPLACE;
    }
    head.starts_with(b"PK")
        && Zip::open(path).is_ok_and(|zip| {
            zip.names().iter().any(|name| name.replace('\\', "/").to_ascii_uppercase().contains("41560817/00000002/"))
        })
}

// A name the console's content data holds and a folder can have: up to 42 letters and
// digits.
fn usable_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= FILE_NAME_MAX && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// What adding a pack came to: the message, and whether it was added.
pub struct Added {
    pub said: Vec<u8>,
    pub ok: bool,
}

fn refused(said: impl Into<Vec<u8>>) -> Added {
    Added { said: said.into(), ok: false }
}

/// Installs the map pack in `path`, a package or a zip holding one. One already installed
/// is replaced.
pub fn add(path: &Path, progress: &Progress) -> Added {
    progress.begin(2);
    progress.step(1, b"Reading the DLC");
    progress.detail(&utf8(Path::new(path.file_name().unwrap_or_default())));
    // The package's bytes and the name it came with.
    let (data, given) = if Zip::open(path).is_ok_and(|zip| zip_entry(&zip).is_some()) {
        let zip = match Zip::open(path) {
            Ok(zip) => zip,
            Err(_) => return refused(&b"The zip file could not be read."[..]),
        };
        let Some(index) = zip_entry(&zip) else { return refused(&b"The zip file holds no DLC."[..]) };
        let name = zip.names()[index].replace('\\', "/");
        match zip.read(index) {
            Ok(data) => (data, name.rsplit('/').next().unwrap_or_default().to_string()),
            Err(error) => return refused(cat!("The zip file could not be read: ", error.to_string(), ".")),
        }
    } else {
        match fs::read(path) {
            Ok(data) => (data, path.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string()),
            Err(error) => return refused(cat!("The file could not be read: ", error.to_string(), ".")),
        }
    };
    if progress.cancelled() {
        return refused(&b"Adding the DLC was stopped. Nothing was changed."[..]);
    }
    if let Err(not) = check_header(&data) {
        return refused(cat!(not, " DLC is the Xbox 360 package Modern Warfare 2's Marketplace downloaded, or a zip holding it."));
    }

    // The console names a package by its content id; its own name is kept when it is
    // one the console's content data could hold.
    let content_id: String = data[CONTENT_ID..CONTENT_ID + 20].iter().map(|byte| format!("{byte:02X}")).collect();
    let file = if usable_name(&given) && given.to_ascii_uppercase().starts_with(&content_id) {
        given.to_ascii_uppercase()
    } else {
        content_id
    };
    let display: String = char::decode_utf16(
        data[DISPLAY_NAME..DISPLAY_NAME + 0x80]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .take_while(|&unit| unit != 0),
    )
    .map(|unit| unit.unwrap_or('?'))
    .filter(|c| !c.is_control())
    .collect();
    // What the console would grant: the bits of every licence the package carries.
    let licence = (0..16)
        .map(|i| LICENCES + i * 16)
        .filter(|&at| data[at..at + 8].iter().any(|&byte| byte != 0))
        .fold(0u32, |mask, at| mask | be32(&data, at + 8));

    let package = match Package::parse(data) {
        Ok(package) => package,
        Err(why) => return refused(cat!("The DLC could not be read: ", why, ".")),
    };
    let Some(pack) = MAP_PACKS.iter().position(|pack| package.files().iter().any(|file| file.path == pack.id)) else {
        return refused(
            &b"It is Modern Warfare 2's downloadable content, but not one of its two packs, which name themselves with dlc1.id or dlc2.id."[..],
        );
    };

    // Taken out beside where it goes, then put there whole: an install cut short leaves
    // nothing the game would list.
    progress.step(2, b"Installing the DLC");
    let total: u64 = package.files().iter().map(|file| file.size as u64).sum();
    progress.state().total = total;
    let folder = root().join(&file);
    let part = root().join(format!("{file}.part"));
    let _ = fs::remove_dir_all(&part);
    if let Err(error) = fs::create_dir_all(&part) {
        return refused(cat!("The dlc folder beside the launcher could not be made: ", error.to_string(), "."));
    }
    for entry in package.files() {
        if progress.cancelled() {
            let _ = fs::remove_dir_all(&part);
            return refused(&b"Adding the DLC was stopped. Nothing was changed."[..]);
        }
        progress.detail(entry.path.as_bytes());
        let out = part.join(&entry.path);
        let written = package.read(entry).and_then(|bytes| {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            fs::write(&out, bytes).map_err(|error| error.to_string())
        });
        if let Err(why) = written {
            let _ = fs::remove_dir_all(&part);
            return refused(cat!("The DLC could not be installed: ", entry.path.as_str(), ": ", why, "."));
        }
        progress.state().done += entry.size as u64;
    }
    // The copies installed, of this name or of the same pack under another, are put aside,
    // where the game lists nothing (a name with a dot), until the new one is in place:
    // deleted then, or put back when it could not be.
    let mut olds: Vec<String> = installed(pack).into_iter().collect();
    if !olds.contains(&file) && root().join(&file).exists() {
        olds.push(file.clone());
    }
    let mut aside: Vec<String> = Vec::new();
    for old in &olds {
        if let Err(why) = put_aside(old) {
            put_back(&aside);
            let _ = fs::remove_dir_all(&part);
            return refused(cat!("The DLC installed could not be replaced: ", why, "."));
        }
        aside.push(old.clone());
    }
    let about = root().join(format!("{file}.txt"));
    let placed = fs::rename(&part, &folder).map_err(|error| error.to_string()).and_then(|()| {
        fs::write(&about, format!("{display}\n{licence:08X}\n")).map_err(|error| error.to_string())
    });
    if let Err(why) = placed {
        let _ = fs::remove_dir_all(&part);
        remove_named(&file);
        put_back(&aside);
        return refused(cat!("The DLC could not be installed: ", why, ". The one installed before stays."));
    }
    for old in &aside {
        remove_named(&format!("{old}.old"));
    }
    Added {
        said: cat!(
            "The ",
            MAP_PACKS[pack].name,
            " is installed: ",
            MAP_PACKS[pack].maps,
            ", in the multiplayer from the next time it starts. The file you added it from stays where it is."
        ),
        ok: true,
    }
}

// The package of that name moved to `<name>.old`, its folder and its .txt, both or
// neither.
fn put_aside(file: &str) -> Result<(), String> {
    let (folder, about) = (root().join(file), root().join(format!("{file}.txt")));
    remove_named(&format!("{file}.old"));
    if folder.exists() {
        fs::rename(&folder, root().join(format!("{file}.old"))).map_err(|error| error.to_string())?;
    }
    if about.exists()
        && let Err(error) = fs::rename(&about, root().join(format!("{file}.old.txt")))
    {
        let _ = fs::rename(root().join(format!("{file}.old")), &folder);
        return Err(error.to_string());
    }
    Ok(())
}

// The packages put_aside moved, put back where they were.
fn put_back(files: &[String]) {
    for file in files {
        let _ = fs::rename(root().join(format!("{file}.old")), root().join(file));
        let _ = fs::rename(root().join(format!("{file}.old.txt")), root().join(format!("{file}.txt")));
    }
}

// The package of that name taken out: its folder and its .txt.
fn remove_named(file: &str) {
    let _ = fs::remove_dir_all(root().join(file));
    let _ = fs::remove_file(root().join(format!("{file}.txt")));
}

/// Takes MAP_PACKS[index] out of the game: its files are deleted.
pub fn remove(index: usize) {
    while let Some(file) = installed(index) {
        remove_named(&file);
        if installed(index).as_deref() == Some(file.as_str()) {
            break;
        }
    }
}
