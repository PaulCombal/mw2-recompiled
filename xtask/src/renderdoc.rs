// cargo xtask renderdoc <what>: RenderDoc around the game and Xenia (RENDERDOC, default
// ~/git/renderdoc_1.46, names the install).
//
//   script <script.py> <out.txt> [args...]   an analysis script run in qrenderdoc, which
//                                            is closed afterwards whatever the script does
//   capture [--title sp|mp] [map] [folder]    the game under renderdoccmd: F10 captures
//   xenia [iso] [folder]                     Xenia under renderdoccmd: F12 captures

use crate::image::quoted;
use crate::root;
use crate::run::{Result, sleep, wait_for};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const USAGE: &str = "\
cargo xtask renderdoc <what>   (RENDERDOC=<install>, default ~/git/renderdoc_1.46)

  script <script.py> <out.txt> [args...]
        runs a RenderDoc analysis script in qrenderdoc and leaves no window: qrenderdoc
        --python runs the script inside a live Qt application, whose event loop carries
        on when the script returns, so the script runs through a shim that ends the
        process whatever it does, its window is moved off the screen as it maps, and the
        process is killed after 300 s. The script's output and errors go to out.txt;
        sys.argv is the script and args. The only way to run one
  capture [--title sp|mp] [map] [folder]
        plays the game with a window under renderdoccmd: F10 captures the next four
        frames that draw the world, F11 every frame until F11 again. The campaign's
        trainer or the multiplayer's mp_afghan by default; captures in ./captures. Arrows
        = d-pad, Z = A, X = B, Enter = START. Close the window to end the run, which
        writes the reports; the log goes to run.log beside the captures
  xenia [iso] [folder]
        plays the disc (MW2_ISO) in Xenia under renderdoccmd: F12 or Print Screen
        captures (captures/xenia_*.rdc). The AppImage (XENIA_APPIMAGE, default
        ~/Téléchargements/xenia_canary_linux.AppImage) is unpacked once into XENIA_DIR
        (~/xenia-rd/xenia), as RenderDoc would attach to its launcher";

