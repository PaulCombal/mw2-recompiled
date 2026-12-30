// The shaders of the campaign and of the multiplayer compiled before either is played
// (src/runtime/compile_shaders.rs). Each game compiles its own, since a driver may
// find a shader only for the program that had it compiled: this starts the game for that
// alone, and reads how it goes and what it came to from
// its standard output. Closing its standard input stops it, and so does the launcher's
// end.
#![deny(unsafe_code)]

use crate::play::{CAMPAIGN, MULTIPLAYER};
use mw2_shaders::pass;
pub use mw2_shaders::pass::{Pass, Progress};
use mw2_shaders::shader_build::Title;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

// How long a game asked to stop has to end by itself: a shader being compiled is finished
// first, and the cache written.
const STOP_WAIT: Duration = Duration::from_secs(15);

/// Brings `title`'s compiled shaders up to date, unless they are (or whether they are or
/// not, `always`). `device` is the device_id the game draws on when it named one, else
/// empty. Blocks until done.
pub fn compile(title: Title, device: &[u8], always: bool, progress: &Progress) -> Pass {
    match run(title, device, always, progress) {
        Ok(pass) => pass,
        Err(error) => Pass { error: error.into_bytes(), ..Pass::default() },
    }
}

fn run(title: Title, device: &[u8], always: bool, progress: &Progress) -> Result<Pass, String> {
    let program = match title {
        Title::Campaign => CAMPAIGN,
        Title::Multiplayer => MULTIPLAYER,
    };
    let failed = |error: std::io::Error| format!("{program} could not be started: {error}");
    // By its whole path: a bare name would be looked for along PATH.
    let mut command = Command::new(std::path::absolute(Path::new(program)).map_err(failed)?);
    command.arg(pass::ARGUMENT);
    if always {
        command.arg(pass::ALWAYS);
    }
    if let Ok(device) = std::str::from_utf8(device)
        && !device.is_empty()
    {
        command.args([pass::DEVICE, device]);
    }
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a diagnostics build is a console program.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(failed)?;
    let mut input = child.stdin.take();
    let output = child.stdout.take().ok_or("no pipe to the game")?;

    // Read on a thread of its own, this one watching for CANCEL.
    let reader = std::thread::scope(|scope| {
        let reading = scope.spawn(|| {
            let mut reader = pass::Reader::default();
            let mut output = BufReader::new(output);
            let mut line = Vec::new();
            while output.read_until(b'\n', &mut line).is_ok_and(|read| read != 0) {
                while line.last().is_some_and(|byte| matches!(byte, b'\n' | b'\r')) {
                    line.pop();
                }
                reader.read(&line, progress);
                line.clear();
            }
            reader
        });
        let mut cancelled: Option<Instant> = None;
        while !reading.is_finished() {
            if progress.cancel.load(Ordering::SeqCst) {
                input = None;
                // A game that does not end, held in the driver by a shader: it is ended.
                // Its cache and marker are whole at any moment (each written beside and
                // renamed), and it looks for the end of its input between two shaders.
                if cancelled.get_or_insert_with(Instant::now).elapsed() > STOP_WAIT {
                    let _ = child.kill();
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // A panic aborts the launcher (panic = "abort"): the thread always returns.
        reading.join().unwrap_or_else(|_| unreachable!())
    });
    drop(input);
    let status = child.wait().map_err(|error| error.to_string())?;
    if !reader.ended && progress.cancel.load(Ordering::SeqCst) {
        // (ended here, or by itself before it could say so: stopped all the same)
        return Ok(pass::Pass { cancelled: true, ..reader.pass });
    }
    if !reader.ended {
        return Err(format!("{program} ended before it was done ({status})"));
    }
    Ok(reader.pass)
}
