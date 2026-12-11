// cargo xtask make <file>: the source files made from something outside the repository,
// written again when that changes.
//
//   steam-emblem <steam.png>    launcher/icon/steam_emblem.rs, from Steam's 256-pixel icon
//   playerdata-layout [game program] [image] [game folder]
//                               launcher/src/playerdata_layout.rs, read from the running
//                               multiplayer (a window opens for 40 seconds)

use crate::root;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::process::{Command, ExitCode};

type Result<T = ()> = std::result::Result<T, String>;

const USAGE: &str = "\
cargo xtask make <file>

  steam-emblem <steam.png>     launcher/icon/steam_emblem.rs: a 64-pixel coverage mask of
                               the white parts of Steam's 256-pixel icon, which the
                               launcher tints. Needs ffmpeg and ffprobe to read the picture,
                               e.g. /snap/steam/current/usr/share/icons/hicolor/256x256/apps/steam.png
  playerdata-layout [game program] [image] [game folder]
                               launcher/src/playerdata_layout.rs: where the multiplayer keeps
                               what the launcher's profile screen edits in a stats file, and
                               the challenges' tiers and the ranks. They are in signed
                               fastfiles, so they are read where the title has them loaded:
                               this starts the game (build-mp/mw2 mw2/default_mp.pe mw2/game by
                               default; a window opens for 40 seconds, in
                               diagnosis/playerdata/), reads its memory through
                               /proc/<pid>/mem (Linux) and ends it.";