pub fn main(args: Vec<String>) -> ExitCode {
    let result = match args.first().map(String::as_str) {
        Some("script") if args.len() >= 3 => script(&args[1], &args[2], &args[3..]),
        Some("capture") => capture(&args[1..]),
        Some("xenia") if args.len() <= 3 => xenia(args.get(1), args.get(2)),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

// The install, with its renderdoccmd there.
fn install() -> Result<PathBuf> {
    let rd = std::env::var("RENDERDOC").map(PathBuf::from).unwrap_or_else(|_| home().join("git/renderdoc_1.46"));
    if rd.join("bin/renderdoccmd").is_file() {
        Ok(rd)
    } else {
        Err(format!("renderdoccmd not found under {} -- set RENDERDOC=<renderdoc install>", rd.display()))
    }
}

// In a memory scope, as every run: a capture or an analysis at 1080p can take the
// machine's memory. The scope execs the program, so the child is the program itself.
fn scoped(program: &Path) -> Command {
    crate::run::scoped("8G", &program.display().to_string())
}

fn library_path(rd: &Path) -> String {
    match std::env::var("LD_LIBRARY_PATH") {
        Ok(old) if !old.is_empty() => format!("{}/lib:{old}", rd.display()),
        _ => format!("{}/lib", rd.display()),
    }
}

fn absolute(path: &str) -> Result<String> {
    std::path::absolute(path).map(|p| p.display().to_string()).map_err(|e| format!("{path}: {e}"))
}

fn script(script: &str, out: &str, args: &[String]) -> Result<u8> {
    let rd = install()?;
    let (script, out) = (absolute(script)?, absolute(out)?);
    let argv: Vec<String> = std::iter::once(&script).chain(args).map(|a| quoted(a)).collect();
    let shim = std::env::temp_dir().join(format!("rd_shim_{}.py", std::process::id()));
    let text = format!(
        "import os, sys, traceback
sys.argv = [{argv}]
_out = open({out}, \"w\", buffering=1)
class _Tee:
    def __init__(s, *f): s.f = f
    def write(s, t):
        for x in s.f:
            try: x.write(t); x.flush()
            except Exception: pass
    def flush(s):
        for x in s.f:
            try: x.flush()
            except Exception: pass
sys.stdout = sys.stderr = _Tee(_out)
try:
    exec(compile(open({script}).read(), {script}, \"exec\"), {{\"__name__\": \"__main__\"}})
except Exception:
    traceback.print_exc()
finally:
    try: _out.flush(); _out.close()
    except Exception: pass
    os._exit(0)
",
        argv = argv.join(", "),
        out = quoted(&out),
        script = quoted(&script),
    );
    fs::write(&shim, text).map_err(|e| format!("{}: {e}", shim.display()))?;
    let mut child = scoped(&rd.join("bin/qrenderdoc"))
        .arg("--python")
        .arg(&shim)
        .env("LD_LIBRARY_PATH", format!("{}/lib", rd.display()))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("qrenderdoc: {e}"))?;
    // Every window of this qrenderdoc, moved off the screen as it maps, for ten seconds.
    let pid = child.id().to_string();
    let done = Arc::new(AtomicBool::new(false));
    let watching = done.clone();
    let watcher = std::thread::spawn(move || {
        for _ in 0..200 {
            if watching.load(Ordering::Relaxed) {
                break;
            }
            let found = Command::new("xdotool").args(["search", "--pid", &pid]).stderr(Stdio::null()).output();
            for window in found.iter().flat_map(|o| {
                String::from_utf8_lossy(&o.stdout).into_owned().lines().map(String::from).collect::<Vec<_>>()
            }) {
                Command::new("xdotool").args(["windowminimize", &window]).stderr(Stdio::null()).status().ok();
                Command::new("xdotool")
                    .args(["windowmove", &window, "-4000", "-4000"])
                    .stderr(Stdio::null())
                    .status()
                    .ok();
            }
            sleep(0.05);
        }
    });
    let code = wait_for(&mut child, 300);
    done.store(true, Ordering::Relaxed);
    watcher.join().ok();
    // Only this one: another session's RenderDoc is not ours to close.
    child.kill().ok();
    child.wait().ok();
    fs::remove_file(&shim).ok();
    Ok(u8::try_from(code).unwrap_or(1))
}

fn capture(args: &[String]) -> Result<u8> {
    let (mut title, mut positional) = ("sp".to_string(), Vec::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--title" => title = args.next().cloned().ok_or("--title sp|mp")?,
            _ if arg.starts_with("--") => return Err(format!("{arg}: no such option\n\n{USAGE}")),
            _ => positional.push(arg.clone()),
        }
    }
    // The multiplayer also needs a network link reported, or it starts no match.
    let (build, image, default_map, link) = match title.as_str() {
        "sp" => ("build", "mw2/default.pe", "trainer", false),
        "mp" => ("build-mp", "mw2/default_mp.pe", "mp_afghan", true),
        _ => return Err(format!("--title must be sp or mp, not '{title}'")),
    };
    let rd = install()?;
    let map = positional.first().cloned().unwrap_or(default_map.into());
    let out = match positional.get(1) {
        Some(folder) => absolute(folder)?,
        None => std::env::current_dir().map_err(|e| e.to_string())?.join("captures").display().to_string(),
    };
    if positional.len() > 2 {
        return Err(USAGE.into());
    }
    fs::create_dir_all(&out).map_err(|e| format!("{out}: {e}"))?;
    let root = root();
    println!("==============================================================");
    println!(" title:    {title} ({build}/mw2)");
    println!(" map:      {map}");
    println!(" captures: {out}");
    println!(" Press F10 when you see the defect, or F11 to start and stop");
    println!(" capturing every frame (for flicker). Close the window to finish.");
    println!(" Watch this terminal: every F10 prints a line, and so does a");
    println!(" capture that could not be taken.");
    println!("==============================================================");
    // The image and the game folder are named: without them the executable starts as a
    // player's copy would, from its own folder, and opens the launcher.
    let mut command = scoped(&rd.join("bin/renderdoccmd"));
    command
        .args(["capture", "-w", "-d"])
        .arg(&root)
        .arg("-c")
        .arg(format!("{out}/by_hand"))
        .arg(root.join(build).join("mw2"))
        .args([image, "mw2/game"])
        .env("MW2_CONSOLE", format!("1:map {map}"))
        .env("MW2_RENDERDOC_OUT", format!("{out}/by_hand"))
        .env("LD_LIBRARY_PATH", library_path(&rd))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if link {
        command.env("MW2_NET_LINK", "1");
    }
    // The run's log goes to the terminal and to run.log beside the captures: the lines that
    // explain a capture print during the run and at its end, and the terminal scrolls them.
    let mut child = command.spawn().map_err(|e| format!("renderdoccmd: {e}"))?;
    let log = fs::File::create(format!("{out}/run.log")).map_err(|e| format!("{out}/run.log: {e}"))?;
    let tee = |stream: Box<dyn std::io::Read + Send>, mut log: fs::File, error: bool| {
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(std::result::Result::ok) {
                if error {
                    eprintln!("{line}");
                } else {
                    println!("{line}");
                }
                writeln!(log, "{line}").ok();
            }
        })
    };
    let out_thread = tee(Box::new(child.stdout.take().unwrap()), log.try_clone().map_err(|e| e.to_string())?, false);
    let err_thread = tee(Box::new(child.stderr.take().unwrap()), log, true);
    child.wait().map_err(|e| e.to_string())?;
    out_thread.join().ok();
    err_thread.join().ok();
    println!();
    println!("log: {out}/run.log");
    println!("--- captures written -------------------------------------------");
    let captures = rdc_files(&out, "");
    if captures.is_empty() {
        println!("  none. If F10 printed nothing at all, the key never reached the");
        println!("  game -- click the game window first so it has focus.");
    }
    for capture in captures {
        println!("  {capture}");
    }
    Ok(0)
}

fn rdc_files(folder: &str, prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(prefix) && n.ends_with(".rdc"))
        .collect();
    out.sort();
    out
}

