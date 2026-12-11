// cargo xtask run replay-diff: two executables replay one capture of the GPU's input, and
// what they did must agree.
//
// Each side runs MW2_REPLAY_GPU=<capture> (src/runtime/gpu_replay.rs) with
// MW2_DETERMINISTIC=1, the command trace, frame hashes, the report and the shader dump,
// as a guarded run: memory-capped, the window shown, one copy at a time, the kernel log
// read for GPU faults afterwards. --env is set on both sides, --env-b on B alone (a
// forced path, a planted mistake's switch).
//
// Compared: every frame hash; the command traces up to their `shutdown` line exactly (the
// first difference with 20 lines either side), and the destroy lines after it as a
// multiset, since both sides destroy in hash-map order; the builtin_*.spv files; the
// report's counters; the "draws skipped" lines as a set, whose order breaks ties by a
// string literal's address. --frames a:b (a >= 1) limits the hashes to the images hashed
// as frames a to b-1 and the trace to the commands that drew them: the trace's frame k
// ends with the marker `frame n=k+1`, so they are its frames a-1 to b-2.

use crate::image::quoted;
use crate::pattern::Pattern;
use crate::report::Counter;
use crate::run::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const USAGE: &str = "  replay-diff <capture> <exe A> <exe B> [--env K=V]... [--env-b K=V]...
              [--frames a:b] [--seconds 300] [--keep DIR]
        one MW2_CAPTURE_GPU capture replayed by two executables, one after the other as
        guarded runs, and their frame hashes, command traces, built-in shaders and report
        counters compared (docs/rendering.md). Exit 0 only when all is identical and both
        replays finished with no divergence, wait timeout or unregistered handle; 1 when
        they differ; 2 on a run that could not be made; 97/98 as guarded (stop every run)
";

// The report's counters: a name, and the line's pattern whose groups are counts.
const COUNTERS: [(&str, &str); 14] = [
    ("draws", r"gpu: (\d+) draws \("),
    (
        "frames, recorded draws, resolves",
        r"renderer: (\d+) frames, (\d+) of (\d+) draws recorded, (\d+) resolves \((\d+) of depth\), (\d+) pipelines over (\d+) shaders",
    ),
    ("swap packets", r"gpu: (\d+) swap packets"),
    ("packets", r"gpu: (\d+) packets; (\d+) of (\d+) indirect buffers"),
    ("textures uploaded", r"textures: (\d+) uploaded \((\d+) KB\), (\d+) failed, (\d+) descriptors written"),
    ("arena: constants", r"constants\s+(\d+) KB copied,\s+(\d+) KB reused"),
    ("arena: vertex data", r"vertex data\s+(\d+) KB copied,\s+(\d+) KB reused"),
    ("arena: indices", r"indices\s+(\d+) KB copied,\s+(\d+) KB reused"),
    (
        "gathered draws and runs",
        r"renderer: (\d+) draws made, (\d+) of them in (\d+) runs made with one call each, (\d+) on their own",
    ),
    ("submissions and segments", r"renderer: (\d+) submissions, .* in (\d+) segments more: (\d+) at the (\d+) points"),
    ("resolve images made", r"renderer: (\d+) resolve destination images made"),
    ("image-pool copies", r"image pool: (\d+) blocks moved, (\d+) MB; (\d+) copied at their own draw, (\d+) at the"),
    ("arena progress", r"gpu: arena progress: (\d+) reports applied, (\d+) stale"),
    ("waits", r"gpu: (\d+) WAIT_REG_MEM packets, (\d+) found unsatisfied"),
];

// A list of tuples of texts, as Python prints one.
fn python_list(rows: &[Vec<String>]) -> String {
    let tuple = |row: &Vec<String>| {
        let items: Vec<String> = row.iter().map(|s| quoted(s)).collect();
        if items.len() == 1 { format!("({},)", items[0]) } else { format!("({})", items.join(", ")) }
    };
    format!("[{}]", rows.iter().map(tuple).collect::<Vec<_>>().join(", "))
}

fn python_strings(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|s| quoted(s)).collect::<Vec<_>>().join(", "))
}

struct Side {
    log: Vec<String>,
    trace: PathBuf,
    dump: PathBuf,
    code: i32,
}

