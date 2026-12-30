// cargo xtask run <scenario>: the game run as a check or a measurement, each run in a
// memory scope (systemd-run --scope, which runs the game as its own process, so the child
// is the game), the kernel log read for GPU faults afterwards, and the log summed up.
// Linux only, as the commands it drives are. online.rs has the scenarios of several copies.

use crate::online;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Result<T = ()> = std::result::Result<T, String>;

pub const USAGE: &str = "usage: cargo xtask run <scenario> [options] [VAR=value...]

VAR=value arguments are switches for the game (docs/switches.md). --bin <path> runs
another executable than the scenario's build. Logs go to diagnosis/.

  guarded <seconds> <log> <command...>
        how a script or an agent runs the game: waits for mains power, no game running,
        a load under 3 and a quiet IDE; runs <command> from the repository with that
        timeout, in a 6 GB scope; then reads the kernel log. A GPU fault writes
        diagnosis/STOP-FAULT and every later guarded run refuses (delete the file once
        the fault is understood). Exit: the command's (124 timed out), 97 refused, 98 a
        GPU fault during this run
  flight <map> <flight> <name>
        a campaign flight replayed for A/B numbers (docs/performance.md): <flight> is a
        file of tools/routes (roadkill-flight, ssdd-flight); diagnosis/bench/<name>.log
  tour <name> [--seconds 270]
        Team Player, god and noclip, a jump every 3 s between 16 spots, so the texture
        cache keeps streaming; diagnosis/roadkill/<name>.log
  profile <name>
        perf on the GPU ring's consumer thread for 30 s of the multiplayer route
        (mp_afghan); diagnosis/perf/<name>.data, read with perf report -i
  wine-level <name> <folder with mw2.exe>
        the training level under Wine for 90 s, from diagnosis/wine-<name>/, ended by
        closing its window; waits as guarded does
  flash-hunt [--magenta] [--no-frames] [--frames 40] [--map mp_afghan] [--no-shadow]
        play and press Y on the pad (or F7) at each flash; docs/switches.md has the
        switches; the report goes to diagnosis/hunt/<date-time>/report.txt
  map-port-check <PC maps folder> <stock folder> [out] [PC game folder]
        the map converter (cargo build --release -p mw2-mapport) on its four test maps,
        each byte for byte against its reference conversion. The maps folder holds
        <map>/<map>.ff for mp_toujane_v2, mp_dome, mp_box_hjacked and mp_dust2. The
        stock folder holds the game's files the conversions take from, and the
        references: reference/<map>/, or reference-game/<map>/ when a PC game folder
        is given, the converter's own output when it was last changed on purpose (a
        change meant to alter the files is checked by hand, then out is copied over
        them). out defaults to /tmp/map-port-check
";

pub fn main(args: Vec<String>) -> ExitCode {
    let root = crate::root();
    if let Err(e) = std::env::set_current_dir(&root) {
        eprintln!("{}: {e}", root.display());
        return ExitCode::from(2);
    }
    let Some((scenario, rest)) = args.split_first() else {
        eprintln!("{USAGE}{}{}", crate::replay::USAGE, online::USAGE);
        return ExitCode::from(2);
    };
    let result = match scenario.as_str() {
        "guarded" => return guarded(rest),
        "flight" => flight(rest),
        "tour" => tour(rest),
        "profile" => profile(rest),
        "wine-level" => wine_level(rest),
        "flash-hunt" => flash_hunt(rest),
        "replay-diff" => crate::replay::replay_diff(rest),
        "map-port-check" => map_port_check(rest),
        _ => match online::main(scenario, rest) {
            Some(result) => result,
            None => Err(format!("{USAGE}{}{}", crate::replay::USAGE, online::USAGE)),
        },
    };
    std::io::stdout().flush().ok();
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

// ---- the arguments ----

/// A scenario's arguments: --name value or --name=value, --flag, VAR=value for the game,
/// and the rest in order.
pub struct Args {
    pub positional: Vec<String>,
    pub env: Vec<(String, String)>,
    options: Vec<(String, Option<String>)>,
}

impl Args {
    /// `valued` names the options that take a value.
    pub fn parse(args: &[String], valued: &[&str]) -> Result<Args> {
        let (mut positional, mut env, mut options) = (Vec::new(), Vec::new(), Vec::new());
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if let Some(name) = arg.strip_prefix("--") {
                let (name, inline) = match name.split_once('=') {
                    Some((name, value)) => (name.to_string(), Some(value.to_string())),
                    None => (name.to_string(), None),
                };
                let value = if valued.contains(&name.as_str()) {
                    Some(inline.or_else(|| args.next().cloned()).ok_or(format!("--{name} needs a value"))?)
                } else {
                    None
                };
                options.push((name, value));
            } else if let Some((name, value)) = switch(arg) {
                env.push((name, value));
            } else {
                positional.push(arg.clone());
            }
        }
        Ok(Args { positional, env, options })
    }
    pub fn flag(&self, name: &str) -> bool {
        self.options.iter().any(|(n, _)| n == name)
    }
    pub fn value(&self, name: &str) -> Option<String> {
        self.options.iter().rev().find(|(n, _)| n == name).and_then(|(_, v)| v.clone())
    }
    pub fn number(&self, name: &str, default: u64) -> Result<u64> {
        self.value(name).map_or(Ok(default), |v| v.parse().map_err(|_| format!("--{name}: {v} is not a number")))
    }
    /// Refuses an option nobody asked for.
    pub fn only(&self, known: &[&str]) -> Result {
        match self.options.iter().find(|(n, _)| !known.contains(&n.as_str())) {
            Some((n, _)) => Err(format!("unknown option --{n}")),
            None => Ok(()),
        }
    }
}

