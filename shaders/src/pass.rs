// The compile pass as the launcher sees it: how it goes and what it came to. The game
// runs the pass (src/runtime/compile_shaders.rs) and writes both as lines on its standard
// output, a name and a value each. `why` says what no longer fits and that the pass
// compiles; `files`, `read`, `shaders` and `compiled` are Progress's counters as they grow; `pass <name> <value>` are Pass's
// fields, those that are not its default, and `end` is the last line: a game that ended
// without it did not finish. The launcher says one thing back, by closing the game's
// standard input: stop. It closes too when the launcher ends.

use ash::vk;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// How the pass is going, for the window to draw and the terminal mode to print.
#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    /// The marker has been looked at: reading or compiling now.
    pub checked: AtomicBool,
    /// What no longer fits; set before `checked`.
    pub why: Mutex<Vec<u8>>,
    pub files: AtomicU32,
    pub files_read: AtomicU32,
    pub shaders: AtomicU32,
    pub compiled: AtomicU32,
}

/// Which of Progress's counters.
#[derive(Clone, Copy)]
pub enum Count {
    Files,
    FilesRead,
    Shaders,
    Compiled,
}

impl Progress {
    pub fn counter(&self, which: Count) -> &AtomicU32 {
        match which {
            Count::Files => &self.files,
            Count::FilesRead => &self.files_read,
            Count::Shaders => &self.shaders,
            Count::Compiled => &self.compiled,
        }
    }

    /// What no longer fits, then that the marker has been looked at.
    pub fn set_checked(&self, why: &[u8]) {
        *self.why.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = why.to_vec();
        self.checked.store(true, Ordering::SeqCst);
    }
}

/// The graphics card the shaders are for: its name, PCI ids and driver.
#[derive(Clone, Default, PartialEq)]
pub struct Card {
    pub name: Vec<u8>,
    pub vendor: u32,
    pub pci: u32,
    /// Its driver's VkDriverId; 0 when the device is older than Vulkan 1.2.
    pub driver: vk::DriverId,
}

/// What a pass came to.
#[derive(Clone, Default, PartialEq)]
pub struct Pass {
    pub ok: bool,
    pub cancelled: bool,
    /// Nothing to do: the marker fits.
    pub current: bool,
    /// Why not, when not.
    pub error: Vec<u8>,
    /// Why it ran: what no longer fit.
    pub why: Vec<u8>,
    /// The GPU it compiled for, by name, and by its id (shaders/src/pipeline.rs, device_id).
    pub device: Vec<u8>,
    pub device_id: Vec<u8>,
    /// The device compiles shaders only with a draw's state: none could be. Also on a
    /// marker that fits, which says so by its 0 shaders (marker::compiled).
    pub no_libraries: bool,
    /// Its maker, model and driver: which driver to offer (launcher/src/driver.rs).
    pub card: Card,
    /// Distinct shaders of this game's.
    pub shaders: u32,
    /// The translator cannot make (the game cannot draw them either), and why, how many.
    pub untranslated: u32,
    pub reasons: BTreeMap<Vec<u8>, u32>,
    /// Translated, and the driver would not compile.
    pub refused: u32,
    /// Already in the cache the pass started from: an earlier pass's for the same build and
    /// device, or the other game's.
    pub from_cache: u32,
    /// Marker::found_again's.
    pub found_again: (u32, u32),
    pub read_seconds: f64,
    pub compile_seconds: f64,
    pub cache_bytes: u64,
}

/// The argument the launcher starts a game with for a pass.
pub const ARGUMENT: &str = "--compile-shaders";
/// Compiled again even when the marker fits.
pub const ALWAYS: &str = "--always";
/// The device_id to compile for, in the argument after it.
pub const DEVICE: &str = "--device";

const COUNTS: [(&str, Count); 4] =
    [("files", Count::Files), ("read", Count::FilesRead), ("shaders", Count::Shaders), ("compiled", Count::Compiled)];