// One replay: its log, trace and shader dump in `out`.
fn run_side(
    name: &str,
    capture: &str,
    exe: &str,
    env: &[(String, String)],
    frames: Option<(u64, u64)>,
    seconds: u64,
    out: &Path,
) -> Result<Side> {
    let log = out.join(format!("{name}.log"));
    let trace = out.join(format!("{name}.trace"));
    let dump = out.join(format!("{name}-shaders"));
    // Nothing of an earlier run in a --keep folder may stand in for this one's.
    for stale in [&log, &trace] {
        fs::remove_file(stale).ok();
    }
    fs::remove_dir_all(&dump).ok();
    fs::create_dir_all(&dump).map_err(|e| format!("{}: {e}", dump.display()))?;
    let trace_switch = match frames {
        None => trace.display().to_string(),
        Some((a, b)) => format!("{}:{}:{}", trace.display(), a - 1, b - a),
    };
    let mut settings: Vec<(String, String)> = [
        ("MW2_REPLAY_GPU", capture.to_string()),
        ("MW2_DETERMINISTIC", "1".into()),
        ("MW2_TRACE_COMMANDS", trace_switch),
        ("MW2_HASH_FRAMES", "1".into()),
        ("MW2_REPORT", "1".into()),
        ("MW2_DUMP_SHADERS", dump.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    for (k, v) in env {
        match settings.iter_mut().find(|(key, _)| key == k) {
            Some(slot) => slot.1 = v.clone(),
            None => settings.push((k.clone(), v.clone())),
        }
    }
    println!("replay-diff: {name}: {exe}");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let status = Command::new(me)
        .args(["run", "guarded", &seconds.to_string()])
        .arg(&log)
        .arg("env")
        .args(settings.iter().map(|(k, v)| format!("{k}={v}")))
        .arg(exe)
        .status()
        .map_err(|e| e.to_string())?;
    let code = status.code().unwrap_or(-1);
    if code == 97 || code == 98 {
        println!("replay-diff: the guarded run exited {code}: a GPU fault; stop every run");
        std::process::exit(code);
    }
    if !log.exists() || !trace.exists() {
        println!("replay-diff: {name} made no {} (exit {code})", if log.exists() { "trace" } else { "log" });
        std::process::exit(2);
    }
    let text = String::from_utf8_lossy(&fs::read(&log).map_err(|e| e.to_string())?).into_owned();
    Ok(Side { log: text.lines().map(String::from).collect(), trace, dump, code })
}

struct Report {
    found: Vec<Vec<Vec<String>>>,
    skipped: BTreeSet<(String, String)>,
    hashes: BTreeMap<u64, String>,
    // divergences, timeouts, finished.
    replay: Vec<(u64, u64, bool)>,
    trace: Vec<(u64, u64, u64)>,
}

fn report(lines: &[String]) -> Result<Report> {
    let pattern = |p: &str| Pattern::new(p);
    let all = |p: &Pattern| -> Vec<Vec<String>> {
        lines
            .iter()
            .filter_map(|l| p.search(l))
            .map(|m| (0..m.groups.len()).map(|i| m.group(i).to_string()).collect())
            .collect()
    };
    let mut found = Vec::new();
    for (_, p) in COUNTERS {
        found.push(all(&pattern(p)?));
    }
    let number = |s: &str| s.parse::<u64>().unwrap_or(0);
    let skipped = all(&pattern(r"renderer:\s+(\d+) draws skipped: (.*)$")?)
        .into_iter()
        .map(|g| (g[1].clone(), g[0].clone()))
        .collect();
    let hashes = all(&pattern(r"renderer: frame (\d+) hash ([0-9a-f]+)")?)
        .into_iter()
        .map(|g| (number(&g[0]), g[1].clone()))
        .collect();
    let counts = pattern(r"replay: \d+ batches, .*$")?;
    let last_counts = lines.iter().filter_map(|l| counts.search(l).map(|m| l[m.start..m.end].to_string())).next_back();
    let finished = last_counts.is_some_and(|c| !c.ends_with("the replay did not finish"));
    let replay = all(&pattern(r"replay: (\d+) divergences, (\d+) wait timeouts")?)
        .into_iter()
        .map(|g| (number(&g[0]), number(&g[1]), finished))
        .collect();
    let trace = all(&pattern(r"renderer: command trace .*: (\d+) lines of (\d+), (\d+) unregistered handles")?)
        .into_iter()
        .map(|g| (number(&g[0]), number(&g[1]), number(&g[2])))
        .collect();
    Ok(Report { found, skipped, hashes, replay, trace })
}

// The trace to its shutdown line, and the lines after it, less their first word, counted.
fn split_trace(path: &Path) -> Result<(Vec<String>, Counter<String>)> {
    let text = String::from_utf8_lossy(&fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?).into_owned();
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let mut after = Counter::new();
    for (i, line) in lines.iter().enumerate() {
        if line.split(' ').nth(1) == Some("shutdown") {
            for l in &lines[i + 1..] {
                after.add(l.split_once(' ').map_or(l.as_str(), |(_, rest)| rest).to_string(), 1);
            }
            return Ok((lines[..=i].to_vec(), after));
        }
    }
    Ok((lines, after))
}

// What one multiset has more of than the other, in the first's order.
fn minus(a: &Counter<String>, b: &Counter<String>) -> Vec<(String, u64)> {
    a.0.iter().filter(|&(k, n)| *n > b.get(k)).map(|(k, n)| (k.clone(), n - b.get(k))).collect()
}

fn builtins(dump: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dump)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| f.starts_with("builtin_") && f.ends_with(".spv"))
        .collect();
    out.sort();
    out
}

