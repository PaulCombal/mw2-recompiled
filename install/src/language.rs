// A fastfile's language, and a fastfile of one language's disc read on another's.
//
// A fastfile's header: the magic, signed ("IWff0100") or not ("IWffu100"), the version, a
// flag, when it was made, the languages it holds (a bit for each, English 1, French 2,
// German 4, Italian 8, Spanish 0x10), then how many picture levels it streams and, for
// each, the picture archive it is in and where it starts and ends there (imagefile<n>.pak).
// The title stops on a fastfile that shares no language with the first it loaded
// ("Language mismatch on download content"), which tells one disc's files from another's.
//
// A custom map or a mod is made from one disc's files and marked with its language, and
// its streamed pictures are that disc's. The picture archives are the same on every disc
// but for one picture of imagefile3.pak, whose size is each language's own and moves all
// that follow it. Read as another disc's, such a file has its mark changed and those
// places moved (read_as).

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::Path;

const LANGUAGES: usize = 0x15;
const LEVELS: usize = 0x19;
const TABLE: usize = 0x1D;
const LEVEL_SIZE: usize = 12;
// The title refuses a table of more.
const MOST_LEVELS: usize = 14336;

/// Where in the file what read_as returns goes.
pub const READ_AS_AT: u64 = LANGUAGES as u64;

// The archive with a picture in the disc's language, and where that picture starts, on
// every disc.
const LOCAL_ARCHIVE: u32 = 3;
const LOCAL_PICTURE: u32 = 6_252_633;

// The size of a language's disc's imagefile3.pak, which tells its picture's; none for a
// disc nobody has read here.
fn archive_size(language: u32) -> Option<u32> {
    match language {
        0x01 => Some(11_832_561),        // USA/Europe
        0x02 => Some(11_832_550),        // France
        0x04 => Some(11_832_552),        // Germany
        0x08 | 0x10 => Some(11_832_542), // Italy, Spain
        _ => None,
    }
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

// The file's start: its header and the table of its picture levels.
fn header(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let mut bytes = vec![0; TABLE];
    file.read_exact(&mut bytes).ok()?;
    let levels = be32(&bytes, LEVELS) as usize;
    if !bytes.starts_with(b"IWff") || levels > MOST_LEVELS {
        return None;
    }
    bytes.resize(TABLE + levels * LEVEL_SIZE, 0);
    file.read_exact(&mut bytes[TABLE..]).ok()?;
    Some(bytes)
}

/// Whether a fastfile is signed, and its languages; none for what is not a fastfile.
pub fn of(path: &Path) -> Option<(bool, u32)> {
    let mut bytes = [0; LANGUAGES + 4];
    fs::File::open(path).ok()?.read_exact(&mut bytes).ok()?;
    let signed = match &bytes[..8] {
        b"IWff0100" => true,
        b"IWffu100" => false,
        _ => return None,
    };
    Some((signed, be32(&bytes, LANGUAGES)))
}

// Where the picture levels that start or end past the disc's own picture are, in the
// fastfiles of `folder` that are in `game`'s language alone: the disc's. No place of one
// size of archive is one of another's.
fn places(folder: &Path, game: u32) -> BTreeSet<(u32, u32)> {
    let mut places = BTreeSet::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("ff")) {
            continue;
        }
        let Some(header) = header(&path).filter(|header| be32(header, LANGUAGES) == game) else { continue };
        places.extend(header[TABLE..].chunks_exact(LEVEL_SIZE).filter(|level| may_have_moved(level)).map(place));
    }
    places
}

fn place(level: &[u8]) -> (u32, u32) {
    (be32(level, 4), be32(level, 8))
}

fn may_have_moved(level: &[u8]) -> bool {
    be32(level, 0) == LOCAL_ARCHIVE && be32(level, 8) > LOCAL_PICTURE
}

/// What a fastfile made for another language's disc holds from READ_AS_AT on, as one made
/// for the game's would: its languages and its picture levels. `game` is the game's
/// language and `folder` its folder. None when it cannot be read as one: a file in several
/// languages holds some assets once for each; and each picture must be where the game's
/// own files have one, as it is -- a map converter that marked every map English left
/// another disc's places right -- or once moved from the disc the file is marked with.
pub fn read_as(path: &Path, game: u32, folder: &Path) -> Option<Vec<u8>> {
    let mut bytes = header(path)?;
    relabel(&mut bytes, game, || places(folder, game)).then(|| bytes.split_off(LANGUAGES))
}

