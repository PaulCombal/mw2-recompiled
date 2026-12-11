// cargo xtask report <kind>: what a run left, read.
//
//   flash-hunt <run dir>                 each F7 of a flash hunt and the texture lines before it
//   flash-draws <mark dir> <frame>       what differed, draw by draw, in the frame that flashed
//   pacing-waits <trace> <thread id>     where one guest thread waits, from MW2_TRACE_PACING
//   perf-under <pattern>                 the leaves of perf samples whose stack holds a match
//   samples <file> <executable> <thread> a flat profile of one thread (tools/sampler/sampler.c)
//   samples-libs <file> <thread>         one thread's time in shared libraries, by function

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, ExitCode};

type Result<T = ()> = std::result::Result<T, String>;

const USAGE: &str = "\
cargo xtask report <kind>

  flash-hunt <run dir>                  after cargo xtask run flash-hunt (which runs this
                                        itself): each F7 and the textures that reached the
                                        screen empty in the 3 s before it; the kept frames
                                        (.pnm) written as PNGs
  flash-draws <mark dir> <frame>        what differed, draw by draw, in the frame that flashed,
                                        against the two world frames each side of it. <frame>
                                        is the picture's renderer number (the N in rN_t...png)
                                        or its place in the mark, 1 to 40
  pacing-waits <trace> <thread id>      where one guest thread waits over 40-90% of a
                                        MW2_TRACE_PACING timeline: kernel waits, sleeps and
                                        engine predicates with their three guest callers, in
                                        ms a frame (the trace's \"# tid name\" lines name threads)
  perf-under <pattern>                  perf script -F ip,sym | cargo xtask report perf-under X:
                                        the leaf functions of the samples whose stack holds a
                                        frame that matches the regular expression X
  samples <file> <executable> <thread>  a flat profile of one thread from tools/sampler/sampler.c's
                                        file, by enclosing function, inlined function and line
                                        (addr2line and nm)
  samples-libs <file> <thread>          the same thread's time in shared libraries, by function";

pub fn main(args: Vec<String>) -> ExitCode {
    let arg = |i: usize| args.get(i).map(String::as_str);
    let result = match (arg(0), args.len()) {
        (Some("flash-hunt"), 2) => flash_hunt(Path::new(&args[1])),
        (Some("flash-draws"), 3) => flash_draws(Path::new(&args[1]), &args[2]),
        (Some("pacing-waits"), 3) => pacing_waits(&args[1], &args[2]),
        (Some("perf-under"), 2) => perf_under(&args[1]),
        (Some("samples"), 4) => samples(&args[1], &args[2], &args[3]),
        (Some("samples-libs"), 3) => samples_libs(&args[1], &args[2]),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn read(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// Counts in the order first seen, listed most first, ties in that order; each key's place
// in the list kept beside it, as a profile counts hundreds of thousands of addresses.
pub struct Counter<K>(pub Vec<(K, u64)>, HashMap<K, usize>);

impl<K: Eq + std::hash::Hash + Clone> Counter<K> {
    pub fn new() -> Self {
        Counter(Vec::new(), HashMap::new())
    }
    pub fn add(&mut self, key: K, n: u64) {
        match self.1.get(&key) {
            Some(&at) => self.0[at].1 += n,
            None => {
                self.1.insert(key.clone(), self.0.len());
                self.0.push((key, n));
            }
        }
    }
    pub fn get(&self, key: &K) -> u64 {
        self.1.get(key).map_or(0, |&at| self.0[at].1)
    }
    pub fn most_common(&self, most: usize) -> Vec<(K, u64)> {
        let mut out = self.0.clone();
        out.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        out.truncate(most);
        out
    }
    pub fn total(&self) -> u64 {
        self.0.iter().map(|(_, n)| n).sum()
    }
}

// The leading digits of a text, as a number, and the rest.
fn number(text: &str) -> Option<(u64, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    Some((text[..digits].parse().ok()?, &text[digits..]))
}

// ---- flash-hunt ---------------------------------------------------------------------------

// Seconds before an F7 that a flash can have happened.
const LOOKBACK: f64 = 3.0;

// "FLASH MARK <n>: F7 pressed" or "...: pad Y pressed".
fn pressed(text: &str) -> Option<u32> {
    let (n, rest) = number(text.split_once("FLASH MARK ")?.1)?;
    (rest.starts_with(": F7 pressed") || rest.starts_with(": pad Y pressed")).then_some(n as u32)
}

// "FLASH MARK <n>: writing <f> frames, renderer <a>..<b>, texture <c>..<d>".
fn writing(text: &str) -> Option<(u32, [u64; 4])> {
    let (n, rest) = number(text.split_once("FLASH MARK ")?.1)?;
    let (_, rest) = number(rest.strip_prefix(": writing ")?)?;
    let (a, rest) = number(rest.strip_prefix(" frames, renderer ")?)?;
    let (b, rest) = number(rest.strip_prefix("..")?)?;
    let (c, rest) = number(rest.strip_prefix(", texture ")?)?;
    let (d, _) = number(rest.strip_prefix("..")?)?;
    Some((n as u32, [a, b, c, d]))
}

// "still empty at submit, <WxH> fmt <n> at <8 hex digits>", and the "frame <n>" after it.
fn empty_texture(text: &str) -> Option<(String, Option<u64>)> {
    let rest = text.split_once("still empty at submit, ")?.1;
    let size_end = rest.find(char::is_whitespace)?;
    let after = rest[size_end..].strip_prefix(" fmt ")?;
    let (_, after) = number(after)?;
    let after = after.strip_prefix(" at ")?;
    let address = after.get(..8).filter(|a| a.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)))?;
    let what = format!("{} fmt {} at {address}", &rest[..size_end], {
        let f = &rest[size_end + 5..];
        &f[..f.bytes().take_while(u8::is_ascii_digit).count()]
    });
    let tail = &after[8..];
    let frame = tail.split_once("frame ").and_then(|(_, f)| number(f)).map(|(n, _)| n);
    Some((what, frame))
}

pub fn flash_hunt(run: &Path) -> Result {
    let log = read(run.join("full.log"))?;
    let (mut marks, mut writes, mut empties) = (Vec::<(u32, f64)>::new(), HashMap::new(), Vec::new());
    for line in log.lines() {
        // "<seconds> <text>", the seconds with a point.
        let Some((stamp, text)) = line.trim_start().split_once(' ') else { continue };
        let Some((whole, part)) = stamp.split_once('.') else { continue };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(whole) || !digits(part) {
            continue;
        }
        let t: f64 = stamp.parse().map_err(|_| format!("{stamp}: not a time"))?;
        if let Some(n) = pressed(text) {
            match marks.iter_mut().find(|(m, _)| *m == n) {
                Some(mark) => mark.1 = t,
                None => marks.push((n, t)),
            }
        } else if let Some((n, frames)) = writing(text) {
            writes.insert(n, frames);
        } else if let Some((what, frame)) = empty_texture(text) {
            empties.push((t, frame, what));
        }
    }
    println!("{} F7 press(es); {} texture(s) reached the screen empty", marks.len(), empties.len());
    marks.sort_by_key(|(n, _)| *n);
    for (n, t) in marks {
        print!("\nmark {n} at {t:.3} s");
        match writes.get(&n) {
            Some([r0, r1, t0, t1]) => {
                println!("  (frames kept: renderer {r0}..{r1}, texture {t0}..{t1}, in mark_{n:02}/)")
            }
            None => println!(),
        }
        let near: Vec<_> = empties.iter().filter(|e| t - LOOKBACK <= e.0 && e.0 <= t + 0.2).collect();
        if near.is_empty() {
            println!(
                "  no texture reached the screen empty in the {LOOKBACK:.0} s before it -- this flash is something else"
            );
        }
        for (et, frame, what) in near {
            let frame = frame.map_or("None".into(), |f| f.to_string());
            println!("  {et:9.3} s ({:4.2} s before F7)  texture frame {frame}: {what}", t - et);
        }
    }
    let converted = pictures(run)?;
    if converted > 0 {
        println!("\n{converted} kept frame(s) saved as PNG");
        println!(
            "the draws of a frame that flashed, against the frames around it: cargo xtask report flash-draws <mark dir> <frame>"
        );
    }
    Ok(())
}

// Every kept frame under the folder, a PNM, written again as a PNG.
fn pictures(folder: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += pictures(&path)?;
        } else if path.extension().is_some_and(|e| e == "pnm")
            && let Some(png) = fs::read(&path).ok().and_then(|pnm| png_of_pnm(&pnm))
            && fs::write(path.with_extension("png"), png).is_ok()
        {
            fs::remove_file(&path).ok();
            count += 1;
        }
    }
    Ok(count)
}