pub fn replay_diff(args: &[String]) -> Result<u8> {
    let (mut positional, mut env_a, mut env_b) = (Vec::new(), Vec::new(), Vec::new());
    let (mut frames, mut seconds, mut keep) = (None, 300u64, None);
    let mut args = args.iter();
    let pair = |item: &str| {
        item.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).ok_or(format!("{item} is not K=V"))
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--env" => env_a.push(pair(&value()?)?),
            "--env-b" => env_b.push(pair(&value()?)?),
            "--frames" => {
                let v = value()?;
                let (a, b) = v.split_once(':').ok_or("--frames a:b")?;
                let (a, b) =
                    (a.parse::<u64>().map_err(|_| "--frames a:b")?, b.parse::<u64>().map_err(|_| "--frames a:b")?);
                if a < 1 || b <= a {
                    return Err("--frames a:b needs 1 <= a < b: frame hashes count from 1".into());
                }
                frames = Some((a, b));
            }
            "--seconds" => seconds = value()?.parse().map_err(|_| "--seconds: a number")?,
            "--keep" => keep = Some(value()?),
            _ if arg.starts_with("--") => return Err(format!("{arg}: no such option\n\n{USAGE}")),
            _ => positional.push(arg.clone()),
        }
    }
    let [capture, a, b] = &positional[..] else { return Err(USAGE.into()) };
    let absolute = |p: &str| std::path::absolute(p).map(|p| p.display().to_string()).map_err(|e| format!("{p}: {e}"));
    let out = match keep {
        Some(k) => PathBuf::from(k),
        None => std::env::temp_dir().join(format!("replay-diff-{}-{}", crate::run::epoch(), std::process::id())),
    };
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let capture = absolute(capture)?;
    let mut both_b = env_a.clone();
    for (k, v) in env_b {
        match both_b.iter_mut().find(|(key, _)| *key == k) {
            Some(slot) => slot.1 = v,
            None => both_b.push((k, v)),
        }
    }
    let side_a = run_side("A", &capture, &absolute(a)?, &env_a, frames, seconds, &out)?;
    let side_b = run_side("B", &capture, &absolute(b)?, &both_b, frames, seconds, &out)?;

    let mut same = true;
    let mut differ = |text: String| {
        same = false;
        println!("DIFFERENT: {text}");
    };
    for (name, side) in [("A", &side_a), ("B", &side_b)] {
        if side.code != 0 {
            differ(format!("{name} exited {}", side.code));
        }
    }
    let (report_a, report_b) = (report(&side_a.log)?, report(&side_b.log)?);

    // The instrument's own verdict, side by side.
    for (name, r) in [("A", &report_a), ("B", &report_b)] {
        match r.replay.last() {
            None => differ(format!("{name} printed no replay line: the replay did not reach its reports")),
            Some(&(divergences, timeouts, finished)) => {
                println!(
                    "{name}: {divergences} divergences, {timeouts} wait timeouts{}",
                    if finished { "" } else { ", not finished" }
                );
                if divergences != 0 || timeouts != 0 {
                    differ(format!("{name}: {divergences} replay divergences, {timeouts} wait timeouts"));
                }
                if !finished {
                    differ(format!("{name}: the replay did not finish"));
                }
            }
        }
        match r.trace.last() {
            None => differ(format!("{name} printed no command trace line")),
            Some(&(written, total, unregistered)) => {
                println!("{name}: trace {written} lines of {total}, {unregistered} unregistered handles");
                if unregistered != 0 {
                    differ(format!("{name}: {unregistered} unregistered handles"));
                }
            }
        }
    }

    // Frame hashes.
    let within = |h: &BTreeMap<u64, String>| -> BTreeMap<u64, String> {
        h.iter()
            .filter(|(k, _)| frames.is_none_or(|(a, b)| a <= **k && **k < b))
            .map(|(k, v)| (*k, v.clone()))
            .collect()
    };
    let (hashes_a, hashes_b) = (within(&report_a.hashes), within(&report_b.hashes));
    println!("frame hashes: A {}, B {}", hashes_a.len(), hashes_b.len());
    if hashes_a.is_empty() {
        differ("A hashed no frame".into());
    }
    if hashes_a != hashes_b {
        let all: BTreeSet<u64> = hashes_a.keys().chain(hashes_b.keys()).copied().collect();
        let bad: Vec<u64> = all.iter().copied().filter(|f| hashes_a.get(f) != hashes_b.get(f)).collect();
        let shown = |h: &BTreeMap<u64, String>| h.get(&bad[0]).cloned().unwrap_or("None".into());
        differ(format!(
            "frame hashes: {} of {} differ, the first at frame {} (A {}, B {})",
            bad.len(),
            all.len(),
            bad[0],
            shown(&hashes_a),
            shown(&hashes_b)
        ));
    }

    // The traces.
    let (before_a, after_a) = split_trace(&side_a.trace)?;
    let (before_b, after_b) = split_trace(&side_b.trace)?;
    println!(
        "traces: A {} lines to shutdown and {} after, B {} and {}",
        before_a.len(),
        after_a.total(),
        before_b.len(),
        after_b.total()
    );
    if before_a != before_b {
        let first =
            before_a.iter().zip(&before_b).position(|(x, y)| x != y).unwrap_or(before_a.len().min(before_b.len()));
        differ(format!("the traces part at line {}", first + 1));
        let (lo, hi) = (first.saturating_sub(20), first + 21);
        for (name, lines) in [("A", &before_a), ("B", &before_b)] {
            println!("---- {name}, lines {} to {}", lo + 1, hi.min(lines.len()));
            for (i, line) in lines.iter().enumerate().take(hi).skip(lo) {
                println!("{} {line}", if i == first { ">>" } else { "  " });
            }
        }
    }
    let (only_a, only_b) = (minus(&after_a, &after_b), minus(&after_b, &after_a));
    if !only_a.is_empty() || !only_b.is_empty() {
        let sum = |v: &[(String, u64)]| v.iter().map(|(_, n)| n).sum::<u64>();
        differ(format!("the destroys after shutdown: {} lines only A has, {} only B has", sum(&only_a), sum(&only_b)));
        for (line, n) in only_a.iter().take(5) {
            println!("  A only ({n}): {line}");
        }
        for (line, n) in only_b.iter().take(5) {
            println!("  B only ({n}): {line}");
        }
    }

    // The built-in shaders.
    let (spv_a, spv_b) = (builtins(&side_a.dump), builtins(&side_b.dump));
    println!("built-in shaders: A {}, B {}", spv_a.len(), spv_b.len());
    if spv_a != spv_b {
        differ(format!("built-in shaders: A has {}, B {}", python_strings(&spv_a), python_strings(&spv_b)));
    }
    for f in spv_a.iter().filter(|f| spv_b.contains(f)) {
        if fs::read(side_a.dump.join(f)).ok() != fs::read(side_b.dump.join(f)).ok() {
            differ(format!("built-in shader {f} differs"));
        }
    }

    // The report.
    for (i, (label, _)) in COUNTERS.iter().enumerate() {
        if report_a.found[i] != report_b.found[i] {
            differ(format!(
                "report, {label}: A {}, B {}",
                python_list(&report_a.found[i]),
                python_list(&report_b.found[i])
            ));
        } else if report_a.found[i].is_empty() {
            println!("report, {label}: on neither side");
        }
    }
    if report_a.skipped != report_b.skipped {
        let rows = |x: &BTreeSet<(String, String)>, y: &BTreeSet<(String, String)>| {
            python_list(&x.difference(y).map(|(r, n)| vec![r.clone(), n.clone()]).collect::<Vec<_>>())
        };
        differ(format!(
            "draws skipped: A {}, B {}",
            rows(&report_a.skipped, &report_b.skipped),
            rows(&report_b.skipped, &report_a.skipped)
        ));
    }
    println!(
        "replay-diff: {} (logs, traces and dumps in {})",
        if same { "IDENTICAL" } else { "DIFFERENT" },
        out.display()
    );
    Ok(if same { 0 } else { 1 })
}