fn relabel(header: &mut [u8], game: u32, places: impl FnOnce() -> BTreeSet<(u32, u32)>) -> bool {
    let made = be32(header, LANGUAGES);
    if made.count_ones() != 1 || game.count_ones() != 1 {
        return false;
    }
    let by = archive_size(made).zip(archive_size(game)).map(|(made, game)| game.wrapping_sub(made));
    if header[TABLE..].chunks_exact(LEVEL_SIZE).any(may_have_moved) {
        let places = places();
        for level in header[TABLE..].chunks_exact_mut(LEVEL_SIZE).filter(|level| may_have_moved(level)) {
            let (start, end) = place(level);
            if places.contains(&(start, end)) {
                continue;
            }
            let moved = |at: u32| by.map(|by| if at > LOCAL_PICTURE { at.wrapping_add(by) } else { at });
            let Some((start, end)) = moved(start).zip(moved(end)).filter(|place| places.contains(place)) else {
                return false;
            };
            level[4..8].copy_from_slice(&start.to_be_bytes());
            level[8..12].copy_from_slice(&end.to_be_bytes());
        }
    }
    header[LANGUAGES..LANGUAGES + 4].copy_from_slice(&game.to_be_bytes());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(languages: u32, levels: &[[u32; 3]]) -> Vec<u8> {
        let mut bytes = b"IWffu100".to_vec();
        bytes.resize(LANGUAGES, 0);
        bytes.extend(languages.to_be_bytes());
        bytes.extend((levels.len() as u32).to_be_bytes());
        bytes.extend(levels.iter().flatten().flat_map(|n| n.to_be_bytes()));
        bytes
    }

    fn places_of(levels: &[[u32; 3]]) -> BTreeSet<(u32, u32)> {
        made(1, levels)[TABLE..].chunks_exact(LEVEL_SIZE).filter(|level| may_have_moved(level)).map(place).collect()
    }

    // The picture in the disc's language, the one before it and the one after, as the
    // discs' own fastfiles have them, and another archive's at the same place.
    const ENGLISH: [[u32; 3]; 4] =
        [[3, 12, 333], [3, 6_252_633, 6_253_845], [3, 6_253_845, 6_257_858], [2, 6_253_845, 6_257_858]];
    const FRENCH: [[u32; 3]; 4] =
        [[3, 12, 333], [3, 6_252_633, 6_253_834], [3, 6_253_834, 6_257_847], [2, 6_253_845, 6_257_858]];

    #[test]
    fn a_disc_s_places_become_another_s_and_back() {
        let mut file = made(1, &ENGLISH);
        assert!(relabel(&mut file, 2, || places_of(&FRENCH)));
        assert_eq!(file, made(2, &FRENCH));
        assert!(relabel(&mut file, 1, || places_of(&ENGLISH)));
        assert_eq!(file, made(1, &ENGLISH));
    }

    #[test]
    fn places_already_the_game_s_stay_whatever_the_mark() {
        for marked in [1, 4] {
            let mut file = made(marked, &FRENCH);
            assert!(relabel(&mut file, 2, || places_of(&FRENCH)));
            assert_eq!(file, made(2, &FRENCH));
        }
    }

    #[test]
    fn what_cannot_be_read_as_the_game_s_is_refused() {
        // Several languages; a disc nobody has read, refused only if it streams a picture
        // that may have moved; a place no file of the game has.
        assert!(!relabel(&mut made(5, &[]), 8, BTreeSet::new));
        assert!(!relabel(&mut made(4, &ENGLISH), 2, || places_of(&FRENCH)));
        assert!(relabel(&mut made(4, &ENGLISH[..1]), 2, BTreeSet::new));
        assert!(!relabel(&mut made(1, &[[3, 7_000_000, 7_000_100]]), 2, || places_of(&FRENCH)));
    }
}
