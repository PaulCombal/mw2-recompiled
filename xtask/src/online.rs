// cargo xtask run's scenarios of several copies on this machine: the dev relay, Find Game
// on it, a private match over the lan service, and two Steam accounts.
//
// Each copy runs in a folder of its own, diagnosis/online/a, b or c, its log beside it
// (a.log ...), never in the repository's root: a copy started there under a test name
// takes the installation's lan identity and saves. A scenario stops its own copies alone,
// the games whose folder is one of these, never another's.

use crate::run::{Args, Result, epoch, games, read, scoped, sleep, switches, terminate, windows_path};
use std::fs;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const USAGE: &str = "
  relay up|down [--args \"<options>\"]
        relay/'s image run as the dev relay on UDP 3174, its status on 127.0.0.1:3175,
        its log in diagnosis/online/relay_log/relay.log (Docker from the snap shows none)
  relay-find [--limit 60] [--run N] [--goal TEXT] [--errors-ok TEXT] [--three]
             [--migrate SECONDS] [--migrate-command hostmigration_start] [--slow]
             [--b-after 3] [--playlist 0] [--a CMDS] [--b CMDS] [--c CMDS]
             [--a-env \"VAR=v ...\"] [--b-env ...] [--c-env ...] [--b-wine EXE] [--keep]
        copies through PLAY ONLINE and Find Game on the dev relay: a, b --b-after s later,
        and with --three c at 14 s. Stops at a Com_Error (but one holding --errors-ok),
        once --goal shows in a log (a session joined), or after --limit s; each copy runs
        --run s (limit + 10). --migrate: every copy runs the migration command near that
        second and the test runs to --limit, errors allowed. --slow keeps the lobby's own
        timers; --a/--b/--c more console commands; --b-wine runs b's EXE under Wine;
        --keep leaves the copies running
  lan-private [--limit 60] [--t1 10] [--t2 16] [--nth 2] [--join-at 12] [--goal TEXT]
              [--goal-in a|b] [--no-stop] [--a CMDS] [--b CMDS] [--b-console CMDS]
              [--a-env ...] [--b-env ...] [--b-wine EXE] [--memory 5G]
        an Xbox LIVE private match over the lan service: a opens the LIVE menu at --t1
        and a private match at --t2; once joinable, b starts and types a's --nth
        xpartyjoin line at --join-at. Stops at a Com_Error (not with --no-stop), once a's
        session has two members or --goal shows, or after --limit s
  steam-two [--mode private|find|invited|party|systemlink|bare] [--limit 45]
            [--join-at 12] [--b-find-at 8] [--playlist 0] [--a CMDS] [--b CMDS]
            [--a-env ...] [--b-env ...] [--memory-floor 1200]
        two copies on two Steam accounts (docs/multiplayer.md): a on the snap's Steam, b
        on the Flatpak's, started with its override. In private, party and invited, b
        follows steam://joinlobby at --join-at s as a friend accepting an invitation;
        systemlink goes through the title's menus, b refreshing with X and taking the
        game with A. Both stop if free memory falls under --memory-floor MB
  fake-host <relay host:port> <seconds>
        one fake copy listing a session that fits the title's search, then answering
        nothing: a host that died without the relay knowing yet
";

pub fn main(scenario: &str, args: &[String]) -> Option<Result<u8>> {
    let result = match scenario {
        "relay" => relay(args),
        "relay-find" => relay_find(args),
        "lan-private" => lan_private(args),
        "steam-two" => steam_two(args),
        "fake-host" => fake_host(args),
        _ => return None,
    };
    // A scenario that stopped on an error leaves none of its copies running.
    if result.is_err() && matches!(scenario, "relay-find" | "lan-private" | "steam-two") {
        stop_mine();
    }
    Some(result)
}

// The Xbox LIVE menu, Find Game and a private match, as the menus' own action scripts.
const ONLINE: &str = "nosplitscreen;xrequirelivesignin;set systemlink 0;set splitscreen 0;set onlinegame 1;exec default_xboxlive.cfg;party_maxplayers 9;xblive_privatematch 0;xblive_rankedmatch 0;xstartprivateparty;set ui_mptype 0;openmenu menu_xboxlive";
const PRIVATE: &str = "exec default_xboxlive.cfg;xblive_rankedmatch 0;xblive_privatematch 1;xstartprivatematch;openmenu menu_xboxlive_privatelobby";
const SYSTEM_LINK: &str = "nosplitscreen;set systemlink 1;set splitscreen 0;xblive_rankedmatch 0;xblive_privatematch 0;set onlinegame 0;exec default_systemlink.cfg;set ui_mptype 1;openmenu menu_systemlink;xrequiresignin";
// Short lobby timers.
const FAST: &str = "set party_minLobbyTime 3;set party_gameStartTimerLength 3;set party_pregameStartTimerLength 3;set party_vetoDelayTime 0;set g_inactivity 0";
const JOINED: &str = "Session Join completed on session gameSession";

fn find(playlist: &str) -> String {
    format!("xblive_privatematch 0;set playlist {playlist};xstartlobby;updategamerprofile;openmenu menu_xboxlive_lobby")
}

/// MW2_CONSOLE's form: every command at that second.
fn at(second: u64, commands: &str) -> String {
    commands.split(';').map(|c| format!("{second}:{c}")).collect::<Vec<_>>().join(";")
}

fn join(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(";")
}

fn folder() -> PathBuf {
    crate::root().join("diagnosis/online")
}

/// One copy, in its folder, logging to <who>.log.
struct Copy<'a> {
    who: &'a str,
    seconds: u64,
    console: String,
    env: Vec<(String, String)>,
    memory: &'a str,
    wine: Option<String>,
}

impl Copy<'_> {
    fn start(&self, bin: &str) -> Result<Child> {
        let root = crate::root();
        let place = folder().join(self.who);
        fs::create_dir_all(&place).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(folder().join(format!("{}.log", self.who)));
        let mut run = match &self.wine {
            Some(exe) => {
                let mut run = scoped(self.memory, "wine");
                run.arg(exe)
                    .arg(windows_path(&root.join("mw2/default_mp.pe")))
                    .arg(windows_path(&root.join("mw2/game")))
                    .env("WINEDEBUG", "-all");
                run
            }
            None => {
                let mut run = scoped(self.memory, bin);
                run.arg(root.join("mw2/default_mp.pe")).arg(root.join("mw2/game"));
                run
            }
        };
        run.current_dir(&place)
            .env("MW2_WATCHDOG", "0")
            .env("MW2_ENGINE_LOG", "1")
            .env("MW2_WINDOW", "1")
            .env("MW2_LOG_TIME", "1")
            .env("MW2_LOG_FILE", folder().join(format!("{}.log", self.who)))
            .env("MW2_RUN_SECONDS", self.seconds.to_string())
            .env("MW2_CONSOLE", &self.console)
            .envs(self.env.iter().cloned())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        run.spawn().map_err(|e| format!("{}: {e}", self.who))
    }
}