/// VAR=value, VAR in capitals, digits and underscores.
pub fn switch(arg: &str) -> Option<(String, String)> {
    let (name, value) = arg.split_once('=')?;
    let good = !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    good.then(|| (name.to_string(), value.to_string()))
}

/// "VAR=value VAR=value", as an option's value.
pub fn switches(text: &str) -> Result<Vec<(String, String)>> {
    text.split_whitespace().map(|word| switch(word).ok_or(format!("{word}: not VAR=value"))).collect()
}

// ---- running ----

pub fn epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A command in a memory scope: the child is the command itself.
pub fn scoped(memory: &str, program: &str) -> Command {
    let mut command = Command::new("systemd-run");
    command.args([
        "--user",
        "--scope",
        "--quiet",
        "-p",
        &format!("MemoryMax={memory}"),
        "-p",
        "MemorySwapMax=0",
        program,
    ]);
    command
}

/// The kernel log's GPU faults since `since` (seconds since 1970).
pub fn gpu_faults(since: u64) -> Vec<String> {
    let out = Command::new("journalctl").args(["-k", "--since", &format!("@{since}")]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            lower.find("amdgpu").is_some_and(|at| lower[at..].contains("fault"))
        })
        .map(String::from)
        .collect()
}

/// Every game running, anyone's: the build's mw2, a player folder's mw2-sp and mw2-mp
/// (the launcher's names), and each with .exe under Wine.
pub fn games() -> Vec<u32> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let comm = fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        let name = comm.trim_end().strip_suffix(".exe").unwrap_or(comm.trim_end());
        if matches!(name, "mw2" | "mw2-sp" | "mw2-mp") {
            found.push(pid);
        }
    }
    found
}

/// SIGTERM, as kill sends it.
pub fn terminate(pid: u32) {
    let _ = Command::new("kill").arg(pid.to_string()).stderr(Stdio::null()).status();
}

pub fn sleep(seconds: f64) {
    std::thread::sleep(Duration::from_secs_f64(seconds));
}

/// The child's end, or after `seconds` SIGTERM and 10 s later SIGKILL, as timeout -k 10
/// does: then 124.
pub fn wait_for(child: &mut Child, seconds: u64) -> i32 {
    let start = Instant::now();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return code(status);
        }
        if start.elapsed() >= Duration::from_secs(seconds) {
            terminate(child.id());
            let killed = Instant::now();
            while killed.elapsed() < Duration::from_secs(10) {
                if let Ok(Some(_)) = child.try_wait() {
                    return 124;
                }
                sleep(0.2);
            }
            let _ = child.kill();
            let _ = child.wait();
            return 124;
        }
        sleep(0.2);
    }
}

/// An exit status as the shell gives it: 128 + the signal for one killed by a signal.
pub fn code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