/// What of a Progress has been written.
#[derive(Default)]
pub struct Written {
    checked: bool,
    counts: [u32; COUNTS.len()],
}

// A line: a value's own line ends would end it early.
fn line(out: &mut impl Write, name: &str, value: &[u8]) -> io::Result<()> {
    let mut text = name.as_bytes().to_vec();
    text.push(b' ');
    text.extend(value.iter().map(|&byte| if matches!(byte, b'\n' | b'\r') { b' ' } else { byte }));
    text.push(b'\n');
    out.write_all(&text)
}

/// Writes what of `progress` is new since `written`.
pub fn write_progress(out: &mut impl Write, progress: &Progress, written: &mut Written) -> io::Result<()> {
    if !written.checked && progress.checked.load(Ordering::SeqCst) {
        written.checked = true;
        let why = progress.why.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        line(out, "why", &why)?;
    }
    for ((name, count), last) in COUNTS.into_iter().zip(&mut written.counts) {
        let now = progress.counter(count).load(Ordering::SeqCst);
        if now != *last {
            *last = now;
            line(out, name, now.to_string().as_bytes())?;
        }
    }
    out.flush()
}

/// Writes what the pass came to, and the end.
pub fn write_pass(out: &mut impl Write, pass: &Pass) -> io::Result<()> {
    let mut say = |name: &str, value: &[u8]| line(out, &format!("pass {name}"), value);
    for (name, on) in
        [("ok", pass.ok), ("cancelled", pass.cancelled), ("current", pass.current), ("no-libraries", pass.no_libraries)]
    {
        if on {
            say(name, b"1")?;
        }
    }
    for (name, text) in [
        ("error", &pass.error),
        ("why", &pass.why),
        ("device", &pass.device),
        ("device-id", &pass.device_id),
        ("card", &pass.card.name),
    ] {
        if !text.is_empty() {
            say(name, text)?;
        }
    }
    for (name, number) in [
        ("card-vendor", u64::from(pass.card.vendor)),
        ("card-pci", u64::from(pass.card.pci)),
        ("card-driver", pass.card.driver.as_raw() as u64),
        ("shaders", u64::from(pass.shaders)),
        ("untranslated", u64::from(pass.untranslated)),
        ("refused", u64::from(pass.refused)),
        ("from-cache", u64::from(pass.from_cache)),
        ("found-again", u64::from(pass.found_again.0)),
        ("looked-up", u64::from(pass.found_again.1)),
        ("cache-bytes", pass.cache_bytes),
        ("read-ms", (pass.read_seconds * 1000.0) as u64),
        ("compile-ms", (pass.compile_seconds * 1000.0) as u64),
    ] {
        if number != 0 {
            say(name, number.to_string().as_bytes())?;
        }
    }
    for (reason, count) in &pass.reasons {
        say("reason", &[count.to_string().as_bytes(), b" ", reason].concat())?;
    }
    line(out, "end", b"")?;
    out.flush()
}

/// The launcher's side: the lines read back.
#[derive(Default)]
pub struct Reader {
    pub pass: Pass,
    /// The last line came.
    pub ended: bool,
}

// A name and what follows the first space after it.
fn split(line: &[u8]) -> (&[u8], &[u8]) {
    match line.iter().position(|&byte| byte == b' ') {
        Some(at) => (&line[..at], &line[at + 1..]),
        None => (line, b""),
    }
}

fn number(value: &[u8]) -> u64 {
    std::str::from_utf8(value).ok().and_then(|text| text.parse().ok()).unwrap_or(0)
}

impl Reader {
    /// One line, without its end: a progress line put in `progress`, any other kept. One
    /// it does not know is passed over.
    pub fn read(&mut self, line: &[u8], progress: &Progress) {
        let (name, value) = split(line);
        match name {
            b"why" => progress.set_checked(value),
            b"pass" => self.field(value),
            b"end" => self.ended = true,
            _ => {
                if let Some((_, count)) = COUNTS.into_iter().find(|(known, _)| known.as_bytes() == name) {
                    progress.counter(count).store(number(value) as u32, Ordering::SeqCst);
                }
            }
        }
    }