/// This scenario's copies: games whose folder is one of the copies'.
fn mine() -> Vec<u32> {
    let place = folder();
    games()
        .into_iter()
        .filter(|pid| {
            fs::read_link(format!("/proc/{pid}/cwd"))
                .is_ok_and(|cwd| ["a", "b", "c"].iter().any(|who| cwd == place.join(who)))
        })
        .collect()
}

fn stop_mine() {
    mine().into_iter().for_each(terminate);
    sleep(2.0);
    let left = mine();
    if !left.is_empty() {
        println!("still running: {left:?}");
    }
}

fn log(who: &str) -> String {
    read(folder().join(format!("{who}.log")))
}

/// The first lines of the logs holding `text`, as "<log>:<line>".
fn lines_with(text: &str, logs: &[&str], most: usize) -> String {
    let mut found = Vec::new();
    for who in logs {
        for line in log(who).lines().filter(|l| l.contains(text)) {
            found.push(format!("{who}.log:{}", line.chars().take(180).collect::<String>()));
        }
    }
    found.into_iter().take(most).collect::<Vec<_>>().join(" | ")
}

// Absolute: each copy starts in its own folder, where a relative path would name nothing.
fn bin(args: &Args) -> Result<String> {
    let bin = args.value("bin").unwrap_or_else(|| crate::root().join("build-mp/mw2").display().to_string());
    if std::path::Path::new(&bin).exists() {
        std::path::absolute(&bin).map(|p| p.display().to_string()).map_err(|e| format!("{bin}: {e}"))
    } else {
        Err(format!("{bin} is not there: build it, or name another with --bin"))
    }
}