pub fn read(path: impl AsRef<Path>) -> String {
    fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn cut(line: &str, width: usize) -> &str {
    match line.char_indices().nth(width) {
        Some((at, _)) => &line[..at],
        None => line,
    }
}

// ---- waiting for a quiet machine ----

fn mains() -> bool {
    fs::read_to_string("/sys/class/power_supply/AC/online").map_or(true, |s| s.trim() == "1")
}

fn load() -> f64 {
    read("/proc/loadavg").split_whitespace().next().and_then(|l| l.parse().ok()).unwrap_or(0.0)
}

/// The CPU ticks of every process under RustRover but the Claude sessions it hosts, whose
/// subtree is this work, exited children counted through their parent's cutime.
fn ide_ticks() -> u64 {
    let mut table = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let stat = read(entry.path().join("stat"));
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else { continue };
        let comm = stat[open + 1..close].to_string();
        let fields: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        let parent = fields.get(1).and_then(|f| f.parse::<u32>().ok()).unwrap_or(0);
        let ticks: u64 = fields.get(11..15).map_or(0, |f| f.iter().filter_map(|x| x.parse::<u64>().ok()).sum());
        table.push((pid, comm, parent, ticks));
    }
    let mut stack: Vec<u32> = table.iter().filter(|t| t.1 == "rustrover").map(|t| t.0).collect();
    let mut total = 0;
    while let Some(pid) = stack.pop() {
        let Some(me) = table.iter().find(|t| t.0 == pid) else { continue };
        if me.1 == "claude" {
            continue;
        }
        total += me.3;
        stack.extend(table.iter().filter(|t| t.2 == pid).map(|t| t.0));
    }
    total
}

/// Waits for two 10 s windows in a row with the IDE under IDE_QUIET cores (1.0). RustRover
/// at rest measured 0.21-0.26 cores in 2026-11, 0.75 on 2026-12-11 with agent sessions open
/// in it; indexing takes several.
fn ide_quiet() {
    let quiet: f64 = std::env::var("IDE_QUIET").ok().and_then(|q| q.parse().ok()).unwrap_or(1.0);
    // Linux's USER_HZ.
    let hz = 100.0;
    let (mut good, mut said) = (0, false);
    while good < 2 {
        let a = ide_ticks();
        sleep(10.0);
        let cores = ide_ticks().saturating_sub(a) as f64 / hz / 10.0;
        if cores < quiet {
            good += 1;
        } else {
            good = 0;
            if !said {
                println!("  waiting: the IDE uses {cores:.2} cores");
                said = true;
            }
        }
    }
}

/// Waits for mains power, no game of anyone's, a load under 3 and a quiet IDE; parks the
/// pointer, whose place the launcher's focus follows. The start, for the kernel log.
fn prelude() -> u64 {
    let mut said = false;
    while !mains() || !games().is_empty() || load() >= 3.0 {
        if !said {
            println!("waiting: mains={} games={:?} load={:.1}", mains(), games(), load());
            said = true;
        }
        sleep(60.0);
    }
    ide_quiet();
    let _ = Command::new("xdotool").args(["mousemove", "0", "0"]).status();
    epoch()
}

// ---- the scenarios ----

const STOP: &str = "diagnosis/STOP-FAULT";

fn guarded(args: &[String]) -> ExitCode {
    let refuse = |message: &str, code: u8| {
        println!("guarded: {message}");
        ExitCode::from(code)
    };
    if Path::new(STOP).exists() {
        return refuse(&format!("refused, {STOP} exists (an earlier run faulted the GPU)"), 97);
    }
    let (Some(seconds), Some(log), Some(command)) =
        (args.first(), args.get(1), args.get(2..).filter(|c| !c.is_empty()))
    else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let Some(seconds) = seconds.parse::<u64>().ok().filter(|s| (1..=900).contains(s)) else {
        return refuse("seconds must be 1..900", 2);
    };
    if command.iter().any(|a| a == "MW2_WINDOW=0") {
        return refuse("the window is always shown; MW2_WINDOW=0 refused", 2);
    }
    let start = prelude();
    let Ok(out) = fs::File::create(log) else { return refuse(&format!("cannot write {log}"), 2) };
    let mut run = scoped("6G", &command[0]);
    run.args(&command[1..]).stdin(Stdio::null()).stdout(out.try_clone().unwrap()).stderr(out);
    let status = match run.spawn() {
        Ok(mut child) => wait_for(&mut child, seconds),
        Err(e) => return refuse(&format!("{}: {e}", command[0]), 2),
    };
    let faults = gpu_faults(start);
    println!("faults {}", faults.len());
    if !faults.is_empty() {
        let _ = fs::write(STOP, faults.iter().take(5).map(|f| format!("{f}\n")).collect::<String>());
        return refuse(&format!("GPU FAULT during this run; wrote {STOP}, no further runs allowed"), 98);
    }
    ExitCode::from(status.clamp(0, 255) as u8)
}

