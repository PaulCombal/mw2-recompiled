// Writes the game's table of guest addresses as Rust, checks what the build is made from
// and hands rustc what the link needs (link.rsp). The game compiles no C++.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// The SHA-256 the game checks its executable with (install/).
use mw2_install::crypto;

// The reader of src/title.toml, which cargo xtask shares.
#[path = "xtask/src/title_table.rs"]
mod title_table;
use title_table::Entry;

fn run(command: &mut Command) {
    let status = command.status().unwrap_or_else(|e| panic!("{command:?}: {e}"));
    assert!(status.success(), "{command:?} failed");
}

fn rerun_if(variable: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed={variable}");
    env::var(variable).ok().filter(|value| !value.is_empty())
}

// An option given as MW2_<NAME>=ON/OFF in the environment: off is OFF, 0, FALSE, NO, N,
// IGNORE, NOTFOUND or empty, in any case.
fn option(variable: &str, default: bool) -> bool {
    println!("cargo:rerun-if-env-changed={variable}");
    match env::var(variable) {
        Ok(value) => {
            !["OFF", "0", "FALSE", "NO", "N", "IGNORE", "NOTFOUND", ""].contains(&value.to_ascii_uppercase().as_str())
        }
        Err(_) => default,
    }
}

fn watch(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn sha256_file(path: &Path) -> String {
    watch(path);
    let data = fs::read(path).unwrap_or_else(|e| panic!("{}: {e} -- cargo xtask makes it", path.display()));
    crypto::sha256_hex(&data)
}

// A target folder holds one title's guest code. The crates of another have the
// same path, generated/, and older files, so cargo would call them up to date
// and link the wrong title's.
fn check_target_folder(out: &Path, title: &str) {
    let profile = out.ancestors().nth(3).unwrap();
    let stamp = profile.join("mw2-title");
    match fs::read_to_string(&stamp) {
        Ok(built) if built != title => panic!(
            "{} holds the guest code of {built}, and generated/ is {title}: build in another folder (CARGO_TARGET_DIR)",
            profile.display()
        ),
        Ok(_) => {}
        Err(_) => fs::write(&stamp, title).unwrap(),
    }
}

// src/title.toml's table for this title and version as Rust.
fn write_title(root: &Path, out: &Path, title: &str, version: &str) {
    let path = root.join("src/title.toml");
    watch(&path);
    let source = fs::read_to_string(&path).unwrap();
    let tables = title_table::tables(&source).unwrap_or_else(|e| panic!("{e}"));
    let wanted = format!("{title}.{version}");
    let table =
        tables.iter().find(|table| table.name == wanted).unwrap_or_else(|| panic!("src/title.toml has no [{wanted}]"));

    let mut code = String::new();
    let mut symbols = String::new();
    for (name, entry) in &table.entries {
        println!("cargo:rustc-cfg={name}");
        match entry {
            Entry::Function(address) => {
                code += &format!(
                    "unsafe extern \"C\" {{\n\
                     #[link_name = \"sub_{address}\"] fn current_{name}(ctx: &mut PPCContext, base: *mut u8);\n\
                     #[link_name = \"__imp__sub_{address}\"] fn original_{name}(ctx: &mut PPCContext, base: *mut u8);\n\
                     }}\n\
                     pub const {name}: GuestFunction = GuestFunction::new(current_{name}, original_{name});\n"
                );
                symbols += &format!("({name}) => {{ \"sub_{address}\" }};\n");
            }
            Entry::Datum(value) => code += &format!("pub const {name}: u32 = {value};\n"),
        }
    }
    let title_name = match (title, version) {
        ("mp", "tu6") => "multiplayer",
        (_, "tu6") => "campaign",
        ("mp", _) => "multiplayer, disc version",
        _ => "campaign, disc version",
    };
    code += &format!("pub const TITLE_NAME: &std::ffi::CStr = c\"{title_name}\";\n");
    // Every table's names: a #[cfg] of a name no table has is a typing mistake.
    let names: BTreeSet<&str> = tables.iter().flat_map(|table| table.entries.iter().map(|(name, _)| *name)).collect();
    for name in names {
        println!("cargo:rustc-check-cfg=cfg({name})");
    }
    code += &format!("macro_rules! hook_symbol {{\n{symbols}}}\n");
    fs::write(out.join("title.rs"), code).unwrap();
}

// Whether the build machine has the loader's development library (libvulkan.so, from
// libvulkan-dev), which the renderer links by name with -lvulkan: an empty program linked
// against it. The game includes no Vulkan header on Linux, so the headers are not asked
// for.
fn linux_vulkan(out: &Path) -> bool {
    let probe = out.join("vulkan-probe.c");
    fs::write(&probe, "int main(void) { return 0; }\n").unwrap();
    // The linker .cargo/config.toml names.
    Command::new("clang-18")
        .args(["-x", "c"])
        .arg(&probe)
        .arg("-o")
        .arg(out.join("vulkan-probe"))
        .arg("-lvulkan")
        .status()
        .is_ok_and(|status| status.success())
}

// sdl3-sys builds SDL once in a target folder and never again: its build script asks
// cargo to watch nothing. What it was built with is written beside it the first time,
// and a build with other toolchain files or another llvm-mingw stops rather than link
// the old one.
fn check_sdl(root: &Path, sdl: &Path) {
    let mut inputs = String::new();
    for file in ["cmake/sdl.cmake", "cmake/sdl-mingw-w64.cmake", "cmake/mingw-w64.cmake"] {
        inputs += &format!("{file}\n{}\n", fs::read_to_string(root.join(file)).unwrap());
    }
    if env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        inputs += &format!("LLVM_MINGW={}\n", env::var("LLVM_MINGW").unwrap_or_default());
    }
    let stamp = sdl.join("mw2-built-with");
    match fs::read_to_string(&stamp) {
        Ok(built) if built != inputs => panic!(
            "{} was built with other toolchain files or another llvm-mingw: `cargo clean -p sdl3-sys` (with --target and \
             CARGO_TARGET_DIR as this build has them) builds it again",
            sdl.display()
        ),
        Ok(_) => {}
        Err(_) => fs::write(&stamp, inputs).unwrap(),
    }
}

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let windows = env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows";
    let diagnostics = env::var_os("CARGO_FEATURE_DIAGNOSTICS").is_some();

    // What cargo xtask last generated, as "<title> <version>".
    let stamp = root.join("generated.title");
    watch(&stamp);
    let generated = fs::read_to_string(&stamp).expect("generated.title is missing: run cargo xtask recompile first");
    let generated = generated.trim();
    let (title, version) = generated.split_once(' ').expect("generated.title is not \"<title> <version>\"");
    check_target_folder(&out, generated);

    write_title(&root, &out, title, version);
    println!("cargo:rustc-check-cfg=cfg(mw2_title_mp)");
    println!("cargo:rustc-check-cfg=cfg(mw2_version_tu0)");
    if title == "mp" {
        println!("cargo:rustc-cfg=mw2_title_mp");
    }
    if version == "tu0" {
        println!("cargo:rustc-cfg=mw2_version_tu0");
    }
    // MW2_LOGGING=OFF compiles every log line to nothing (src/log.rs).
    println!("cargo:rustc-check-cfg=cfg(mw2_no_logging)");
    let logging = option("MW2_LOGGING", true);
    if !logging {
        println!("cargo:rustc-cfg=mw2_no_logging");
    }

    let release = rerun_if("MW2_RELEASE_TAG").unwrap_or_default();
    println!("cargo:rustc-env=MW2_RELEASE_TAG={release}");

    // A game executable runs only the image it was recompiled from (src/runtime/install/),
    // which every region's executable shares.
    let image = match (title, version) {
        ("mp", "tu6") => "mw2/default_mp.pe",
        ("sp", "tu6") => "mw2/default.pe",
        ("mp", _) => "mw2/tu0/default_mp.pe",
        (_, _) => "mw2/tu0/default.pe",
    };
    println!("cargo:rustc-env=MW2_IMAGE_SHA256={}", sha256_file(&root.join(image)));

    // What Find Game offers where no relay hands it out (src/runtime/online/steam/): the
    // relay's own file, so a release has one list.
    let playlists = root.join("relay/playlists.info");
    watch(&playlists);
    println!("cargo:rustc-env=MW2_PLAYLISTS={}", playlists.display());

    let mingw = windows
        .then(|| PathBuf::from(rerun_if("LLVM_MINGW").expect("a Windows build needs LLVM_MINGW=<llvm-mingw folder>")));
    // The SDL sdl3-sys built, which the presenter links.
    let sdl = env::var("DEP_SDL3_OUT_DIR").expect("sdl3-sys named no SDL it built");
    check_sdl(&root, Path::new(&sdl));

    // The kernel imports the runtime does not have, a logging stub each, which cargo
    // xtask writes beside the recompiled Rust (src/runtime/kernel/stubs.rs). The guest
    // code has no C++: xtask's --no-cpp-fallback refuses a function the backend would
    // leave to it.
    let stubs = root.join("generated/kernel_stubs.rs");
    assert!(stubs.exists(), "{} is missing: run cargo xtask recompile (--keep-generated is enough)", stubs.display());
    println!("cargo:rustc-env=MW2_KERNEL_STUBS={}", stubs.display());

    // ---- the link ------------------------------------------------------------------
    // rustc links with clang (.cargo/config.toml).
    let mut link: Vec<String> = Vec::new();
    if windows {
        // One executable with nothing beside it: the threads linked in. The recompiled
        // code nests deep on the host stack, and a thread Windows starts gets the size the
        // executable asks for: 16 MB, where Linux gives 8.
        link.extend(["-static".into(), "-Wl,--stack,16777216".into()]);
        // A player's build opens no console window (src/runtime/platform.rs).
        if !diagnostics {
            link.push("-mwindows".into());
        }
        // rustc says -no-pie, which means nothing to a PE.
        link.push("-Wno-unused-command-line-argument".into());
    } else {
        // lld, which takes its inputs in any order: rustc puts its system libraries ahead
        // of these.
        link.push("-fuse-ld=lld".into());
        // rustc links with partial RELRO (.cargo/config.toml): everything bound at start
        // all the same, so the GOT is read-only once the program runs.
        link.push("-Wl,-z,now".into());
        // The recompiled sub_XXXXXXXX functions exported so that a backtrace names the
        // guest call stack (crash.rs), and nothing else: an exported global of a library
        // linked in -- SDL's g_object_ref function pointer -- would be bound in place of
        // the system library's own by any library loaded later, GTK under GNOME's Wayland
        // session among them.
        let exports = out.join("exports.list");
        fs::write(&exports, "{\n    sub_*;\n};\n").unwrap();
        link.push(format!("-Wl,--dynamic-list={}", exports.display()));
        // Vulkan's loader, which the renderer links by name. The Windows import library
        // is the shaders crate's (shaders/build.rs).
        assert!(linux_vulkan(&out), "Vulkan's loader library (libvulkan.so) is missing: install libvulkan-dev");
        link.push("-lvulkan".into());
    }
    if let Some(mingw) = &mingw {
        // The program's icon, as Explorer and the taskbar show it: the title's, compiled
        // by the toolchain's windres as the launcher's is (tools/icons.py makes it).
        let script = root.join(format!("assets/icons/{title}.rc"));
        watch(&script);
        watch(&root.join(format!("assets/icons/{title}.ico")));
        let resource = out.join("icon.res");
        run(Command::new(mingw.join("bin/x86_64-w64-mingw32-windres"))
            .args(["-O", "coff"])
            .arg(&script)
            .arg(&resource));
        link.push(resource.display().to_string());
    }
    if windows {
        // By file name: rustc's -Bdynamic would find the DLLs' import libraries.
        link.extend(["-l:libunwind.a", "-lws2_32", "-liphlpapi", "-lwinmm", "-lbcrypt"].map(String::from));
    }
    let response = out.join("link.rsp");
    fs::write(&response, link.join("\n") + "\n").unwrap();
    println!("cargo:rustc-link-arg-bins=@{}", response.display());
    // Beside link.rsp, for cargo xtask to copy into its build folder: what its hook
    // check reads.
    fs::write(out.join("build.txt"), format!("{title} {version} diagnostics={}\n", u8::from(diagnostics))).unwrap();
}
