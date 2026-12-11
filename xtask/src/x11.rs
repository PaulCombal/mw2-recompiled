// cargo xtask close-window [--net] <window id>: closes a window as its title bar's button
// does, speaking X's own protocol over its socket (no libX11 needed to build xtask).
//
// Without --net the window is sent WM_DELETE_WINDOW, which SDL turns into a quit: the game
// ends as when the player closes it, and writes its reports. With --net the window manager
// is asked instead (_NET_CLOSE_WINDOW), which is what makes a program under Wine get
// WM_CLOSE. xdotool's windowclose destroys the X window instead, and SDL's next call on it
// ends the game with an X error before its reports; keys sent to close a window reach
// whatever has the focus. Find the id with `xdotool search --pid <pid> --name
// '^Modern Warfare 2$'`.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

pub const USAGE: &str = "usage: cargo xtask close-window [--net] <window id>
        closes a window as its close button does: WM_DELETE_WINDOW to the window, or with
        --net _NET_CLOSE_WINDOW to the window manager (a program under Wine). The id is
        decimal or 0x hex, as xdotool search prints it";

type Result<T> = std::result::Result<T, String>;

pub fn main(args: Vec<String>) -> ExitCode {
    let (net, rest) = match args.first().map(String::as_str) {
        Some("--net") => (true, &args[1..]),
        _ => (false, &args[..]),
    };
    let [id] = rest else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let window = match id.strip_prefix("0x").map_or_else(|| id.parse(), |hex| u32::from_str_radix(hex, 16)) {
        Ok(w) => w,
        Err(_) => {
            eprintln!("{id}: not a window id\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match close_window(window, net) {
        Ok(()) => {
            println!("{} sent to {window:#x}", if net { "_NET_CLOSE_WINDOW" } else { "WM_DELETE_WINDOW" });
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("close-window: {e}");
            ExitCode::from(1)
        }
    }
}

pub fn close_window(window: u32, net: bool) -> Result<()> {
    // In SendEvent 0 and 1 mean the window under the pointer and the one with the focus,
    // which could be the IDE's.
    if window < 2 {
        return Err(format!("{window} is not a window id"));
    }
    let mut x = Display::open()?;
    let mut data = [0u32; 5];
    let (destination, mask, kind) = if net {
        // CurrentTime, and the request comes from a pager or a tool.
        data[1] = 2;
        (x.root, (1 << 20) | (1 << 19), x.intern("_NET_CLOSE_WINDOW")?)
    } else {
        data[0] = x.intern("WM_DELETE_WINDOW")?;
        (window, 0, x.intern("WM_PROTOCOLS")?)
    };
    // SendEvent with a ClientMessage of format 32.
    let mut request = Vec::with_capacity(44);
    request.extend_from_slice(&[25, 0]);
    request.extend_from_slice(&11u16.to_le_bytes());
    request.extend_from_slice(&destination.to_le_bytes());
    request.extend_from_slice(&(mask as u32).to_le_bytes());
    request.extend_from_slice(&[33, 32, 0, 0]);
    request.extend_from_slice(&window.to_le_bytes());
    request.extend_from_slice(&kind.to_le_bytes());
    for word in data {
        request.extend_from_slice(&word.to_le_bytes());
    }
    x.send(&request)?;
    // SendEvent has no reply: a round trip after it shows whether the server refused it.
    x.send(&[43, 0, 1, 0])?;
    x.reply().map(|_| ())
}

struct Display {
    socket: UnixStream,
    root: u32,
}

fn padded(n: usize) -> usize {
    n.div_ceil(4) * 4
}

fn u16_le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

// The MIT-MAGIC-COOKIE-1 for display `number` on this machine, from the Xauthority file.
fn cookie(number: &str) -> Option<Vec<u8>> {
    let path =
        std::env::var("XAUTHORITY").ok().or_else(|| std::env::var("HOME").ok().map(|h| format!("{h}/.Xauthority")))?;
    let file = std::fs::read(path).ok()?;
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    let mut at = 0;
    let field = |at: &mut usize| -> Option<Vec<u8>> {
        let n = u16::from_be_bytes(file.get(*at..*at + 2)?.try_into().ok()?) as usize;
        let value = file.get(*at + 2..*at + 2 + n)?.to_vec();
        *at += 2 + n;
        Some(value)
    };
    let mut fallback = None;
    while at + 2 <= file.len() {
        let family = u16::from_be_bytes([file[at], file[at + 1]]);
        at += 2;
        let (address, entry_number, name, data) = (field(&mut at)?, field(&mut at)?, field(&mut at)?, field(&mut at)?);
        if name != b"MIT-MAGIC-COOKIE-1" || entry_number != number.as_bytes() {
            continue;
        }
        // Local (256) for this host's name, or any address (65535).
        if (family == 256 && address == host.as_bytes()) || family == 65535 {
            return Some(data);
        }
        fallback.get_or_insert(data);
    }
    fallback
}

impl Display {
    fn open() -> Result<Display> {
        let name = std::env::var("DISPLAY").map_err(|_| "no DISPLAY")?;
        let local = name.strip_prefix(':').ok_or(format!("DISPLAY={name}: only a local display is reached"))?;
        let number = local.split('.').next().unwrap_or("0");
        let path = format!("/tmp/.X11-unix/X{number}");
        let socket = UnixStream::connect(&path).map_err(|e| format!("{path}: {e}"))?;
        let mut x = Display { socket, root: 0 };
        let (auth_name, auth_data) = match cookie(number) {
            Some(data) => (b"MIT-MAGIC-COOKIE-1".to_vec(), data),
            None => (Vec::new(), Vec::new()),
        };
        let mut setup = vec![b'l', 0, 11, 0, 0, 0];
        setup.extend_from_slice(&(auth_name.len() as u16).to_le_bytes());
        setup.extend_from_slice(&(auth_data.len() as u16).to_le_bytes());
        setup.extend_from_slice(&[0, 0]);
        for part in [&auth_name, &auth_data] {
            setup.extend_from_slice(part);
            setup.resize(padded(setup.len()), 0);
        }
        x.send(&setup)?;
        let mut head = [0u8; 8];
        x.read(&mut head)?;
        let mut body = vec![0u8; u16_le(&head, 6) as usize * 4];
        x.read(&mut body)?;
        if head[0] != 1 {
            let reason = if head[0] == 0 { &body[..(head[1] as usize).min(body.len())] } else { &body[..] };
            return Err(format!(
                "the X server refused the connection: {}",
                String::from_utf8_lossy(reason).trim_end_matches('\0').trim()
            ));
        }
        // The first screen's root, after the vendor and the pixmap formats.
        let vendor = u16_le(&body, 16) as usize;
        let formats = body[21] as usize;
        x.root = u32_le(&body, 32 + padded(vendor) + 8 * formats);
        Ok(x)
    }

    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.socket.write_all(bytes).map_err(|e| format!("X socket: {e}"))
    }

    fn read(&mut self, into: &mut [u8]) -> Result<()> {
        self.socket.read_exact(into).map_err(|e| format!("X socket: {e}"))
    }

    // The next reply, skipping events; an error is an Err naming its code.
    fn reply(&mut self) -> Result<Vec<u8>> {
        loop {
            let mut packet = vec![0u8; 32];
            self.read(&mut packet)?;
            match packet[0] {
                0 => {
                    let what = match packet[1] {
                        3 => "BadWindow".to_string(),
                        5 => "BadAtom".to_string(),
                        code => format!("error {code}"),
                    };
                    return Err(format!("the X server answered {what} (resource {:#x})", u32_le(&packet, 4)));
                }
                1 => {
                    let mut more = vec![0u8; u32_le(&packet, 4) as usize * 4];
                    self.read(&mut more)?;
                    packet.extend(more);
                    return Ok(packet);
                }
                _ => continue,
            }
        }
    }

    fn intern(&mut self, name: &str) -> Result<u32> {
        let mut request = vec![16, 0];
        request.extend_from_slice(&((8 + padded(name.len())) as u16 / 4).to_le_bytes());
        request.extend_from_slice(&(name.len() as u16).to_le_bytes());
        request.extend_from_slice(&[0, 0]);
        request.extend_from_slice(name.as_bytes());
        request.resize(8 + padded(name.len()), 0);
        self.send(&request)?;
        Ok(u32_le(&self.reply()?, 8))
    }
}