// A binary PNM, P6 (RGB) or P5 (grey), 8 bits a sample, as a PNG of the same pixels,
// its zlib stream in stored blocks.
fn png_of_pnm(pnm: &[u8]) -> Option<Vec<u8>> {
    let channels = match pnm.get(..2)? {
        b"P6" => 3,
        b"P5" => 1,
        _ => return None,
    };
    // Width, height and the most a sample holds, separated by whitespace and comments.
    let (mut fields, mut at) = (Vec::new(), 2);
    while fields.len() < 3 {
        while pnm.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        if pnm[at] == b'#' {
            while *pnm.get(at)? != b'\n' {
                at += 1;
            }
            continue;
        }
        let start = at;
        while pnm.get(at)?.is_ascii_digit() {
            at += 1;
        }
        fields.push(std::str::from_utf8(&pnm[start..at]).ok()?.parse::<usize>().ok()?);
    }
    let (width, height) = (fields[0], fields[1]);
    if fields[2] != 255 {
        return None;
    }
    let pixels = pnm.get(at + 1..at + 1 + width * height * channels)?;
    let mut raw = Vec::with_capacity(pixels.len() + height);
    for row in pixels.chunks(width * channels) {
        raw.push(0); // no filter
        raw.extend_from_slice(row);
    }
    let mut zlib = vec![0x78, 0x01];
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        zlib.push(last as u8);
        zlib.extend((block.len() as u16).to_le_bytes());
        zlib.extend((!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend(adler32(&raw).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        png.extend((data.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        let crc = crc32(&png[start..]);
        png.extend(crc.to_be_bytes());
    };
    let mut header = (width as u32).to_be_bytes().to_vec();
    header.extend((height as u32).to_be_bytes());
    header.extend([8, if channels == 3 { 2 } else { 0 }, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &zlib);
    chunk(b"IEND", &[]);
    Some(png)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

// ---- flash-draws --------------------------------------------------------------------------
//
// A flash is A-B-A: the frames around it agree, and the flash frame does not. So each draw
// of the flash frame is lined up with the two world frames on each side of it -- two,
// because the title updates some things every other frame -- and what is reported is what
// all four agree on and the flash frame does not:
//
//   missing     drawn before and after, not in the flash frame
//   skipped     the renderer refused it in the flash frame, with its reason
//   texture     another texture in a slot, or another version of the same one (re-read
//               from guest memory), or another resolve
//   constants   vertex (vc) or pixel (pc) float constants
//   vertices    the vertex data read (vd), the indices (ix)
//   state       depth (dc), blend (bl), colour mask (cm), mode (mc), colour control and
//               alpha test (cc), the vertex count (n)
//   shader      the pixel shader of a draw that writes no colour: with none of its own it
//               runs whichever the stream loaded last, and one that discards leaves holes
//               in the depth the next pass tests against
//
// It also lists the textures re-staged before the flash frame's submit: every draw of that
// frame sampled their new contents, including the ones recorded before the change. A moving
// camera changes every vertex constant every frame, so those cannot agree around the flash.

const FIELDS: [&str; 11] = ["ps", "vc", "pc", "vd", "ix", "dc", "bl", "cm", "mc", "cc", "n"];

fn kind_of(field: &str) -> &'static str {
    match field {
        "ps" => "shader",
        "vc" | "pc" | "fc" => "constants",
        "vd" | "ix" => "vertices",
        _ => "state",
    }
}

// A texture in a slot: kind (T, or R for a resolve), address, format, size, version (none
// for a resolve, whose id names this frame's copy), id.
type Texture = [String; 6];

struct Draw {
    skipped: Option<String>,
    fields: HashMap<String, String>,
    textures: Vec<(u32, Texture)>,
    key: [Option<String>; 6],
}

impl Draw {
    fn get(&self, field: &str) -> Option<&String> {
        self.fields.get(field)
    }
    fn shown(&self, field: &str) -> String {
        self.get(field).map_or("None".into(), String::clone)
    }
    fn writes_no_colour(&self) -> bool {
        self.get("cm").is_some_and(|cm| cm == "00000000")
    }
    // Everything but the id: a re-staged image keeps its id and moves its version.
    fn view(&self) -> Vec<(u32, [String; 5])> {
        self.textures.iter().map(|(slot, t)| (*slot, [0, 1, 2, 3, 4].map(|i| t[i].clone()))).collect()
    }
    fn name(&self) -> String {
        let tail = |f: &str| {
            let v = self.shown(f);
            let chars: Vec<char> = v.chars().collect();
            chars[chars.len().saturating_sub(8)..].iter().collect::<String>()
        };
        format!(
            "vs {} ps {} into {} prim {} n={} mesh {}/{}",
            tail("vs"),
            tail("ps"),
            self.shown("tgt"),
            self.shown("prim"),
            self.shown("n"),
            self.shown("va"),
            self.shown("ia")
        )
    }
}

struct Frame {
    number: u64,
    world: bool,
    late: Vec<String>,
    draws: Vec<Draw>,
}

fn load_frame(path: &Path) -> Result<Frame> {
    let text = read(path)?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    let bad = || format!("{}: not a draw list", path.display());
    let number = head.get(1).and_then(|n| n.parse().ok()).ok_or_else(bad)?;
    let world = head.get(3) == Some(&"1");
    let late = lines.next().unwrap_or("").split_whitespace().skip(1).map(String::from).collect();
    let mut draws = Vec::new();
    for line in lines {
        let Some((index, body)) = line.split_once(' ') else { continue };
        if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let (body, skipped) = match body.split_once(" SKIPPED=\"") {
            Some((body, why)) => (body, Some(why.trim_end_matches('"').to_string())),
            None => (body, None),
        };
        let mut draw = Draw { skipped, fields: HashMap::new(), textures: Vec::new(), key: Default::default() };
        for token in body.split_whitespace() {
            let (key, value) = token.split_once('=').unwrap_or((token, ""));
            let slot = key.strip_prefix('t').filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
            if let Some(slot) = slot {
                let parts: Vec<&str> = value.split(':').collect();
                let [kind, address, format, size, id, version] = parts[..] else {
                    return Err(format!("{}: a texture {token} not in six parts", path.display()));
                };
                let version = if kind == "R" { "" } else { version };
                let texture = [kind, address, format, size, version, id].map(String::from);
                let slot: u32 = slot.parse().map_err(|_| bad())?;
                match draw.textures.iter_mut().find(|(s, _)| *s == slot) {
                    Some(t) => t.1 = texture,
                    None => draw.textures.push((slot, texture)),
                }
            } else {
                draw.fields.insert(key.to_string(), value.to_string());
            }
        }
        // The alpha compare means nothing while the alpha test is off, and the stream
        // leaves it at whatever the last draw wanted.
        let cc = u32::from_str_radix(draw.get("cc").map_or("0", String::as_str), 16).map_err(|_| bad())?;
        if cc & 8 == 0 {
            draw.fields.insert("cc".into(), format!("{:08x}", cc & !7));
        }
        // The same draw is the same mesh through the same shaders into the same target. A
        // draw writing no colour often has no pixel shader of its own and runs whichever was
        // loaded last: that is reported as a difference, not taken for another draw.
        let ps = if draw.writes_no_colour() { Some("-".to_string()) } else { draw.get("ps").cloned() };
        draw.key = [
            draw.get("vs").cloned(),
            ps,
            draw.get("tgt").cloned(),
            draw.get("prim").cloned(),
            draw.get("va").cloned(),
            draw.get("ia").cloned(),
        ];
        draws.push(draw);
    }
    Ok(Frame { number, world, late, draws })
}

// The k-th draw of a mesh, shaders, target and primitive in one frame with the k-th in the
// other: not by place in the frame, as the shadow casters are sorted again every frame.
fn pairs(a: &Frame, b: &Frame) -> HashMap<usize, usize> {
    let mut seen: HashMap<&[Option<String>; 6], Vec<usize>> = HashMap::new();
    for (j, d) in b.draws.iter().enumerate() {
        seen.entry(&d.key).or_default().push(j);
    }
    let mut taken: HashMap<&[Option<String>; 6], usize> = HashMap::new();
    let mut out = HashMap::new();
    for (i, d) in a.draws.iter().enumerate() {
        let k = taken.entry(&d.key).or_insert(0);
        if let Some(&j) = seen.get(&d.key).and_then(|others| others.get(*k)) {
            out.insert(i, j);
        }
        *k += 1;
    }
    out
}

// A slot's texture as Python's repr of a tuple prints it, or None.
fn shown_texture(texture: Option<&[String; 5]>) -> String {
    match texture {
        None => "None".into(),
        Some(t) => format!("({})", t.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", ")),
    }
}

fn flash_draws(mark: &Path, frame: &str) -> Result {
    let mut names: Vec<String> = fs::read_dir(mark)
        .map_err(|e| format!("{}: {e}", mark.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let files: Vec<&String> = names.iter().filter(|n| n.starts_with("draws_r") && n.ends_with(".txt")).collect();
    if files.is_empty() {
        return Err(format!("no draw lists in {}: this mark was taken before the draw recorder", mark.display()));
    }
    let frames: Vec<Frame> = files.iter().map(|f| load_frame(&mark.join(f))).collect::<Result<_>>()?;
    let mut want: u64 = frame.parse().map_err(|_| format!("{frame}: not a frame number"))?;
    if want >= 1 && want as usize <= frames.len() && !frames.iter().any(|f| f.number == want) {
        let pictures: Vec<&String> = names.iter().filter(|n| n.starts_with('r') && n.ends_with(".png")).collect();
        want = match pictures.get(want as usize - 1) {
            Some(p) => p.get(1..7).and_then(|n| n.parse().ok()).ok_or(format!("{p}: no frame number in its name"))?,
            None => frames[want as usize - 1].number,
        };
    }
    let Some(at) = frames.iter().position(|f| f.number == want) else {
        return Err(format!(
            "frame {want} is not in this mark ({}..{})",
            frames[0].number,
            frames[frames.len() - 1].number
        ));
    };
    let flash = &frames[at];
    if !flash.world {
        println!("frame {want} drew no world: its picture shows the world of the last frame that did");
    }
    // Two world frames each side: the title updates some things every other frame (the
    // sun's shadow cascades), so the frames either side agree with the ones two away.
    let earlier: Vec<&Frame> = frames[..at].iter().rev().filter(|f| f.world).take(2).collect();
    let later: Vec<&Frame> = frames[at + 1..].iter().filter(|f| f.world).take(2).collect();
    if earlier.len() < 2 || later.len() < 2 {
        return Err("the flash frame needs two world frames on each side in the mark".into());
    }
    let around: Vec<&Frame> = earlier.into_iter().chain(later).collect();
    println!(
        "flash frame {} ({} draws) against {}",
        flash.number,
        flash.draws.len(),
        around.iter().map(|f| format!("{} ({})", f.number, f.draws.len())).collect::<Vec<_>>().join(", ")
    );
    let to: Vec<HashMap<usize, usize>> = around.iter().map(|f| pairs(flash, f)).collect();
    let mut lines: Vec<(&str, String, bool)> = Vec::new();

    // Drawn in all four, one fewer time in the flash frame.
    let reference = around[0];
    let reference_to: Vec<HashMap<usize, usize>> = around[1..].iter().map(|f| pairs(reference, f)).collect();
    let in_flash: HashSet<usize> = to[0].values().copied().collect();
    for (i, d) in reference.draws.iter().enumerate() {
        if in_flash.contains(&i) || !reference_to.iter().all(|m| m.contains_key(&i)) {
            continue;
        }
        lines.push(("missing", format!("missing: #{i} of {}: {}", reference.number, d.name()), d.writes_no_colour()));
    }

    for (i, d) in flash.draws.iter().enumerate() {
        if !to.iter().all(|m| m.contains_key(&i)) {
            continue;
        }
        let others: Vec<&Draw> = around.iter().zip(&to).map(|(f, m)| &f.draws[m[&i]]).collect();
        let depth = d.writes_no_colour();
        if let Some(why) = &d.skipped
            && !others.iter().any(|o| o.skipped.is_some())
        {
            lines.push(("skipped", format!("skipped: #{i} {}: {why}", d.name()), depth));
        }
        let views: Vec<Vec<(u32, [String; 5])>> = others.iter().map(|o| o.view()).collect();
        let mine = d.view();
        let slot_of =
            |view: &[(u32, [String; 5])], slot: u32| view.iter().find(|(s, _)| *s == slot).map(|(_, t)| t.clone());
        let mut slots: Vec<u32> = mine.iter().chain(views.iter().flatten()).map(|(s, _)| *s).collect();
        slots.sort();
        slots.dedup();
        for slot in slots {
            let theirs: HashSet<Option<[String; 5]>> = views.iter().map(|v| slot_of(v, slot)).collect();
            let (mine_t, first) = (slot_of(&mine, slot), slot_of(&views[0], slot));
            if theirs.len() == 1 && mine_t != first {
                lines.push((
                    "texture",
                    format!(
                        "texture: #{i} {} slot {slot}: {} where the others have {}",
                        d.name(),
                        shown_texture(mine_t.as_ref()),
                        shown_texture(first.as_ref())
                    ),
                    depth,
                ));
            }
        }
        for field in FIELDS {
            let theirs: HashSet<Option<&String>> = others.iter().map(|o| o.get(field)).collect();
            if theirs.len() == 1 && d.get(field) != others[0].get(field) {
                let kind = kind_of(field);
                lines.push((
                    kind,
                    format!(
                        "{kind}: #{i} {} {field}: {} where the others have {}",
                        d.name(),
                        d.shown(field),
                        others[0].shown(field)
                    ),
                    depth,
                ));
            }
        }
    }

    if !flash.late.is_empty() {
        let late: HashSet<&String> = flash.late.iter().collect();
        let mut users = Counter::new();
        for d in &flash.draws {
            for (_, t) in &d.textures {
                if late.contains(&t[5]) {
                    users.add((t[1].clone(), t[2].clone(), t[3].clone()), 1);
                }
            }
        }
        println!(
            "re-staged before this frame's submit: {} texture(s); drawn from by {} draw(s) of the frame",
            late.len(),
            users.total()
        );
        for ((address, format, size), count) in users.most_common(8) {
            println!("  {address} format {format} {size}: {count} draw(s)");
        }
    }

    if lines.is_empty() {
        println!("nothing the frames around agree on differs in the flash frame");
        return Ok(());
    }
    // What writes colour is what can be seen; depth-only draws differ from frame to frame
    // by the leftovers of the stream, and come after.
    for (title, depth) in [("draws that write colour", false), ("draws that write only depth", true)] {
        let part: Vec<&(&str, String, bool)> = lines.iter().filter(|l| l.2 == depth).collect();
        if part.is_empty() {
            println!("{title}: nothing differs");
            continue;
        }
        let mut count = Counter::new();
        for (kind, _, _) in &part {
            count.add(*kind, 1);
        }
        let counts: Vec<String> = count.most_common(usize::MAX).iter().map(|(k, v)| format!("{k} {v}")).collect();
        println!("{title}: {}", counts.join(", "));
        let mut shown: HashMap<&str, usize> = HashMap::new();
        for (kind, text, _) in part {
            let n = shown.entry(kind).or_insert(0);
            *n += 1;
            if *n <= 12 {
                println!("  {text}");
            } else if *n == 13 {
                println!("  ... and more {kind}");
            }
        }
    }
    Ok(())
}

// ---- pacing-waits -------------------------------------------------------------------------

// A wait's kind (K, D or W), and its value and up to three guest callers.
type WaitKey = (String, Vec<i64>);

fn pacing_waits(path: &str, thread: &str) -> Result {
    let tid: i64 = thread.parse().map_err(|_| format!("{thread}: not a thread id"))?;
    let text = read(path)?;
    let mut events = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [t, e, v, th] = f[..] else { return Err(format!("{path}: {line:?} is not four fields")) };
        let int = |s: &str| s.parse::<i64>().map_err(|_| format!("{path}: {s} is not a number"));
        events.push((int(t)?, e.to_string(), int(v)?, int(th)?));
    }
    let swaps: Vec<i64> = events.iter().filter(|e| e.1 == "S").map(|e| e.0).collect();
    let (&t0, &end) = (swaps.first().ok_or("no swaps in the trace")?, swaps.last().unwrap());
    let last = events.iter().map(|e| e.0).max().unwrap();
    let end = end.min(last);
    let (lo, hi) = (t0 as f64 + (end - t0) as f64 * 0.4, t0 as f64 + (end - t0) as f64 * 0.9);
    let mine: Vec<(i64, &str, i64)> = events
        .iter()
        .filter(|e| e.3 == tid && lo <= e.0 as f64 && e.0 as f64 <= hi)
        .map(|e| (e.0, e.1.as_str(), e.2))
        .collect();
    let frames = mine.iter().filter(|e| e.1 == "P").count() as f64;
    if frames == 0.0 {
        return Err(format!("thread {tid} presents nothing in 40-90% of the run: the waits are per frame"));
    }
    // (kind, value, callers) -> time, calls, outermost waits only.
    let mut by: Vec<(WaitKey, (i64, u64))> = Vec::new();
    let mut stack: Vec<(i64, &str, i64, Vec<i64>)> = Vec::new();
    for (i, &(t, e, v)) in mine.iter().enumerate() {
        if matches!(e, "K" | "D" | "W") {
            let callers: Vec<i64> = mine[i + 1..]
                .iter()
                .take_while(|m| matches!(m.1, "X" | "C"))
                .filter(|m| m.1 == "X")
                .map(|m| m.2)
                .collect();
            stack.push((t, e, v, callers.into_iter().take(3).collect()));
        } else if matches!(e, "k" | "R")
            && let Some((start, kind, value, callers)) = stack.pop()
            && stack.is_empty()
        {
            let key = (kind.to_string(), std::iter::once(value).chain(callers).collect());
            match by.iter_mut().find(|(k, _)| *k == key) {
                Some((_, (d, c))) => {
                    *d += t - start;
                    *c += 1;
                }
                None => by.push((key, (t - start, 1))),
            }
        }
    }
    let span = (mine.last().ok_or("no events of the thread")?.0 - mine[0].0) as f64 / 1000.0;
    println!("thread {tid}: {frames} presents over {span:.0} ms ({:.2} ms each)", span / frames);
    let mut sorted = by.clone();
    sorted.sort_by_key(|(_, (d, _))| std::cmp::Reverse(*d));
    for ((kind, values), (d, c)) in sorted.iter().take(10) {
        let kind = match kind.as_str() {
            "K" => "wait ",
            "D" => "sleep",
            _ => "pred ",
        };
        let chain: Vec<String> = values.iter().map(|x| format!("{x:08X}")).collect();
        println!(
            "  {kind} {}: {:.2} ms a frame, {:.2} calls",
            chain.join(" <- "),
            *d as f64 / frames / 1000.0,
            *c as f64 / frames
        );
    }
    let waiting: i64 = by.iter().map(|(_, (d, _))| d).sum();
    println!("waiting {:.2} ms a frame of {:.2}", waiting as f64 / frames / 1000.0, span / frames);
    Ok(())
}

// ---- perf-under ---------------------------------------------------------------------------

// perf script -F ip,sym: a sample is its frames, leaf first, one a line ("<ip> <symbol>"),
// and a blank line after it.
fn perf_under(want: &str) -> Result {
    let want = crate::pattern::Pattern::new(want)?;
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).map_err(|e| format!("standard input: {e}"))?;
    let mut counts: Counter<String> = Counter::new();
    let (mut total, mut frames, mut has, mut leaf) = (0, 0, false, String::new());
    for line in input.lines() {
        if line.is_empty() {
            if frames > 0 {
                if has {
                    counts.add(leaf.clone(), 1);
                }
                total += 1;
            }
            (has, frames) = (false, 0);
            continue;
        }
        // Less the address; the name ends at its arguments.
        let trimmed = line.trim_start_matches([' ', '\t']);
        let hex = trimmed.bytes().take_while(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()).count();
        let symbol = if hex > 0 && trimmed[hex..].starts_with(' ') { &trimmed[hex + 1..] } else { line };
        let name = symbol.strip_prefix("(anonymous namespace)::").unwrap_or(symbol);
        let name = name.split('(').next().unwrap_or(name);
        if frames == 0 {
            leaf = name.to_string();
        }
        frames += 1;
        if want.is_match(symbol) {
            has = true;
        }
    }
    let mut sum = 0;
    for (name, count) in counts.most_common(usize::MAX) {
        println!("{count:5} {name}");
        sum += count;
    }
    println!("{sum:5} under it, of {total} samples");
    Ok(())
}

// ---- samples ------------------------------------------------------------------------------

struct Samples {
    // start, end, file offset, file.
    maps: Vec<(u64, u64, u64, String)>,
    names: HashMap<u64, String>,
    // thread, pc.
    samples: Vec<(u64, u64)>,
}

fn load_samples(path: &str) -> Result<Samples> {
    let text = read(path)?;
    let mut s = Samples { maps: Vec::new(), names: HashMap::new(), samples: Vec::new() };
    let hex = |t: &str| u64::from_str_radix(t, 16).map_err(|_| format!("{path}: {t} is not hex"));
    for line in text.lines() {
        let p: Vec<&str> = line.split_whitespace().collect();
        match line.as_bytes().first() {
            Some(b'M') if p.len() >= 4 => {
                let (a, b) = p[1].split_once('-').ok_or(format!("{path}: {line:?}"))?;
                s.maps.push((hex(a)?, hex(b)?, hex(p[3])?, p.get(6).unwrap_or(&"?").to_string()));
            }
            Some(b'T') if p.len() >= 2 => {
                let rest = line.trim_start()[1..].trim_start();
                let name = rest.split_once(char::is_whitespace).map_or("", |(_, n)| n.trim());
                s.names.insert(p[1].parse().map_err(|_| format!("{path}: {line:?}"))?, name.to_string());
            }
            Some(b'S') if p.len() >= 3 => {
                s.samples.push((p[1].parse().map_err(|_| format!("{path}: {line:?}"))?, hex(p[2])?));
            }
            _ => {}
        }
    }
    Ok(s)
}

fn lines_of(command: &mut Command) -> Result<Vec<String>> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command.output().map_err(|e| format!("{name}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).split('\n').map(String::from).collect())
}

// nm's functions, by address.
fn symbol_table(lines: &[String], kinds: &str) -> Vec<(u64, String)> {
    lines
        .iter()
        .filter_map(|line| {
            let mut p = line.splitn(3, char::is_whitespace);
            let (address, kind, name) = (p.next()?, p.next()?, p.next()?);
            let name = name.trim_start();
            (kinds.is_empty() || (kind.len() == 1 && kinds.contains(kind)))
                .then(|| Some((u64::from_str_radix(address, 16).ok()?, name.to_string())))
                .flatten()
        })
        .collect()
}

fn enclosing(table: &[(u64, String)], address: u64) -> Option<&String> {
    table.partition_point(|(a, _)| *a <= address).checked_sub(1).map(|k| &table[k].1)
}

fn first_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

fn percent(counter: &Counter<String>, most: usize, of: usize) {
    for (name, count) in counter.most_common(most) {
        println!("{:5.1}% {name}", 100.0 * count as f64 / of as f64);
    }
}

fn samples(path: &str, binary: &str, want: &str) -> Result {
    let s = load_samples(path)?;
    let thread = |t: u64| s.names.get(&t).cloned().unwrap_or_else(|| t.to_string());
    let mut by: Counter<String> = Counter::new();
    for &(t, _) in &s.samples {
        by.add(thread(t), 1);
    }
    let busiest: Vec<String> = by.most_common(12).iter().map(|(n, c)| format!("{n} {c}")).collect();
    println!("{} samples; {}", s.samples.len(), busiest.join(", "));
    let mine: Vec<u64> = s.samples.iter().filter(|&&(t, _)| thread(t) == want).map(|&(_, pc)| pc).collect();
    let (mut objects, mut pcs): (Counter<String>, Counter<u64>) = (Counter::new(), Counter::new());
    for &pc in &mine {
        match s.maps.iter().find(|m| m.0 <= pc && pc < m.1) {
            Some((a, _, offset, name)) => {
                objects.add(name.rsplit('/').next().unwrap_or(name).to_string(), 1);
                if name.ends_with("/mw2") {
                    pcs.add(pc - a + offset, 1);
                }
            }
            None => objects.add("?".into(), 1),
        }
    }
    let objects: Vec<String> = objects.most_common(8).iter().map(|(n, c)| format!("'{n}': {c}")).collect();
    println!("{want} {} {{{}}}", mine.len(), objects.join(", "));
    let addresses: Vec<u64> = pcs.0.iter().map(|(a, _)| *a).collect();
    if addresses.is_empty() {
        return Err("no samples in mw2".into());
    }
    let outer = lines_of(
        Command::new("addr2line").args(["-f", "-C", "-e", binary]).args(addresses.iter().map(|a| format!("{a:x}"))),
    )?;
    let table = symbol_table(&lines_of(Command::new("nm").args(["-C", "--defined-only", "-n", binary]))?, "tTwW");
    let (mut functions, mut inlined, mut lines): (Counter<String>, Counter<String>, Counter<String>) =
        (Counter::new(), Counter::new(), Counter::new());
    for (i, (address, count)) in pcs.0.iter().enumerate() {
        functions.add(enclosing(&table, *address).map_or("?".into(), |n| first_chars(n, 90)), *count);
        inlined.add(first_chars(outer.get(2 * i).map_or("", String::as_str), 90), *count);
        let line = outer.get(2 * i + 1).map_or("", String::as_str);
        lines.add(line.rsplit('/').next().unwrap_or(line).split(' ').next().unwrap_or("").to_string(), *count);
    }
    println!("-- by enclosing function");
    percent(&functions, 28, mine.len());
    println!("-- by innermost inlined function");
    percent(&inlined, 40, mine.len());
    println!("-- by line");
    percent(&lines, 45, mine.len());
    Ok(())
}

fn samples_libs(path: &str, want: &str) -> Result {
    let s = load_samples(path)?;
    let mine: Vec<u64> = s.samples.iter().filter(|&&(t, _)| t.to_string() == want).map(|&(_, pc)| pc).collect();
    let mut per: Vec<(String, Counter<u64>)> = Vec::new();
    for &pc in &mine {
        let Some((a, _, offset, name)) =
            s.maps.iter().find(|m| m.0 <= pc && pc < m.1 && !m.3.ends_with("/mw2") && m.3.starts_with('/'))
        else {
            continue;
        };
        let index = match per.iter().position(|(n, _)| n == name) {
            Some(i) => i,
            None => {
                per.push((name.clone(), Counter::new()));
                per.len() - 1
            }
        };
        per[index].1.add(pc - a + offset, 1);
    }
    for (name, pcs) in &per {
        let table = symbol_table(&lines_of(Command::new("nm").args(["-D", "-C", "--defined-only", "-n", name]))?, "");
        let mut functions: Counter<String> = Counter::new();
        for (address, count) in &pcs.0 {
            functions.add(enclosing(&table, *address).cloned().unwrap_or("?".into()), *count);
        }
        println!("{} {}", name.rsplit('/').next().unwrap_or(name), pcs.total());
        for (function, count) in functions.most_common(8) {
            println!("   {:5.1}% {function}", 100.0 * count as f64 / mine.len() as f64);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_log_lines() {
        assert_eq!(pressed("[W] FLASH MARK 3: pad Y pressed"), Some(3));
        assert_eq!(pressed("[W] FLASH MARK 3: now at renderer frame 9"), None);
        assert_eq!(
            writing("FLASH MARK 2: writing 40 frames, renderer 100..139, texture 50..89, to x"),
            Some((2, [100, 139, 50, 89]))
        );
        let (what, frame) =
            empty_texture("textures:   still empty at submit, 256x256 fmt 18 at 0A1B2C3D (256KB), frame 77: x")
                .unwrap();
        assert_eq!((what.as_str(), frame), ("256x256 fmt 18 at 0A1B2C3D", Some(77)));
    }

    #[test]
    fn a_png_of_a_pnm() {
        let png = png_of_pnm(b"P6\n# made\n2 1\n255\n\xff\x00\x00\x00\xff\x00").unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        // IEND's CRC is the same in every PNG.
        assert_eq!(&png[png.len() - 4..], [0xAE, 0x42, 0x60, 0x82]);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }
}