pub fn main(args: Vec<String>) -> ExitCode {
    let result = (|| {
        std::env::set_current_dir(root()).map_err(|e| format!("{}: {e}", root().display()))?;
        match args.first().map(String::as_str) {
            Some("steam-emblem") if args.len() == 2 => steam_emblem(&args[1]),
            Some("playerdata-layout") if args.len() <= 4 => {
                let arg = |i: usize, default: &str| args.get(i).cloned().unwrap_or_else(|| default.into());
                playerdata_layout(&arg(1, "build-mp/mw2"), &arg(2, "mw2/default_mp.pe"), &arg(3, "mw2/game"))
            }
            _ => Err(USAGE.into()),
        }
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

fn output(command: &mut Command) -> Result<Vec<u8>> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command.output().map_err(|e| format!("{name}: {e} (ffmpeg and ffprobe are needed to read the icon)"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(out.stdout)
}

// The icon is a blue disc with the white parts -- two rings and the arm between them --
// some of them cut out of it. The emblem is those parts alone, without the disc.
fn steam_emblem(icon: &str) -> Result {
    const OUT: usize = 64;
    let size = output(Command::new("ffprobe").args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height",
        "-of",
        "csv=p=0",
        icon,
    ]))?;
    let size = String::from_utf8_lossy(&size).trim().to_string();
    let raw = output(Command::new("ffmpeg").args([
        "-loglevel",
        "error",
        "-i",
        icon,
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-",
    ]))?;
    if size != "256,256" || raw.len() != 256 * 256 * 4 {
        return Err(format!("{icon}: {}, the 256-pixel icon is wanted", size.replace(',', "x")));
    }
    let distance2 = |x: usize, y: usize| {
        let (dx, dy) = (x as f64 + 0.5 - 128.0, y as f64 + 0.5 - 128.0);
        dx * dx + dy * dy
    };
    // The disc: as far from the middle as the icon is mostly opaque, less its smoothed
    // rim. Inside it a see-through pixel is a cut-out part; outside it, nothing.
    let mut edge = f64::MIN;
    for y in 0..256 {
        for x in 0..256 {
            if raw[(y * 256 + x) * 4 + 3] >= 128 {
                edge = edge.max(distance2(x, y).powf(0.5));
            }
        }
    }
    let edge = edge - 1.0;
    if edge < 64.0 {
        return Err(format!("{icon}: no disc found"));
    }
    // How much of the pixel is the white parts.
    let coverage = |x: usize, y: usize| {
        let p = &raw[(y * 256 + x) * 4..(y * 256 + x) * 4 + 4];
        let (low, a) = (p[0].min(p[1]).min(p[2]) as f64, p[3] as f64);
        // As it looks on white.
        let white = if distance2(x, y) < edge * edge { 1.0 - a / 255.0 * (1.0 - low / 255.0) } else { 0.0 };
        // The disc's blue is not quite black.
        ((white - 0.15) / 0.7).clamp(0.0, 1.0)
    };
    let step = 256 / OUT;
    let mut rows = Vec::new();
    for y in 0..OUT {
        let mut row = Vec::new();
        for x in 0..OUT {
            let mut p = 0.0;
            for j in 0..step {
                for i in 0..step {
                    p += coverage(x * step + i, y * step + j);
                }
            }
            row.push(((255.0 * p / step as f64 / step as f64).round_ties_even() as u8).to_string());
        }
        rows.push(format!("    {}", row.join(", ")));
    }
    let path = "launcher/icon/steam_emblem.rs";
    let text = format!(
        "// Made by cargo xtask make steam-emblem from Steam's 256-pixel icon: coverage, 0 to 255,\n\
         // of its white parts without the disc.\n\
         pub const SIZE: usize = {OUT};\n\
         #[rustfmt::skip]\n\
         pub const PARTS: [u8; SIZE * SIZE] = [\n{},\n];\n",
        rows.join(",\n")
    );
    fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    println!("{path}");
    Ok(())
}

// The game's memory, by guest address, through /proc/<pid>/mem.
struct Guest {
    mem: fs::File,
    base: u64,
    // Readable spans, as guest addresses.
    regions: Vec<(u64, u64)>,
}

impl Guest {
    fn attach(pid: u32) -> Result<Guest> {
        let maps = fs::read_to_string(format!("/proc/{pid}/maps")).map_err(|e| format!("/proc/{pid}/maps: {e}"))?;
        let mut spans = Vec::new();
        for line in maps.lines() {
            let mut fields = line.split_whitespace();
            let (Some(span), Some(perms)) = (fields.next(), fields.next()) else { continue };
            let Some((a, b)) = span.split_once('-') else { continue };
            if perms.contains('r') {
                spans.push((u64::from_str_radix(a, 16).unwrap_or(0), u64::from_str_radix(b, 16).unwrap_or(0)));
            }
        }
        let mem = fs::File::open(format!("/proc/{pid}/mem")).map_err(|e| format!("/proc/{pid}/mem: {e}"))?;
        let mut guest = Guest { mem, base: 0, regions: Vec::new() };
        // The guest's 4 GB: the span whose 0x82000000 holds the image's MZ.
        let base = spans.iter().map(|&(a, _)| a).find(|&a| guest.host(a + 0x8200_0000, 2) == b"MZ");
        guest.base = base.ok_or("no guest memory with the image in it")?;
        guest.regions = spans
            .iter()
            .filter(|&&(a, b)| guest.base <= a && b <= guest.base + (1 << 32))
            .map(|&(a, b)| (a - guest.base, b - guest.base))
            .collect();
        println!("pid {pid}, guest base {:#x}", guest.base);
        Ok(guest)
    }

    fn host(&mut self, address: u64, size: usize) -> Vec<u8> {
        let mut data = vec![0; size];
        let read = self.mem.seek(SeekFrom::Start(address)).and_then(|_| self.mem.read(&mut data));
        data.truncate(read.unwrap_or(0));
        data
    }

    fn read(&mut self, address: u64, size: usize) -> Vec<u8> {
        self.host(self.base + address, size)
    }

    fn u32(&mut self, address: u64) -> Option<u32> {
        let b = self.read(address, 4);
        (b.len() == 4).then(|| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u16(&mut self, address: u64) -> Option<u16> {
        let b = self.read(address, 2);
        (b.len() == 2).then(|| u16::from_be_bytes([b[0], b[1]]))
    }

    fn at(&mut self, address: u64) -> Option<u64> {
        self.u32(address).map(u64::from)
    }

    // The zero-ended string within 256 bytes of the address.
    fn text(&mut self, address: u64) -> Option<String> {
        let data = self.read(address, 256);
        let end = data.iter().position(|&b| b == 0)?;
        Some(data[..end].iter().map(|&b| b as char).collect())
    }

    // Every place the bytes are, at a multiple of `align`.
    fn find(&mut self, needle: &[u8], align: u64) -> Vec<u64> {
        self.find_in_parts(needle, align, 1 << 26)
    }

    // A part of `part` bytes at a time, with the needle's length less one of the next part
    // after it, so that one across two parts is found; the guest's 4 GB are never held
    // whole. A match is counted in the part it starts in.
    fn find_in_parts(&mut self, needle: &[u8], align: u64, part: u64) -> Vec<u64> {
        let mut hits = Vec::new();
        let overlap = needle.len().saturating_sub(1) as u64;
        for (a, b) in self.regions.clone() {
            let mut c = a;
            while c < b {
                let size = (part + overlap).min(b - c) as usize;
                let mut data = self.read(c, size);
                // An unreadable part keeps the offsets after it.
                data.resize(size, 0);
                let starts = (part as usize).min(size);
                let mut at = 0;
                while let Some(found) = data[at..starts].iter().position(|&b| b == needle[0]) {
                    at += found;
                    if data[at..].starts_with(needle) && (c + at as u64).is_multiple_of(align) {
                        hits.push(c + at as u64);
                    }
                    at += 1;
                }
                c += part;
            }
        }
        hits
    }

    // A StringTable's cells: a (string, hash) pair each, row by row.
    fn table(&mut self, cells: u64, columns: u64, rows: u64) -> Option<Vec<Vec<String>>> {
        let mut table = Vec::new();
        for r in 0..rows {
            let mut row = Vec::new();
            for c in 0..columns {
                let pointer = self.at(cells + 8 * (r * columns + c))?;
                row.push(if pointer == 0 { String::new() } else { self.text(pointer)? });
            }
            table.push(row);
        }
        Some(table)
    }
}

// A StructuredDataDef type: its kind, and its index in the def's list of that kind.
type Kind = [u32; 2];

struct Property {
    name: String,
    kind: Kind,
    offset: u32,
}

struct Layout {
    version: u32,
    checksum: u32,
    size: u32,
    // Each enum's entries: name, index.
    enums: Vec<Vec<(String, u16)>>,
    root: Vec<Property>,
    // Each enumed array's enum.
    enumed: Vec<u32>,
}

// The playerdata def: StructuredDataDef's version 155 and checksum, then its enums,
// structs, indexed and enumed arrays (a count and a pointer each), its root type and size.
fn playerdata_def(guest: &mut Guest) -> Option<Layout> {
    let mut needle = 155u32.to_be_bytes().to_vec();
    needle.extend(0x7BA0_F06Fu32.to_be_bytes());
    let defs = guest.find(&needle, 4);
    println!("defs at {:x?}", defs);
    for d in defs {
        let fields: Option<Vec<u64>> = (0..8).map(|i| guest.at(d + 8 + 4 * i)).collect();
        let Some([enum_count, enums, struct_count, structs, _, _, enumed_count, enumed]) =
            fields.and_then(|f| <[u64; 8]>::try_from(f).ok())
        else {
            continue;
        };
        if !(0 < enum_count && enum_count < 200 && 0 < struct_count && struct_count < 200) {
            continue;
        }
        let kind = |guest: &mut Guest, at: u64| Some([guest.u32(at)?, guest.u32(at + 4)?]);
        let root = kind(guest, d + 40)?;
        let mut layout = Layout {
            version: 155,
            checksum: 0x7BA0_F06F,
            size: guest.u32(d + 48)?,
            enums: Vec::new(),
            root: Vec::new(),
            enumed: Vec::new(),
        };
        for i in 0..enum_count {
            let e = enums + 12 * i;
            let (count, entries) = (guest.at(e)?, guest.at(e + 8)?);
            let mut list = Vec::new();
            for k in 0..count {
                let name = guest.at(entries + 8 * k)?;
                list.push((guest.text(name)?, guest.u16(entries + 8 * k + 4)?));
            }
            layout.enums.push(list);
        }
        let s = structs + 16 * root[1] as u64;
        let (count, properties) = (guest.at(s)?, guest.at(s + 4)?);
        for k in 0..count {
            let p = properties + 16 * k;
            let name = guest.at(p)?;
            layout.root.push(Property {
                name: guest.text(name)?,
                kind: kind(guest, p + 4)?,
                offset: guest.u32(p + 12)?,
            });
        }
        for i in 0..enumed_count {
            layout.enumed.push(guest.u32(enumed + 16 * i)?);
        }
        return Some(layout);
    }
    None
}

// The tables the layout file needs: the challenges' (24 columns, 480 rows, found by that
// shape, since nothing aligns a fastfile's structures) and the ranks' (found by its name).
fn string_tables(guest: &mut Guest) -> HashMap<&'static str, Vec<Vec<String>>> {
    let mut tables = HashMap::new();
    let name = "mp/allchallengestable.csv";
    let mut shape = 24u32.to_be_bytes().to_vec();
    shape.extend(480u32.to_be_bytes());
    for at in guest.find(&shape, 1) {
        let named = guest.at(at - 4).and_then(|p| guest.text(p)).is_some_and(|t| t.to_lowercase() == name);
        if let Some(table) = named.then(|| guest.at(at + 8).and_then(|cells| guest.table(cells, 24, 480))).flatten() {
            tables.insert(name, table);
            break;
        }
    }
    println!("{name} {} rows", tables.get(name).map_or(0, Vec::len));
    // The name is in both cases in memory; either may be the one the table holds.
    let named = [&b"mp/rankTable.csv\0"[..], &b"mp/ranktable.csv\0"[..]];
    let names: Vec<u64> = named.iter().flat_map(|name| guest.find(name, 1)).collect();
    for at in names {
        for pointer in guest.find(&(at as u32).to_be_bytes(), 1) {
            let (Some(columns), Some(rows), Some(cells)) =
                (guest.at(pointer + 4), guest.at(pointer + 8), guest.at(pointer + 12))
            else {
                continue;
            };
            println!("  rank table candidate {pointer:#x} {columns} {rows} {cells:#x}");
            if 0 < columns
                && columns < 64
                && 0 < rows
                && rows < 512
                && cells != 0
                && let Some(table) = guest.table(cells, columns, rows)
            {
                tables.insert("mp/ranktable.csv", table);
            }
        }
    }
    tables
}

fn playerdata_layout(program: &str, image: &str, game: &str) -> Result {
    // The game runs in a folder of its own, whose saves/ it may write.
    let folder = root().join("diagnosis/playerdata");
    fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let absolute = |p: &str| root().join(p).to_string_lossy().into_owned();
    // In a scope, the child is the game itself.
    let mut child = Command::new("systemd-run")
        .args(["--user", "--scope", "--quiet", "-p", "MemoryMax=5G", "-p", "MemorySwapMax=0"])
        .args([absolute(program), absolute(image), absolute(game)])
        .env("MW2_WATCHDOG", "90")
        .env("MW2_LOG_FILE", "/dev/null")
        .current_dir(&folder)
        .spawn()
        .map_err(|e| format!("systemd-run: {e}"))?;
    std::thread::sleep(std::time::Duration::from_secs(40));
    // Stopped, the game neither changes what is read nor ends during the minutes the
    // searches take (MW2_WATCHDOG ends it at 90 s); its memory stays readable.
    Command::new("kill").args(["-STOP", &child.id().to_string()]).status().ok();
    let read = (|| {
        let mut guest = Guest::attach(child.id())?;
        let layout = playerdata_def(&mut guest).ok_or("no playerdata def in the game's memory")?;
        Ok::<_, String>((layout, string_tables(&mut guest)))
    })();
    Command::new("kill").args(["-KILL", &child.id().to_string()]).status().ok();
    child.wait().ok();
    let (layout, tables) = read?;
    write_layout(&layout, &tables)
}

fn write_layout(d: &Layout, tables: &HashMap<&str, Vec<Vec<String>>>) -> Result {
    let property = |name: &str| d.root.iter().find(|p| p.name == name).ok_or(format!("no {name} in the playerdata"));
    let offset = |name: &str| property(name).map(|p| p.offset);
    let entries = |name: &str| -> Result<&Vec<(String, u16)>> {
        let enumed = *d.enumed.get(property(name)?.kind[1] as usize).ok_or("an enumed array past the list")?;
        d.enums.get(enumed as usize).ok_or("an enum past the list".into())
    };
    let indices = |name: &str| -> Result<Vec<u16>> {
        let mut out: Vec<u16> = entries(name)?.iter().filter(|(n, _)| !n.is_empty()).map(|(_, i)| *i).collect();
        out.sort();
        Ok(out)
    };
    let challenge: HashMap<&str, u16> = entries("challengeState")?.iter().map(|(n, i)| (n.as_str(), *i)).collect();
    let number = |text: &str| text.parse::<u32>().map_err(|_| format!("{text:?}: not a number in a table"));
    let mut rows = Vec::new();
    for row in tables.get("mp/allchallengestable.csv").ok_or("no challenges table")? {
        let targets: Vec<u32> =
            (6..24).step_by(2).filter(|&c| !row[c].is_empty()).map(|c| number(&row[c])).collect::<Result<_>>()?;
        if let (Some(last), Some(&index)) = (targets.last(), challenge.get(row[0].as_str())) {
            rows.push((index, targets.len(), *last));
        }
    }
    let mut ranks = Vec::new();
    for row in tables.get("mp/ranktable.csv").ok_or("no rank table")? {
        if !row[0].is_empty() && row[0].chars().all(|c| c.is_ascii_digit()) {
            ranks.push((number(&row[2])?, number(&row[7])?));
        }
    }
    let numbers = |values: &[u16]| values.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
    let (titles, icons, killstreaks) =
        (indices("titleUnlocked")?, indices("iconUnlocked")?, indices("killstreakUnlocked")?);
    let challenges = rows
        .chunks(6)
        .map(|chunk| {
            format!("    {}", chunk.iter().map(|(i, n, t)| format!("c({i}, {n}, {t}),")).collect::<Vec<_>>().join(" "))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let experience: Vec<String> = ranks.iter().map(|(a, _)| a.to_string()).collect();
    let max_experience = ranks.last().ok_or("an empty rank table")?.1;
    let text = format!(
        "// Generated by cargo xtask make playerdata-layout from the running multiplayer -- do not edit.
// Offsets are into the stats buffer, which a file holds after its checksum.

pub const VERSION: u32 = {version}; // the buffer's first two words
pub const FORMAT: u32 = {format:#010x};
#[allow(dead_code)]
pub const SIZE: u32 = {size};

pub const EXPERIENCE: u32 = {experience_at}; // 32 bits each
pub const PRESTIGE: u32 = {prestige};
pub const CHALLENGE_STATE: u32 = {state}; // a byte per challenge
pub const CHALLENGE_PROGRESS: u32 = {progress}; // 32 bits per challenge
// One bit per entry, the lowest bit of a byte first.
pub const TITLE_UNLOCKED: u32 = {title};
pub const ICON_UNLOCKED: u32 = {icon};
pub const KILLSTREAK_UNLOCKED: u32 = {killstreak};

/// A challenge done: its state is one past its last tier, its progress that tier's target.
pub struct Challenge {{
    pub index: u16,
    pub tiers: u8,
    pub target: u32,
}}

const fn c(index: u16, tiers: u8, target: u32) -> Challenge {{
    Challenge {{ index, tiers, target }}
}}

#[rustfmt::skip]
pub const CHALLENGES: [Challenge; {challenge_count}] = [
{challenges}
];
#[rustfmt::skip]
pub const TITLES: [u16; {title_count}] = [{titles}];
#[rustfmt::skip]
pub const ICONS: [u16; {icon_count}] = [{icons}];
#[rustfmt::skip]
pub const KILLSTREAKS: [u16; {killstreak_count}] = [{killstreaks}];

// The experience each rank starts at, and where the last one ends.
#[rustfmt::skip]
pub const RANK_EXPERIENCE: [u32; {rank_count}] = [{ranks}];
pub const MAX_EXPERIENCE: u32 = {max_experience};
pub const MAX_PRESTIGE: u32 = 10;
",
        version = d.version,
        format = d.checksum,
        size = d.size,
        experience_at = offset("experience")?,
        prestige = offset("prestige")?,
        state = offset("challengeState")?,
        progress = offset("challengeProgress")?,
        title = offset("titleUnlocked")?,
        icon = offset("iconUnlocked")?,
        killstreak = offset("killstreakUnlocked")?,
        challenge_count = rows.len(),
        title_count = titles.len(),
        titles = numbers(&titles),
        icon_count = icons.len(),
        icons = numbers(&icons),
        killstreak_count = killstreaks.len(),
        killstreaks = numbers(&killstreaks),
        rank_count = experience.len(),
        ranks = experience.join(", "),
    );
    let path = "launcher/src/playerdata_layout.rs";
    fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    println!("wrote {path}: {} challenges, {} ranks", rows.len(), ranks.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_needle_across_two_parts_is_found_once() {
        // This process's own memory, as the guest's: a buffer with the needle at its start,
        // across the first parts' boundary, and at its end.
        let mut buffer = vec![0u8; 40];
        for at in [0, 6, 36] {
            buffer[at..at + 4].copy_from_slice(b"WXYZ");
        }
        let start = buffer.as_ptr() as u64;
        let mut guest = Guest {
            mem: fs::File::open("/proc/self/mem").unwrap(),
            base: 0,
            regions: vec![(start, start + buffer.len() as u64)],
        };
        let hits: Vec<u64> = guest.find_in_parts(b"WXYZ", 1, 8).iter().map(|h| h - start).collect();
        assert_eq!(hits, [0, 6, 36]);
        let whole: Vec<u64> = guest.find_in_parts(b"WXYZ", 1, 1 << 26).iter().map(|h| h - start).collect();
        assert_eq!(whole, [0, 6, 36]);
        std::hint::black_box(&buffer);
    }
}