    fn field(&mut self, line: &[u8]) {
        let (name, value) = split(line);
        let pass = &mut self.pass;
        let (text, count) = (|| value.to_vec(), number(value));
        match name {
            b"ok" => pass.ok = true,
            b"cancelled" => pass.cancelled = true,
            b"current" => pass.current = true,
            b"no-libraries" => pass.no_libraries = true,
            b"error" => pass.error = text(),
            b"why" => pass.why = text(),
            b"device" => pass.device = text(),
            b"device-id" => pass.device_id = text(),
            b"card" => pass.card.name = text(),
            b"card-vendor" => pass.card.vendor = count as u32,
            b"card-pci" => pass.card.pci = count as u32,
            b"card-driver" => pass.card.driver = vk::DriverId::from_raw(count as i32),
            b"shaders" => pass.shaders = count as u32,
            b"untranslated" => pass.untranslated = count as u32,
            b"refused" => pass.refused = count as u32,
            b"from-cache" => pass.from_cache = count as u32,
            b"found-again" => pass.found_again.0 = count as u32,
            b"looked-up" => pass.found_again.1 = count as u32,
            b"cache-bytes" => pass.cache_bytes = count,
            b"read-ms" => pass.read_seconds = count as f64 / 1000.0,
            b"compile-ms" => pass.compile_seconds = count as f64 / 1000.0,
            b"reason" => {
                let (count, reason) = split(value);
                pass.reasons.insert(reason.to_vec(), number(count) as u32);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[u8]) -> Vec<&[u8]> {
        text.split(|&byte| byte == b'\n').filter(|line| !line.is_empty()).collect()
    }

    #[test]
    fn a_pass_reads_back_as_written() {
        let pass = Pass {
            ok: true,
            cancelled: true,
            current: true,
            error: b"mp_rust.ff: not whole".to_vec(),
            why: b"The graphics driver has changed.".to_vec(),
            device: "Radeon\u{2122} RX 6600".into(),
            device_id: b"00aa".to_vec(),
            no_libraries: true,
            card: Card { name: b"A card".to_vec(), vendor: 0x1002, pci: 0x73ff, driver: vk::DriverId::from_raw(1) },
            shaders: 7961,
            untranslated: 2,
            reasons: [(b"no such opcode".to_vec(), 2)].into(),
            refused: 3,
            from_cache: 4,
            found_again: (63, 64),
            read_seconds: 1.25,
            compile_seconds: 61.5,
            cache_bytes: u64::MAX,
        };
        let mut out = Vec::new();
        write_pass(&mut out, &pass).unwrap();
        let mut reader = Reader::default();
        for line in lines(&out) {
            assert!(!reader.ended);
            reader.read(line, &Progress::default());
        }
        assert!(reader.ended);
        assert!(reader.pass == pass);
    }

    #[test]
    fn progress_reads_back_and_is_written_once() {
        let (from, to) = (Progress::default(), Progress::default());
        let (mut out, mut written) = (Vec::new(), Written::default());
        write_progress(&mut out, &from, &mut written).unwrap();
        assert!(out.is_empty());
        *from.why.lock().unwrap() = b"One line\r\nand another".to_vec();
        from.checked.store(true, Ordering::SeqCst);
        from.shaders.store(100, Ordering::SeqCst);
        from.compiled.store(7, Ordering::SeqCst);
        write_progress(&mut out, &from, &mut written).unwrap();
        let once = out.len();
        write_progress(&mut out, &from, &mut written).unwrap();
        assert_eq!(out.len(), once);
        let mut reader = Reader::default();
        for line in lines(&out) {
            reader.read(line, &to);
        }
        assert!(to.checked.load(Ordering::SeqCst) && !reader.ended);
        assert_eq!(*to.why.lock().unwrap(), b"One line  and another");
        assert_eq!((to.shaders.load(Ordering::SeqCst), to.compiled.load(Ordering::SeqCst)), (100, 7));
    }
}