/// The executable: --bin, or the scenario's build.
fn executable(args: &Args, build: &str) -> Result<String> {
    let bin = args.value("bin").unwrap_or_else(|| build.to_string());
    if Path::new(&bin).exists() {
        Ok(bin)
    } else {
        Err(format!("{bin} is not there: build it, or name another with --bin"))
    }
}

fn flight(args: &[String]) -> Result<u8> {
    let args = Args::parse(args, &["bin"])?;
    args.only(&["bin"])?;
    let [map, flight, name] = &args.positional[..] else { return Err(USAGE.to_string()) };
    let bin = executable(&args, "build/mw2")?;
    let route = format!("tools/routes/{flight}.txt");
    if !Path::new(&route).exists() {
        return Err(format!("{route} is not there"));
    }
    fs::create_dir_all("diagnosis/bench").map_err(|e| e.to_string())?;
    let log = format!("diagnosis/bench/{name}.log");
    let start = epoch();
    let mut run = scoped("5G", &bin);
    run.args(["mw2/default.pe", "mw2/game"])
        .env("MW2_STUTTERS", "1")
        .env("MW2_CONSOLE", format!("1:set ui_autoContinue 1;2:devmap {map};20:god;21:noclip"))
        .env("MW2_FLY_PATH", &route)
        .env("MW2_QUIT_AFTER_ARRIVAL", "1")
        .env("MW2_WATCHDOG", "240")
        .env("MW2_LOG_FILE", &log)
        .envs(args.env.iter().cloned())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = run.status().map(code).map_err(|e| format!("{bin}: {e}"))?;
    let faults = gpu_faults(start).len();
    println!("{name} exit {status} faults {faults}: {}", flight_summary(&read(&log)));
    Ok(0)
}

/// A flight's numbers from its log: frames a second, world frames, frames lost, ms a frame
/// and the texture stalls.
pub fn flight_summary(log: &str) -> String {
    let (mut fps, mut frames, mut lost, mut ms, mut stalls) = ("", 0.0, "", 0.0, String::new());
    for line in log.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let n = f.len();
        if line.contains("renderer: ") && line.contains("world frames") && n >= 5 {
            frames = f.get(2).and_then(|x| x.parse().ok()).unwrap_or(0.0);
            fps = f[n - 5];
        }
        if line.contains("stutters: ")
            && line.contains("of play")
            && let Some(i) = (1..n.saturating_sub(1)).find(|&i| f[i] == "frames" && f[i + 1] == "lost;")
        {
            lost = f[i - 1];
        }
        if line.contains("over the whole run")
            && let Some(i) = (2..n).find(|&i| f[i] == "executing")
        {
            ms = f[i - 2].parse().unwrap_or(0.0);
        }
        if line.contains("STALL: over") && n >= 7 {
            stalls += &format!(" {}s", f[n - 7]);
        }
    }
    let per_frame = if frames > 0.0 { ms / frames } else { 0.0 };
    format!("{fps} fps, {frames} frames, {lost} lost, {per_frame:.2} ms/frame, stalls:{stalls}")
}

// Team Player's 16 spots, visited in turn from 25 s, one every 3 s, each turned 97 degrees
// further than the last.
const TOUR: [(i32, i32); 16] = [
    (-1100, -3000),
    (-2793, 2833),
    (-6886, 8666),
    (-1966, 1166),
    (-6060, 7000),
    (-1140, -500),
    (-5233, 5333),
    (-313, -2166),
    (-4406, 3666),
    (-6100, 9500),
    (-3580, 2000),
    (-5273, 7833),
    (-2753, 333),
    (-4446, 6166),
    (-1926, -1333),
    (-3620, 4500),
];