fn env_of(args: &Args, name: &str) -> Result<Vec<(String, String)>> {
    args.value(name).map_or(Ok(Vec::new()), |text| switches(&text))
}

fn wine_exe(args: &Args) -> Result<Option<String>> {
    args.value("b-wine")
        .map(|exe| fs::canonicalize(&exe).map(|p| p.display().to_string()).map_err(|e| format!("{exe}: {e}")))
        .transpose()
}

fn relay(args: &[String]) -> Result<u8> {
    let args = Args::parse(args, &["args"])?;
    args.only(&["args"])?;
    let up = match args.positional.first().map(String::as_str) {
        Some("up") => true,
        Some("down") => false,
        _ => return Err(USAGE.into()),
    };
    let _ =
        Command::new("docker").args(["rm", "-f", "mw2-relay-dev"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !up {
        return Ok(0);
    }
    let built =
        Command::new("docker").args(["build", "-q", "-t", "mw2-relay:dev"]).arg(crate::root().join("relay")).status();
    if !built.is_ok_and(|s| s.success()) {
        return Err("docker build failed".into());
    }
    let logs = folder().join("relay_log");
    fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
    let _ = Command::new("chmod").arg("777").arg(&logs).status();
    let _ = fs::remove_file(logs.join("relay.log"));
    let mut run = Command::new("docker");
    run.args(["run", "-d", "--name", "mw2-relay-dev", "-p", "3174:3074/udp", "-p", "127.0.0.1:3175:3075/tcp", "-v"])
        .arg(format!("{}:/log", logs.display()))
        .args([
            "mw2-relay:dev",
            "--playlists",
            "/playlists.info",
            "--log-file",
            "/log/relay.log",
            "--status-port",
            "3075",
            "--max",
            "64",
        ])
        .args(args.value("args").unwrap_or_default().split_whitespace())
        .stdout(Stdio::null());
    if !run.status().is_ok_and(|s| s.success()) {
        return Err("docker run failed".into());
    }
    for _ in 0..8 {
        if fs::metadata(logs.join("relay.log")).is_ok_and(|m| m.len() > 0) {
            break;
        }
        sleep(0.5);
    }
    print!("{}", read(logs.join("relay.log")));
    Ok(0)
}

fn relay_find(args: &[String]) -> Result<u8> {
    let valued = [
        "limit",
        "run",
        "goal",
        "errors-ok",
        "migrate",
        "migrate-command",
        "b-after",
        "playlist",
        "a",
        "b",
        "c",
        "a-env",
        "b-env",
        "c-env",
        "b-wine",
        "bin",
    ];
    let args = Args::parse(args, &valued)?;
    args.only(&[&valued[..], &["three", "slow", "keep"]].concat())?;
    let bin = bin(&args)?;
    let limit = args.number("limit", 60)?;
    let mut run = args.number("run", limit + 10)?;
    let mut goal = args.value("goal").unwrap_or_else(|| JOINED.into());
    let mut errors_ok = args.value("errors-ok");
    let mut three = args.flag("three");
    let fast = if args.flag("slow") { String::new() } else { at(2, FAST) };
    let (mut a_extra, mut b_extra, mut c_extra) =
        (args.value("a").unwrap_or_default(), args.value("b").unwrap_or_default(), args.value("c").unwrap_or_default());
    if let Some(second) = args.value("migrate") {
        let second: u64 = second.parse().map_err(|_| format!("--migrate: {second} is not a number"))?;
        let command = args.value("migrate-command").unwrap_or_else(|| "hostmigration_start".into());
        // Every copy: the lobby may have changed host by then.
        a_extra = join(&[&format!("{second}:{command}"), &a_extra]);
        b_extra = join(&[&format!("{}:{command}", second.saturating_sub(3)), &b_extra]);
        c_extra = join(&[&format!("{}:{command}", second.saturating_sub(14)), &c_extra]);
        goal = String::new();
        errors_ok = Some(String::new());
        run = limit + 40;
        three = true;
    }
    let playlist = args.value("playlist").unwrap_or_else(|| "0".into());
    let script = |extra: &str| join(&[&at(3, ONLINE), &at(4, &find(&playlist)), &fast, extra]);
    let server = |name: &str, more: Vec<(String, String)>| {
        let mut env = vec![
            ("MW2_NETWORK".to_string(), "server".to_string()),
            ("MW2_SERVER".to_string(), "127.0.0.1:3174".to_string()),
            ("MW2_NAME".to_string(), name.to_string()),
        ];
        env.extend(more);
        env
    };
    let _a = Copy {
        who: "a",
        seconds: run,
        console: script(&a_extra),
        env: server("mma", env_of(&args, "a-env")?),
        memory: "5G",
        wine: None,
    }
    .start(&bin)?;
    sleep(args.number("b-after", 3)? as f64);
    let _b = Copy {
        who: "b",
        seconds: run,
        console: script(&b_extra),
        env: server("mmb", env_of(&args, "b-env")?),
        memory: "5G",
        wine: wine_exe(&args)?,
    }
    .start(&bin)?;
    let c = Copy {
        who: "c",
        seconds: run,
        console: script(&c_extra),
        env: server("mmc", env_of(&args, "c-env")?),
        memory: "5G",
        wine: None,
    };
    let _ = fs::remove_file(folder().join("c.log"));
    let begun = Instant::now();
    let mut c_started = !three;
    for i in 1..=limit {
        sleep(1.0);
        if !c_started && begun.elapsed() >= Duration::from_secs(11) {
            c.start(&bin)?;
            c_started = true;
        }
        let logs = ["a", "b", "c"];
        let bad = logs.iter().any(|who| {
            log(who).lines().any(|l| l.contains("Com_Error") && !errors_ok.as_deref().is_some_and(|ok| l.contains(ok)))
        });
        if bad {
            println!("error after {i} s: {}", lines_with("Com_Error", &logs, 3));
            break;
        }
        if !goal.is_empty() && logs.iter().any(|who| log(who).contains(goal.as_str())) {
            println!("goal after {i} s: {}", lines_with(&goal, &logs, 2));
            break;
        }
    }
    if !args.flag("keep") {
        stop_mine();
    }
    Ok(0)
}

/// The `nth` (from 1) xpartyjoin line a host's log offers its friends.
fn join_line(text: &str, nth: usize) -> Option<String> {
    let mut found = text.match_indices("joins with \"xpartyjoin ").filter_map(|(at, _)| {
        let rest = &text[at + "joins with \"".len()..];
        rest.find('"').map(|end| rest[..end].to_string())
    });
    found.nth(nth.saturating_sub(1))
}

fn lan_private(args: &[String]) -> Result<u8> {
    let valued =
        ["limit", "t1", "t2", "nth", "join-at", "goal", "goal-in", "a", "b", "b-console", "a-env", "b-env", "b-wine", "memory", "bin"];
    let args = Args::parse(args, &valued)?;
    args.only(&[&valued[..], &["no-stop"]].concat())?;
    let bin = bin(&args)?;
    let limit = args.number("limit", 60)?;
    let console = join(&[
        &at(args.number("t1", 10)?, ONLINE),
        &at(args.number("t2", 16)?, PRIVATE),
        &args.value("a").unwrap_or_default(),
    ]);
    let trace = vec![
        ("MW2_NETWORK".to_string(), "lan".to_string()),
        ("MW2_TRACE_ONLINE".to_string(), "1".to_string()),
    ];
    let named = |name: &str, mut env: Vec<(String, String)>| {
        env.insert(0, ("MW2_NAME".to_string(), name.to_string()));
        env
    };
    // Each copy's cap: what the machine has free for two.
    let memory = args.value("memory").unwrap_or_else(|| "5G".into());
    let mut a_env = named("hosta", trace.clone());
    a_env.extend(env_of(&args, "a-env")?);
    let _a = Copy { who: "a", seconds: limit + 30, console, env: a_env, memory: &memory, wine: None }.start(&bin)?;
    let _ = fs::remove_file(folder().join("b.log"));
    let nth = args.number("nth", 2)? as usize;
    let mut line = None;
    for _ in 0..40 {
        sleep(1.0);
        let text = log("a");
        line = join_line(&text, nth);
        if line.is_some() || text.contains("Com_Error") {
            break;
        }
    }
    if let Some(line) = &line {
        println!("b will run: {line}");
        let console =
            args.value("b-console").unwrap_or_else(|| format!("{}:{line}", args.number("join-at", 12).unwrap_or(12)));
        let console = join(&[&console, &args.value("b").unwrap_or_default()]);
        let mut env = named("joinb", trace);
        env.extend(env_of(&args, "b-env")?);
        let _b = Copy { who: "b", seconds: limit, console, env, memory: &memory, wine: wine_exe(&args)? }.start(&bin)?;
        let goal = args.value("goal");
        let goal_in: Vec<&str> = match args.value("goal-in").as_deref() {
            Some("a") => vec!["a"],
            Some("b") => vec!["b"],
            _ => vec!["a", "b"],
        };
        for i in 1..=limit {
            sleep(1.0);
            if !args.flag("no-stop") && (log("a").contains("Com_Error") || log("b").contains("Com_Error")) {
                println!("error: {}", lines_with("Com_Error", &["a", "b"], 3));
                break;
            }
            match &goal {
                Some(goal) if goal_in.iter().any(|who| log(who).contains(goal.as_str())) => {
                    println!("goal after {i} s: {}", lines_with(goal, &["a", "b"], 2));
                    break;
                }
                None if log("a").matches(JOINED).count() >= 2 => {
                    println!("joined after {i} s");
                    break;
                }
                _ => {}
            }
        }
    } else {
        println!("b does not start: the lobby of a never became joinable");
    }
    stop_mine();
    Ok(0)
}

/// The hexadecimal number after `before`.
fn hex_after(text: &str, before: &str) -> Option<u64> {
    let rest = &text[text.find(before)? + before.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
    u64::from_str_radix(&digits, 16).ok()
}

fn steam_two(args: &[String]) -> Result<u8> {
    let valued =
        ["mode", "limit", "join-at", "b-find-at", "playlist", "a", "b", "a-env", "b-env", "memory-floor", "bin"];
    let args = Args::parse(args, &valued)?;
    args.only(&valued)?;
    let bin = bin(&args)?;
    let home = std::env::var("HOME").map_err(|_| "no HOME".to_string())?;
    let snap = format!("{home}/snap/steam/common/.local/share/Steam");
    let flatpak = format!("{home}/.var/app/com.valvesoftware.Steam/.local/share/Steam");
    let port = "127.0.0.1:57344";
    let limit = args.number("limit", 45)?;
    let mode = args.value("mode").unwrap_or_else(|| "private".into());
    let playlist = args.value("playlist").unwrap_or_else(|| "0".into());
    let fast = at(2, FAST);
    let online = join(&[&fast, &at(3, ONLINE)]);
    let mut b_env = env_of(&args, "b-env")?;
    let (a, b) = match mode.as_str() {
        "bare" => (fast.clone(), fast.clone()),
        "systemlink" => {
            b_env.push(("MW2_INPUT_SCRIPT".into(), "18:x:0.5,28:x:0.5,38:x:0.5,46:x:0.5,52:a,54:a".into()));
            (
                join(&[&fast, &at(3, SYSTEM_LINK), "5:map mp_afghan"]),
                join(&[&fast, &at(3, SYSTEM_LINK), "6:openmenu menu_systemlink_join"]),
            )
        }
        "private" => (join(&[&online, &at(5, PRIVATE)]), online.clone()),
        "find" => (
            join(&[&online, &at(5, &find(&playlist))]),
            join(&[&online, &at(args.number("b-find-at", 8)?, &find(&playlist))]),
        ),
        // b is invited into a's Find Game lobby, and searches for nothing.
        "invited" => (join(&[&online, &at(5, &find(&playlist))]), online.clone()),
        "party" => (online.clone(), online.clone()),
        _ => return Err(USAGE.into()),
    };
    let (a, b) = (join(&[&a, &args.value("a").unwrap_or_default()]), join(&[&b, &args.value("b").unwrap_or_default()]));
    let mut a_env = vec![("MW2_NETWORK".to_string(), "steam".to_string()), ("MW2_STEAM_ROOT".to_string(), snap)];
    a_env.extend(env_of(&args, "a-env")?);
    let mut b_all = vec![
        ("MW2_NETWORK".to_string(), "steam".to_string()),
        ("MW2_STEAM_ROOT".to_string(), flatpak),
        ("steam_master_ipc_name_override".to_string(), port.to_string()),
    ];
    b_all.extend(b_env);
    // Two copies and two Steams barely fit: stop both before the machine swaps.
    let floor = args.number("memory-floor", 1200)?;
    let watch = std::thread::spawn(move || {
        let begun = Instant::now();
        while !mine().is_empty() || begun.elapsed() < Duration::from_secs(8) {
            let available = read("/proc/meminfo")
                .lines()
                .find(|l| l.starts_with("MemAvailable:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
                .map_or(u64::MAX, |kb| kb / 1024);
            if available < floor {
                println!("memory short at {} s: stopping", begun.elapsed().as_secs());
                stop_mine();
                break;
            }
            sleep(1.0);
        }
    });
    let mut a_copy = Copy { who: "a", seconds: limit, console: a, env: a_env, memory: "3G", wine: None }.start(&bin)?;
    let mut b_copy = Copy { who: "b", seconds: limit, console: b, env: b_all, memory: "3G", wine: None }.start(&bin)?;
    if matches!(mode.as_str(), "private" | "party" | "invited") {
        let join_at = args.number("join-at", 12)?;
        sleep(join_at as f64);
        let text = log("a");
        let lobby = text.rfind("in lobby ").and_then(|at| hex_after(&text[at..], "in lobby "));
        let owner = text.find("steam as \"").and_then(|at| {
            let rest = &text[at + 10..];
            hex_after(rest, "\" (")
        });
        match (lobby, owner) {
            (Some(lobby), Some(owner)) => {
                let url = format!("steam://joinlobby/480/{lobby}/{owner}");
                println!("b goes to {url}");
                let _ = Command::new("flatpak")
                    .args([
                        "run",
                        &format!("--env=steam_master_ipc_name_override={port}"),
                        "com.valvesoftware.Steam",
                        &url,
                    ])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
            _ => println!("a logged no lobby by {join_at} s"),
        }
    }
    let _ = a_copy.wait();
    let _ = b_copy.wait();
    let _ = watch.join();
    let left = mine();
    if !left.is_empty() {
        println!("still running: {left:?}");
    }
    Ok(0)
}

const MAGIC: u32 = 0x4D57_3252;

fn fake_host(args: &[String]) -> Result<u8> {
    let [relay, seconds] = args else { return Err(USAGE.into()) };
    let seconds: f64 = seconds.parse().map_err(|_| format!("{seconds} is not a number of seconds"))?;
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    socket.connect(relay).map_err(|e| format!("{relay}: {e}"))?;
    socket.set_read_timeout(Some(Duration::from_millis(300))).map_err(|e| e.to_string())?;
    let mut token = 0u64;
    let say = |kind: u8, token: u64, body: &[u8]| {
        let mut packet = MAGIC.to_be_bytes().to_vec();
        packet.extend([kind, 0, 0, 0]);
        packet.extend(0u64.to_be_bytes());
        packet.extend(token.to_be_bytes());
        packet.extend(body);
        let _ = socket.send(&packet);
    };
    // Hello: the protocol, 2, and no password.
    let mut hello = 2u16.to_be_bytes().to_vec();
    hello.extend([0u8; 66]);
    let mut id = 0u64;
    let mut buffer = [0u8; 2000];
    let welcome_by = epoch() as f64 + seconds;
    while id == 0 {
        if epoch() as f64 >= welcome_by {
            return Err(format!("{relay}: no Welcome in {seconds} s"));
        }
        say(1, token, &hello);
        let Ok(n) = socket.recv(&mut buffer) else {
            // Refused at once when nothing listens there: wait as a timeout would.
            sleep(0.3);
            continue;
        };
        let packet = &buffer[..n];
        if n >= 24 && packet[4] == 10 {
            token = u64::from_be_bytes(packet[16..24].try_into().unwrap());
        }
        if n >= 16 && packet[4] == 2 {
            id = u64::from_be_bytes(packet[8..16].try_into().unwrap());
        }
    }
    println!("fake host {id:#x}");
    // A listing as the title's search wants it.
    let numbers: [(u32, u32); 7] = [
        (0x800B, 0),
        (0x800A, 1),
        (6, 0),
        (0x1000_0014, 1_024_196_744),
        (0x1000_0015, 2),
        (0x1000_0017, 1),
        (0x1000_001A, 17),
    ];
    let mut session = vec![0x88u8];
    session.extend(1..60u8);
    let end = epoch() as f64 + seconds;
    let mut sequence = 0u32;
    while (epoch() as f64) < end {
        sequence += 1;
        let mut body = sequence.to_be_bytes().to_vec();
        body.extend(5u16.to_be_bytes());
        body.extend([1, numbers.len() as u8]);
        body.extend(&session);
        for word in [17u32, 0, 1, 0] {
            body.extend(word.to_be_bytes());
        }
        for (key, value) in numbers {
            body.extend(key.to_be_bytes());
            body.extend(value.to_be_bytes());
        }
        say(11, token, &body);
        sleep(1.0);
    }
    say(9, token, &[]);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nth_join_line() {
        let log = "[I] online: joins with \"xpartyjoin 11 aa\"\n[I] online: joins with \"xpartyjoin 22 bb\"\n";
        assert_eq!(join_line(log, 2).as_deref(), Some("xpartyjoin 22 bb"));
        assert_eq!(join_line(log, 3), None);
    }

    #[test]
    fn a_lobby_and_its_owner_as_the_steam_log_names_them() {
        // src/runtime/online/steam/mod.rs's lines.
        let log = "[I] online: steam as \"one\" (0110000100000001), app 480\n\
                   [I] online: in lobby 0186000000000001, its owner\n[I] online: in lobby 0186000000000002\n";
        let lobby = log.rfind("in lobby ").and_then(|at| hex_after(&log[at..], "in lobby "));
        let owner = log.find("steam as \"").and_then(|at| hex_after(&log[at + 10..], "\" ("));
        assert_eq!(lobby, Some(0x0186_0000_0000_0002));
        assert_eq!(owner, Some(0x0110_0001_0000_0001));
    }

    #[test]
    fn a_console_script_at_one_second() {
        assert_eq!(at(3, "a;b c"), "3:a;3:b c");
        assert_eq!(join(&["x", "", "y"]), "x;y");
    }
}