// Where the squashfs of an AppImage starts: where the ELF runtime in front of it ends, its
// section header table being the last thing in that ELF.
fn squashfs_offset(appimage: &Path) -> Result<u64> {
    let mut head = [0u8; 64];
    let mut file = fs::File::open(appimage).map_err(|e| format!("{}: {e}", appimage.display()))?;
    std::io::Read::read_exact(&mut file, &mut head).map_err(|e| format!("{}: {e}", appimage.display()))?;
    let section_headers = u64::from_le_bytes(head[0x28..0x30].try_into().unwrap());
    let (entry, count) = (u16::from_le_bytes([head[0x3A], head[0x3B]]), u16::from_le_bytes([head[0x3C], head[0x3D]]));
    Ok(section_headers + entry as u64 * count as u64)
}

fn xenia(iso: Option<&String>, folder: Option<&String>) -> Result<u8> {
    let rd = install()?;
    let iso = match iso {
        Some(iso) => iso.clone(),
        None => std::env::var("MW2_ISO").map_err(|_| "the disc image: an argument or MW2_ISO")?,
    };
    if !Path::new(&iso).is_file() {
        return Err(format!("no ISO at {iso} -- pass its path as the first argument"));
    }
    let iso = absolute(&iso)?;
    let out = match folder {
        Some(f) => absolute(f)?,
        None => root().join("captures").display().to_string(),
    };
    let var = |name: &str, default: PathBuf| std::env::var(name).map(PathBuf::from).unwrap_or(default);
    let appimage = var("XENIA_APPIMAGE", home().join("Téléchargements/xenia_canary_linux.AppImage"));
    let xenia_dir = var("XENIA_DIR", home().join("xenia-rd/xenia"));
    let xenia = xenia_dir.join("usr/bin/xenia_canary");
    if !xenia.is_file() {
        if !appimage.is_file() {
            return Err(format!(
                "no Xenia at {} and no AppImage at {} -- set XENIA_APPIMAGE",
                xenia.display(),
                appimage.display()
            ));
        }
        let offset = squashfs_offset(&appimage)?;
        println!("unpacking {} (squashfs at {offset}) into {}", appimage.display(), xenia_dir.display());
        if let Some(parent) = xenia_dir.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        if xenia_dir.exists() {
            fs::remove_dir_all(&xenia_dir).map_err(|e| format!("{}: {e}", xenia_dir.display()))?;
        }
        let unpacked = Command::new("unsquashfs")
            .args(["-q", "-o", &offset.to_string(), "-d"])
            .arg(&xenia_dir)
            .arg(&appimage)
            .stdout(Stdio::null())
            .status()
            .map_err(|e| format!("unsquashfs: {e}"))?;
        if !unpacked.success() {
            return Err("unsquashfs failed".into());
        }
    }
    fs::create_dir_all(&out).map_err(|e| format!("{out}: {e}"))?;
    println!("==============================================================");
    println!(" xenia:    {}", xenia.display());
    println!(" iso:      {iso}");
    println!(" captures: {out}/xenia_*.rdc");
    println!(" Keep Xenia on its Vulkan backend. Press F12 or Print Screen");
    println!(" when the frame you want is on screen; RenderDoc's overlay in");
    println!(" the corner shows it is attached. Close the window to finish.");
    println!("==============================================================");
    // Only RenderDoc's own libraries on the path: Xenia finds the ones the AppImage bundled
    // by its RUNPATH, and on LD_LIBRARY_PATH they would be handed to renderdoccmd too.
    scoped(&rd.join("bin/renderdoccmd"))
        .args(["capture", "-w", "-d"])
        .arg(&xenia_dir)
        .arg("-c")
        .arg(format!("{out}/xenia"))
        .arg(&xenia)
        .arg(&iso)
        .env("LD_LIBRARY_PATH", library_path(&rd))
        .status()
        .map_err(|e| format!("renderdoccmd: {e}"))?;
    println!();
    println!("--- captures written -------------------------------------------");
    let captures = rdc_files(&out, "xenia");
    if captures.is_empty() {
        println!("  none. If there was no RenderDoc overlay in the window, RenderDoc");
        println!("  did not attach -- send the output above.");
    }
    for capture in captures {
        println!("  {capture}");
    }
    Ok(0)
}