fn tour_console() -> String {
    let mut console = String::from("1:set ui_autoContinue 1;2:devmap roadkill;20:god;21:noclip");
    for k in 0..80 {
        let (x, y) = TOUR[k % 16];
        console += &format!(";{}:setviewpos {x} {y} 350 {} 10", 25 + 3 * k, 97 * k % 360);
    }
    console
}

fn tour(args: &[String]) -> Result<u8> {
    let args = Args::parse(args, &["bin", "seconds"])?;
    args.only(&["bin", "seconds"])?;
    let [name] = &args.positional[..] else { return Err(USAGE.to_string()) };
    let bin = executable(&args, "build/mw2")?;
    let seconds = args.number("seconds", 270)?;
    fs::create_dir_all("diagnosis/roadkill").map_err(|e| e.to_string())?;
    let log = format!("diagnosis/roadkill/{name}.log");
    let _ = fs::remove_file(&log);
    let start = epoch();
    let mut run = scoped("6G", &bin);
    run.args(["mw2/default.pe", "mw2/game"])
        .env("MW2_STUTTERS", "1")
        .env("MW2_ENGINE_LOG", "1")
        .env("MW2_LOG_TIME", "1")
        .env("MW2_RUN_SECONDS", seconds.to_string())
        .env("MW2_CONSOLE", tour_console())
        .env("MW2_LOG_FILE", &log)
        .envs(args.env.iter().cloned())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = run.spawn().map_err(|e| format!("{bin}: {e}"))?;
    let status = wait_for(&mut child, seconds + 40);
    println!("{name} exit {status} faults {}", gpu_faults(start).len());
    let text = read(&log);
    let wanted = ["STALL: over", "evicted", "MB held", "a second in play", "validation mess", "uploaded ("];
    for line in text.lines() {
        if wanted.iter().any(|p| line.contains(p))
            || numbered(line, "textures: ", 0, " held")
            || numbered(line, "stutters: ", 1, "")
        {
            println!("{}", cut(line, 260));
        }
    }
    Ok(0)
}

fn profile(args: &[String]) -> Result<u8> {
    let args = Args::parse(args, &["bin"])?;
    args.only(&["bin"])?;
    let [name] = &args.positional[..] else { return Err(USAGE.to_string()) };
    let bin = executable(&args, "build-mp/mw2")?;
    fs::create_dir_all("diagnosis/perf").map_err(|e| e.to_string())?;
    let (log, out, data) = (
        format!("diagnosis/perf/{name}.log"),
        format!("diagnosis/perf/{name}.out"),
        format!("diagnosis/perf/{name}.data"),
    );
    let _ = fs::remove_file(&log);
    let output = fs::File::create(&out).map_err(|e| format!("{out}: {e}"))?;
    let mut run = scoped("6G", &bin);
    run.args(["mw2/default_mp.pe", "mw2/game"])
        .env("LC_ALL", "C")
        .envs(canonical_route())
        // The VAR=value arguments last, as in every scenario: they are what was asked for.
        .envs(args.env.iter().cloned())
        .env("MW2_LOG_FILE", &log)
        .stdout(output.try_clone().unwrap())
        .stderr(output);
    let mut child = run.spawn().map_err(|e| format!("{bin}: {e}"))?;
    while !read(&log).contains("in the world now") {
        if child.try_wait().ok().flatten().is_some() {
            return Err(format!("the game ended first: {log}"));
        }
        sleep(1.0);
    }
    sleep(5.0);
    let consumer = fs::read_dir(format!("/proc/{}/task", child.id()))
        .into_iter()
        .flatten()
        .flatten()
        .find(|task| read(task.path().join("comm")).trim_end() == "gpu ring consum")
        .map(|task| task.file_name().to_string_lossy().into_owned());
    let Some(tid) = consumer else {
        terminate(child.id());
        return Err(format!("no consumer thread in {}", child.id()));
    };
    let perf = Command::new("perf")
        .args(["record", "-t", &tid, "--call-graph", "dwarf,65528", "-F", "200", "-o", &data, "--", "sleep", "30"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.wait();
    match perf {
        Ok(status) if status.success() => {
            println!("{data}: perf report -i {data}");
            Ok(0)
        }
        _ => Err(format!(
            "perf record failed (kernel.perf_event_paranoid is {})",
            read("/proc/sys/kernel/perf_event_paranoid").trim()
        )),
    }
}

/// The measured multiplayer route's switches (mp_afghan, tools/routes/route.txt and
/// route2.txt; a fixed team, so every run walks the same way).
pub fn canonical_route() -> Vec<(String, String)> {
    [
        ("MW2_TEAM_UP", "1"),
        ("MW2_WINDOW", "1"),
        ("MW2_NET_LINK", "1"),
        ("MW2_CONSOLE", "3:map mp_afghan"),
        ("MW2_WALK_PATH", "tools/routes/route.txt,tools/routes/route2.txt"),
        ("MW2_QUIT_AFTER_ARRIVAL", "5"),
        ("MW2_WATCHDOG", "240"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect()
}

/// The PIDs of processes whose command line names `exe`.
fn naming(exe: &str) -> Vec<u32> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        if pid == std::process::id() {
            continue;
        }
        let line = fs::read(entry.path().join("cmdline")).unwrap_or_default();
        if String::from_utf8_lossy(&line).replace('\0', " ").contains(exe) {
            found.push(pid);
        }
    }
    found
}

/// A guest path under Wine: Z: and the repository's place.
pub fn windows_path(path: &Path) -> String {
    format!("Z:{}", path.display()).replace('/', "\\")
}

fn wine_level(args: &[String]) -> Result<u8> {
    let args = Args::parse(args, &[])?;
    args.only(&[])?;
    let [name, folder] = &args.positional[..] else { return Err(USAGE.to_string()) };
    let exe = fs::canonicalize(Path::new(folder).join("mw2.exe")).map_err(|e| format!("{folder}/mw2.exe: {e}"))?;
    let exe_text = exe.display().to_string();
    let start = prelude();
    let root = crate::root();
    // Never the repository's root: Wine is another machine to the game, and saves/ would
    // get a new profile.
    let work = root.join(format!("diagnosis/wine-{name}"));
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(work.join("wine.log"));
    let errors = fs::File::create(work.join("wine.err")).map_err(|e| e.to_string())?;
    let mut run = scoped("5G", "wine");
    run.arg(&exe)
        .arg(root.join("mw2/default.pe"))
        .arg(root.join("mw2/game"))
        .current_dir(&work)
        .env("WINEDEBUG", "-all")
        .env("MW2_LOG_FILE", "wine.log")
        .env("MW2_INPUT_SCRIPT", "200:a")
        .env("MW2_CONSOLE", "1:set ui_autoContinue 1;2:devmap trainer")
        .envs(args.env.iter().cloned())
        .stdout(Stdio::null())
        .stderr(errors);
    let begun = Instant::now();
    let mut child = run.spawn().map_err(|e| format!("wine: {e}"))?;
    sleep(90.0);
    // A release build has no MW2_RUN_SECONDS: the run ends as a player ends it, which makes
    // it write its audio line with the underrun count.
    let mut closed = Vec::new();
    for pid in naming(&exe_text) {
        let windows = Command::new("xdotool")
            .args(["search", "--pid", &pid.to_string(), "--name", "^Modern Warfare 2$"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        for window in windows.split_whitespace() {
            if window.parse().is_ok_and(|id| crate::x11::close_window(id, true).is_ok()) {
                closed.push(window.to_string());
            }
        }
    }
    for _ in 0..60 {
        if naming(&exe_text).is_empty() {
            break;
        }
        sleep(1.0);
    }
    let left = naming(&exe_text);
    left.iter().for_each(|&pid| terminate(pid));
    let remaining = 300u64.saturating_sub(begun.elapsed().as_secs()).max(1);
    wait_for(&mut child, remaining);
    let list =
        |items: Vec<String>| if items.is_empty() { " none".to_string() } else { format!(" {}", items.join(" ")) };
    println!("{name} closed:{} left:{}", list(closed), list(left.iter().map(u32::to_string).collect()));
    let log = read(work.join("wine.log"));
    // Without the log's "[I] " in front.
    let strip = |line: &str| {
        let b = line.as_bytes();
        if b.len() >= 4 && b[0] == b'[' && b[2] == b']' && b[3] == b' ' {
            line[4..].to_string()
        } else {
            line.to_string()
        }
    };
    for line in log.lines().filter(|l| l.contains("underrun") || numbered(l, "audio: ", 1, " call")).take(3) {
        println!("{}", strip(line));
    }
    let frame = log.match_indices("frame ").filter_map(|(at, _)| {
        let digits: String = log[at + 6..].chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty()).then(|| format!("frame {digits}"))
    });
    let textures: Vec<String> = log.lines().filter(|l| numbered(l, "textures: ", 0, " uploaded")).map(strip).collect();
    println!("frames: {}  textures: {}", frame.last().unwrap_or_default(), textures.join(" "));
    let faults = gpu_faults(start).len();
    println!("faults {faults}");
    Ok(u8::from(faults > 0))
}

/// Whether the line holds `before`, at least `least` digits, then `after`: grep's
/// "before[0-9]*after" with 0, "before[0-9]+after" with 1.
fn numbered(line: &str, before: &str, least: usize, after: &str) -> bool {
    line.match_indices(before).any(|(at, _)| {
        let rest = &line[at + before.len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        digits >= least && rest[digits..].starts_with(after)
    })
}

fn flash_hunt(args: &[String]) -> Result<u8> {
    let args = Args::parse(args, &["frames", "map", "bin"])?;
    args.only(&["magenta", "no-frames", "frames", "map", "no-shadow", "bin"])?;
    if !args.positional.is_empty() {
        return Err(USAGE.to_string());
    }
    let frames = if args.flag("no-frames") { 0 } else { args.number("frames", 40)? };
    let map = args.value("map").unwrap_or_else(|| "mp_afghan".into());
    if !games().is_empty() {
        return Err("a game is already running; close it first".into());
    }
    let bin = executable(&args, "build-mp/mw2").map_err(|e| {
        if args.value("bin").is_some() { e } else { "build it first: cargo xtask build --title mp".to_string() }
    })?;
    let stamp = Command::new("date").arg("+%Y%m%d-%H%M%S").output().map_err(|e| e.to_string())?;
    let out = PathBuf::from(format!("diagnosis/hunt/{}", String::from_utf8_lossy(&stamp.stdout).trim()));
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let full = out.join("full.log");
    fs::write(&full, "").map_err(|e| e.to_string())?;
    println!("log and pictures: {}", out.display());
    println!("Y on the pad (or F7) = I saw a flash; Y does not switch weapon in a hunt.");
    println!("F8 = fullscreen.   Close the window to finish.");
    if args.flag("magenta") {
        println!("empty textures are painted MAGENTA");
    }
    if frames == 0 {
        println!("no frames kept (--no-frames)");
    }
    if args.flag("no-shadow") {
        println!("no shadow of guest memory (--no-shadow)");
    }
    println!();
    let mut run = scoped("6G", &bin);
    run.args(["mw2/default_mp.pe", "mw2/game"])
        .env("MW2_NET_LINK", "1")
        .env("MW2_CONSOLE", format!("3:map {map}"))
        .env("MW2_LOG_TIME", "1")
        .env("MW2_FLASH_HUNT", "1")
        .env("MW2_FLASH_FRAMES", frames.to_string())
        .env("MW2_FLASH_DIR", &out)
        .env("MW2_LOG_FILE", &full)
        .envs(args.env.iter().cloned());
    if args.flag("magenta") {
        run.env("MW2_MARK_EMPTY", "1");
    }
    if args.flag("no-shadow") {
        run.env("MW2_NO_SHADOW", "1");
    }
    let mut child = run.spawn().map_err(|e| format!("{bin}: {e}"))?;
    // What a flash can be matched with, as it is written.
    let mut shown = fs::File::create(out.join("texture.log")).map_err(|e| e.to_string())?;
    let mut log = fs::File::open(&full).map_err(|e| e.to_string())?;
    // Bytes until a whole line is in: a read can end inside a character.
    let (mut at, mut partial) = (0u64, Vec::new());
    let status = loop {
        let ended = child.try_wait().ok().flatten();
        let mut chunk = Vec::new();
        if log.seek(SeekFrom::Start(at)).is_ok() && log.read_to_end(&mut chunk).is_ok() {
            at += chunk.len() as u64;
            partial.extend_from_slice(&chunk);
            while let Some(end) = partial.iter().position(|&b| b == b'\n') {
                let bytes: Vec<u8> = partial.drain(..=end).collect();
                let line = String::from_utf8_lossy(&bytes);
                if ["still empty at submit", "FLASH MARK", "[E]", "exiting"].iter().any(|p| line.contains(p)) {
                    print!("{line}");
                    let _ = shown.write_all(line.as_bytes());
                }
            }
            std::io::stdout().flush().ok();
        }
        if let Some(status) = ended {
            break code(status);
        }
        sleep(0.2);
    };
    // Frames are written off the render thread; give the last ones a moment.
    sleep(2.0);
    // cargo xtask report flash-hunt, kept in report.txt as well.
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let report = Command::new(me).args(["report", "flash-hunt"]).arg(&out).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&report.stdout);
    print!("{text}");
    fs::write(out.join("report.txt"), text.as_bytes()).map_err(|e| e.to_string())?;
    println!();
    println!("game exited with {status}; everything is in {}", out.display());
    Ok(0)
}

fn map_port_check(args: &[String]) -> Result<u8> {
    let (maps, stock, out, game) = match args {
        [maps, stock] => (maps, stock, "/tmp/map-port-check", None),
        [maps, stock, out] => (maps, stock, out.as_str(), None),
        [maps, stock, out, game] => (maps, stock, out.as_str(), Some(game)),
        _ => return Err(USAGE.to_string()),
    };
    for folder in [maps, stock] {
        if !Path::new(folder).is_dir() {
            return Err(format!("{folder}: not a folder\n\n{USAGE}"));
        }
    }
    let reference = format!("{stock}/{}", if game.is_some() { "reference-game" } else { "reference" });
    if let Some(parent) = Path::new(out).parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut same = true;
    for map in ["mp_toujane_v2", "mp_dome", "mp_box_hjacked", "mp_dust2"] {
        let log = format!("{out}-{map}.log");
        let file = fs::File::create(&log).map_err(|e| format!("{log}: {e}"))?;
        scoped("12G", "target/release/map-port")
            .args(["port", &format!("{maps}/{map}/{map}.ff"), &format!("{out}/{map}"), stock])
            .args(game)
            .stdout(file.try_clone().map_err(|e| e.to_string())?)
            .stderr(file)
            .status()
            .map_err(|e| format!("map-port: {e}"))?;
        println!("{}", read(&log).lines().last().unwrap_or(""));
        for name in [format!("{map}_load.ff"), format!("{map}.ff")] {
            let made = fs::read(format!("{out}/{map}/{name}")).ok();
            let alike = made.is_some() && made == fs::read(format!("{reference}/{map}/{name}")).ok();
            same &= alike;
            println!("  {name}: {}", if alike { "the same" } else { "DIFFERENT" });
        }
    }
    Ok(if same { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_between_words() {
        assert!(numbered("[I] textures: 812 held, 1024 MB held", "textures: ", 0, " held"));
        assert!(numbered("[I] textures:  held", "textures: ", 0, " held"));
        assert!(!numbered("[I] stutters: none", "stutters: ", 1, ""));
        assert!(numbered("[I] audio: 42 calls", "audio: ", 1, " call"));
    }

    #[test]
    fn switches_and_options() {
        let args: Vec<String> = ["a", "--limit", "5", "--keep", "MW2_FPS_LIMIT=0", "--goal=x y", "lower=1"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let parsed = Args::parse(&args, &["limit", "goal"]).unwrap();
        assert_eq!(parsed.positional, ["a", "lower=1"]);
        assert_eq!(parsed.env, [("MW2_FPS_LIMIT".to_string(), "0".to_string())]);
        assert_eq!(parsed.number("limit", 1).unwrap(), 5);
        assert_eq!(parsed.value("goal").as_deref(), Some("x y"));
        assert!(parsed.flag("keep"));
        assert!(parsed.only(&["limit", "goal"]).is_err());
    }

    #[test]
    fn the_tour_visits_every_spot_five_times() {
        let console = tour_console();
        assert_eq!(console.matches("setviewpos").count(), 80);
        assert!(console.contains(";262:setviewpos -3620 4500 350 103 10"));
    }
}
