# Building from source

The retail Modern Warfare 2 disc's executables, as title update 6 patches them,
are recompiled to Rust with
[XenonRecomp-rs](https://github.com/PaulCombal/XenonRecomp-rs), a fork of
[XenonRecomp](https://github.com/hedge-dev/XenonRecomp), compiled as native
x86-64, and linked with a host runtime that stands in for the console's kernel,
GPU (through Vulkan) and audio hardware ([runtime.md](runtime.md)).

The game data and the generated Rust are gitignored, and XenonRecomp-rs is a
submodule at a pinned commit. Everything else under version control is hand-written
or a patch.

## Requirements

- `cmake` and `ninja-build` (XenonRecomp's build and SDL's), `clang-18`, `lld-18`,
  `llvm-18` (`llvm-nm-18` and `llvm-objdump-18` for the hook check), `git`,
  and rustup, which installs the compiler and the Windows target
  `rust-toolchain.toml` names. `python3` for the tools only.
- The Vulkan loader's development files (`libvulkan-dev`) for a Linux build: the game
  and the launcher link the loader.
- SDL3 is linked statically, built from the `sdl3-src` crate's copy by `sdl3-sys`
  for the game and the launcher alike.
  On Linux it needs the usual development packages for its video, audio and input
  backends (X11, Wayland, ALSA/PulseAudio/PipeWire, udev, dbus).
  `.github/workflows/release.yml` lists them.
- The retail ISO, or at least `mw2/tu0/default.xex` and
  `mw2/tu0/default_mp.xex`.
- Title update 6: its package, or its files in `mw2/update/`
  ([Title update 6](#title-update-6)).

## cargo xtask

`cargo xtask build`, at the top of the tree, does everything, in order
(`xtask/src/main.rs`):

1. checks out the [XenonRecomp-rs](https://github.com/PaulCombal/XenonRecomp-rs)
   submodule and its own, when `git clone --recursive` did not, and stops if it is
   neither at the commit the tree records nor at a later one of its history;
2. builds XenonRecomp and XenonAnalyse into `out/xenonrecomp/`;
3. extracts `default.xex` and `default_mp.xex` from the ISO into `mw2/tu0/`,
   and every `.ff`, `.pak` and `.bik` into `mw2/game/` (`xtask/src/disc.rs`, on
   the disc reader of the `install/` crate; files already there are kept); then
   applies the title update with the same crate's patcher, which writes the
   executables the rest works on, `mw2/default.xex` and `mw2/default_mp.xex`
   ([Title update 6](#title-update-6));
4. writes the flat PE images (`mw2/default.pe` and `mw2/default_mp.pe`, and the
   disc's in `mw2/tu0/`) as the game makes them at every start
   (`install/src/xex.rs`): both titles' whichever is built, since the launcher,
   built with either, knows an install by both;
5. finds jump tables with XenonAnalyse (`config/mw2_switch_tables.toml`,
   `config/mw2mp_switch_tables.toml`);
6. recompiles as Rust into `ppc_rs/` or `ppc_mp_rs/` with `--no-cpp-fallback`, so
   that a function the Rust backend would leave to C++ fails the build, and points
   the `generated` link at it;
7. writes the kernel import stubs (`kernel_stubs.rs`) into that tree
   (`xtask/src/generate.rs`);
8. builds the game with cargo, then the launcher and `translate-shader`
   ([Cargo](#cargo)).

`cargo xtask prepare` stops after step 4, `cargo xtask recompile` after step 7. A
step does only what is not done yet, but the recompilation, which runs every time
unless `--keep-generated`. The xtask is a workspace of its own, with nothing but std,
run through the alias in `.cargo/config.toml`: cargo cannot read the game's workspace
before the guest code it depends on is generated.

| option | effect |
|---|---|
| `--title sp\|mp` | `sp` (default): `default.xex`, the campaign and special ops. `mp`: `default_mp.xex`, the multiplayer. Each has its own recompiled tree, switch tables, recompiler config and build directory |
| `--tu <path>` | the title update: its package, or a folder holding its files. Needed until `mw2/update/` has them |
| `--tu0` | builds the disc's own executables, without the update; see [The disc version](#the-disc-version) |
| `--release` | builds without diagnostics (the `diagnostics` feature off); adds `-release` to the build directory; the guest code writes the return address only where a hook or a kernel import can read it (XenonRecomp's `--minimal-lr`, from the functions of the title's table in `src/title.toml`), where a diagnostics build writes it at every call for the pacing trace's walk of guest frames |
| `--windows` | cross-compiles for Windows with llvm-mingw; the build directory becomes `build-win...` and the executable `mw2.exe` |
| `--llvm-mingw <dir>` | the unpacked [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) release, required by `--windows`; `LLVM_MINGW` in the environment names it too |
| `--iso <path>` | the disc image; `MW2_ISO` in the environment names it too. Without one, `mw2/tu0/default.xex` and `mw2/tu0/default_mp.xex` are enough to build, and no game data is extracted |
| `--build-dir <dir>` | builds there instead of the default directory |
| `--targets "<target> ..."` | builds the game and only those of `launcher` and `translate-shader` instead of both (`mw2`, the game, is always built) |
| `--keep-generated` | keeps the recompiled tree already there (skips steps 5-6; the stubs are written again), for a second build of the same title; a tree recompiled for the other kind of build (`ppc_rs/lr-mode`) is recompiled anyway |
| `--release-tag <tag>` | the release the build is published as (`v0.3.0`): the launcher looks for a newer one than it. Without it the launcher does not |

Build directories:

| | campaign | multiplayer |
|---|---|---|
| diagnostic | `build/` | `build-mp/` |
| `--release` | `build-release/` | `build-mp-release/` |
| `--windows` | `build-win/`, `build-win-release/` | `build-win-mp/`, `build-win-mp-release/` |

### Cargo

`cargo xtask build` writes the guest code as Rust into `ppc_rs/` or `ppc_mp_rs/`,
points the `generated` link at it, writes the kernel stubs into it, and hands step 8 to
cargo. Once that is done, `cargo build --release` at the top builds the same title
again, into `target/`.

| file | what |
|---|---|
| `Cargo.toml`, `.cargo/config.toml`, `rust-toolchain.toml` | the package, the target CPU, the linker, and the compiler version |
| `build.rs` | writes the guest address table as Rust and gives rustc its link line |
| `src/main.rs` | the executable's `main`, which hands the command line to `src/runtime/run.rs`, the run from start to end |
| `src/runtime/` | the runtime's modules |
| `src/runtime/gpu/` | the renderer ([The renderer](#the-renderer)) |
| `src/guest.rs` | what a hook sees of the guest: registers, memory, functions, `guest_hook!` |
| `src/hooks/` | the hooks |
| `src/title.rs` | `src/title.toml` as Rust, written by `build.rs` |
| `src/env.rs`, `src/log.rs` | the switches and the log, through the C library and `stderr` |
| `generated`, `generated.title` | the link to the guest code in use, and its title and version (gitignored) |
| `xtask/` | the build from the disc to the executables ([cargo xtask](#cargo-xtask)) |
| `xtask/src/check_hooks.rs` | after the link, that every hook won it |
| `install/tests/inflate_as_zlib.rs` | the `install` crate's inflate against the system's zlib (zlib1g-dev, Linux): the game's gunzip on every image's XLAST, the launcher's unzlib on the game's fastfiles' zones, made streams and damaged copies of each; `cargo test -p mw2-install --test inflate_as_zlib`, `INFLATE_SEEDS=2000` for the whole check (about 3 minutes) |
| `rustfmt.toml` | the width for `cargo fmt`; `rustfmt` and `clippy` come with the pinned toolchain |

Generating has to come first: cargo reads the crates before any `build.rs` runs,
so a `build.rs` cannot make them. The game compiles no C++. `build.rs` writes this
title's table of `src/title.toml` as Rust, checks the image the guest code was
recompiled from and SDL's build, and gives the link its arguments. A Linux build
exports the recompiled `sub_X` functions and nothing else (`--dynamic-list`), so that
a backtrace names the guest call stack while no global of a library linked in, such
as SDL's, is bound in place of the system's own by a library loaded later. A Linux
build links the loader by name
(`-lvulkan`), and `build.rs` first links an empty program against it, so that a machine
without `libvulkan.so` stops with the package to install. A Windows build links
`vulkan-1.dll`, whose import library `shaders/build.rs` makes with llvm-mingw's
`dlltool` for every crate that links the shaders crate: ash links only
`vkGetInstanceProcAddr`, so that one entry is all it lists. `build.rs`
writes `link.rsp`, which rustc passes to the linker, and `build.txt`, the title,
version and diagnostics the hook check reads. Cargo keeps a build-script run for each
feature set, so `cargo xtask` copies the two into the build folder from the run cargo
used, with that run's OUT_DIR in `out_dir.txt`. Cargo then builds the launcher
([The launcher](#the-launcher)) and `translate-shader`. A build directory holds cargo's
files in `<build>/rust/`, and the executables as `<build>/mw2`,
`<build>/mw2-launcher` and so on.

Three things hold this together:

- **A hook is a strong `sub_X` in the `mw2` crate.** One in an archive, or in a
  library crate nothing else pulls in, is not taken out of it to replace the guest
  code's weak one, so the game would link and run the original function.
  `xtask/src/check_hooks.rs` fails the build for a hook that did not win, and
  counts them.
- **The linker is clang-18 with lld**, named in `.cargo/config.toml` and `build.rs`.
  It has to be lld: rustc puts its system libraries ahead of `link.rsp`, among them `-lgcc_s`, whose linker script
  brings the `libgcc.a` that `-nodefaultlibs` would otherwise leave out. lld takes
  them in any order.
- **A target folder holds one title.** The two titles' crates have the same path,
  through `generated`, so cargo would call the other's up to date and link it.
  `build.rs` stops such a build. The xtask's directories are separate anyway;
  with plain cargo, set `CARGO_TARGET_DIR` for each title.

`main` is `#![no_main]` so that nothing runs before the runtime as it would under
Rust's own start, which installs signal handlers and ignores SIGPIPE.

A hook is written like this, and `src/hooks/` has `deny(unsafe_code)` over it:

```rust
#[cfg(T_DB_StartStream)]                    // in hooks/mod.rs: set when title.toml has the entry
guest_hook!(T_DB_StartStream, |ctx, memory| {
    let name = memory.u32_at(T_DATA_DB_Load).wrapping_add(8);
    log_info!("fastfiles: %s", memory.text(name));
    T_DB_StartStream.original(ctx, memory);  // the recompiled function; .call() goes through the hook
});
```

- `src/title.toml` is the one table. A name that is not in this build's table
  has no `cfg`, and a `cfg` of a name in no table warns.
- A log line is printf: `log_warn!` checks the format against its arguments when
  it compiles, and the C library formats it, so that `%g` and a `%s` of the guest's
  bytes read as C's do. It supports `%g`, `%.2f`, `%s`, `%.64s`, `%d`, `%u`,
  `%#x`, `%08X`, `%llu` and `%p` so far.
- Arithmetic on anything from the guest wraps by name (`wrapping_add`), as the
  console's does: with `+`, what a hostile peer sends would panic a `cargo build`,
  whose overflow checks are on. Numbers are parsed with the C library's
  (`src/env.rs`, `scan.rs`): `str::parse` is not `strtod`.
- `xtask/src/check_hooks.rs` knows how many hooks each build has, so a hook lost
  fails the build.
- `hooks/com_error.rs` raises the title's error. It takes only the levels that
  cannot return, and returns `!`, so nothing after it runs: the console has no
  instruction there. A `longjmp` then skips the hook's frame, which is why a hook
  holds nothing to drop across a guest call, and never calls the guest inside a
  `Once` or a `LazyLock`, which would stay in progress for ever.
- No hook may panic. A panic aborts here, by `panic = "abort"`, which `main.rs`
  refuses to compile without, and `cargo build` (without `--release`) is the way to
  have this crate's `debug_assert!`s, overflow checks and `guest_hook!`'s check of
  the guest's stack, with the guest code as optimised as ever. The result is
  `target/debug/mw2`.

The runtime is Rust, and so are the guest code and the kernel stubs.

- A module is `src/runtime/<name>.rs`, safe code under `deny(unsafe_code)`. What is
  the system's or a C library's is unsafe by nature and kept to itself:
  `guest_memory`, `platform`, `windows`, `install/spawn`, `cpu_level`, `crash`,
  `fault_text`, `watchpoint`, `scan`, `online/udp` and `online/steam/client`.
  `exports.rs` gives the `extern "C"` functions the recompiled code calls, and turns
  C's pointers into safe types.
- `src/log.rs` writes a line whole, with one `fprintf`, to the C library's stderr,
  and `MW2_LOGGING=OFF` compiles every line to nothing.
- A log line and a line of a file go through printf, from `log_info!` and
  `format_text!`, with the format checked against the arguments as it compiles. A
  route's numbers are read by `sscanf`, in `scan.rs`. The launcher reads the log for
  its bug report, so its text is an interface.
- A signal handler that returns takes no lock and allocates nothing: `crash` keeps
  its threads in a table it reads as it stands, `watchpoint` has a lock of its own,
  and text goes out through `fault_text`, from the stack, to the descriptor. A run
  that is ending still writes its reports, as a bug report needs them, so a fault
  inside the allocator can hang there.
- SDL comes from the `sdl3-sys` crate, which builds it statically from the source the
  `sdl3-src` crate carries, with CMake and
  `cmake/sdl.cmake` as its toolchain file (`cmake/sdl-mingw-w64.cmake` for Windows,
  both named in `.cargo/config.toml`): clang, only the static library, and the options
  the game needs. The launcher depends on the same `sdl3-sys`, so one SDL is built
  for both in a build folder's target folder, and rustc links it, with what it asks
  for. `sdl3-sys` builds it once in a target folder and
  never again, so `build.rs` stops a build whose toolchain files or llvm-mingw
  changed since.
  `cargo clean -p sdl3-sys` builds it again, as a newly installed development package
  of one of its backends needs too. Win32's declarations are by hand in
  `src/runtime/windows.rs`. The game links no zlib and no FFmpeg: the title's XLAST
  is gunzipped by the `install` crate's `inflate.rs`, which `install/tests/inflate_as_zlib.rs`
  holds to zlib, and XMA frames are decoded by the `wmapro` crate (`wmapro/`). The system's screens
  draw their letters with the `mw2-truetype` crate (`truetype/`), the part of stb_truetype
  that bakes a font into an atlas, step for step, refusing a damaged font wherever the C
  would read outside it. The launcher's atlas (`launcher/src/atlas.rs`)
  takes glyphs from it one at a time, sampled three times a pixel across and box filtered
  back as stb_truetype's packer does (`Face`).
- The game's side of the relay protocol, `src/runtime/online/relay_wire.rs`, names
  every number and place it reads, and the relay's `cargo test`
  (`relay/tests/game_wire.rs`) holds it to `relay/src/protocol.rs`.
- A constructor that must run first is C's `constructor(101)`, spelled by hand:
  `.init_array.00101`, or `.ctors.65434` on Windows, in a writable static, or the
  linker leaves it out of the table the C runtime walks. `src/runtime/cpu_level.rs`
  is one, and runs in a crate compiled for the processors it refuses, so
  `xtask/src/check_hooks.rs` disassembles it.
- A kernel import is `kernel_import!(<Name>, |ctx, memory| ...)` (`src/guest.rs`),
  safe code as a hook is.

Rust code that builds these crates needs `panic = "abort"` and
`-Ctarget-cpu=x86-64-v2`, set here in the top workspace; the generated workspace's
own settings do not apply. The one feature is `diagnostics` (on by default): the traces, dumps, statistics, end-of-run
reports, the stutter detector and pacing timeline, the flash hunt, the write
watchpoint and the headless harness (walker, input script, run deadlines,
watchdog) and the GPU capture; without it every diagnostic switch is off whatever
the environment says. `MW2_BUILD_DIR`, `MW2_VERSION` and `MW2_RELEASE_TAG` pass the
rest of what `cargo xtask` decides, and `MW2_LOGGING` in the environment is the
build's option ([Build options](#build-options)).
`cargo xtask` also passes `--remap-path-prefix`, mapping the toolchain's
`lib/rustlib/src/rust` to `/rustc/<commit>`: with rustup's `rust-src` component
installed (an IDE adds it) rustc would otherwise write the local path, home folder
included, into the panic locations of standard-library code built into the game, so the
executable would depend on whether that component is installed.

### The renderer

The renderer is Rust: the command processor, the texture reader and the write watch
in `src/runtime/gpu/`, the Vulkan renderer, the recorder thread and the presenter in
`src/runtime/gpu/vulkan/`. What it shares with the launcher is the `mw2-shaders` crate
in `shaders/`, a member of the workspace the game's `Cargo.toml` makes: the shader
translator (`shaders/src/shader/`), the device the renderer draws on, its features and
limits, the pipeline layout and the pipeline cache (`pipeline.rs`), a shader's module
and pipeline library and the state every pipeline starts from (`shader_build.rs`), and
the marker the compile pass leaves (`marker.rs`). The game and the
compile pass call it directly, so both build every shader the same way. The
crate's log lines go to the game's log (`mw2_shaders::set_log`). The GPU
capture is `src/runtime/gpu/stream_capture.rs` (diagnostics).

The renderer uses `ash` for Vulkan, linked to the loader by name (`vulkan`, or
`vulkan-1` on Windows, whose import library `shaders/build.rs` makes). `build.rs` stops
when the Linux loader's development files are missing. `cargo xtask` clears `VULKAN_SDK`, which
ash's build script would add to the link, so the game links the system's loader.

Whatever decides the shaders' SPIR-V is part of the shader build's hash
([shaders.md](shaders.md)): every `*.rs` under `shaders/src/` is in
`shaders/build.rs`'s list, beside the compile pass and its zone reader.
Built-in shaders (the backdrop, the display table) are made
outside that folder, so they do not change the hash.

### Title update 6

The update is a package holding a patch for each executable (`default.xexp`,
`default_mp.xexp`) and three fastfiles for the multiplayer (`patch_mp.ff`,
`dlc1_ui_mp.ff`, `dlc2_ui_mp.ff`). After extracting the disc's executables,
`cargo xtask`:

- unpacks the package (`install/src/stfs.rs`) into `mw2/update/`, or copies the
  files from the folder `--tu` names;
- applies each patch to the disc's executable (`install/src/patch.rs`, [The
  install crate](#the-install-crate)), writing `mw2/default.xex` and
  `mw2/default_mp.xex`;
- copies the three fastfiles into `mw2/game/`.

The update changes one of the campaign's 11,133 functions, and about 260 of the
multiplayer's 11,579 with about 270 added; nearly every multiplayer function
sits at another address than on the disc. The kernel imports are the same.

A player gets the same thing from the launcher, which applies the update to
the disc's executables at install time ([The launcher](#the-launcher)).

### The disc version

`--tu0` builds the disc's executables as they are. Everything of theirs
carries the version: the image and a game folder in `mw2/tu0/`, the configs
`config/MW2.tu0.toml` and `config/MW2MP.tu0.toml`, the trees `ppc_tu0_rs/` and
`ppc_mp_tu0_rs/`, and `-tu0` on the build directory. `build.rs` takes the disc's
tables of `src/title.toml` and sets the cfg `mw2_version_tu0`, and so does the
launcher's `build.rs`, from the `MW2_VERSION` that `cargo xtask` sets.

    cargo xtask build --title mp --tu0
    ./build-mp-tu0/mw2 mw2/tu0/default_mp.pe mw2/tu0/game

`mw2/tu0/game/` links to everything in `mw2/game/` but the update's fastfiles:
the disc's multiplayer would load a `patch_mp.ff` it found. The installer
works with this version, which is the one a player can install.

The two versions' configs and tables in `title.toml` hold the same functions,
found in the other executable by their instructions with the address-bearing
fields masked out, and the same data, found by what the same instructions of a
matched function form. The multiplayer's client state is 0x200 larger in the
update; the fields the runtime reads kept their offsets.

## Running

A player's copy is the launcher and the two game executables in one folder,
with the game installed into `game/` beside them. A game executable started
with no arguments loads the installed title, or starts the launcher when there
is none ([runtime.md](runtime.md#loading-the-image)).
A development run names the image and the game folder:

    ./build/mw2 mw2/default.pe mw2/game
    ./build-mp/mw2 mw2/default_mp.pe mw2/game

The multiplayer hosts a system-link match to reach a map:

    MW2_NET_LINK=1 MW2_CONSOLE="8:map mp_afghan" ./build-mp/mw2 mw2/default_mp.pe mw2/game

The switches are in [switches.md](switches.md).

## Build options

Environment variables the build scripts read, `ON` or `OFF` for a flag (off is also
`0`, `FALSE`, `NO`, `N`, `IGNORE`, `NOTFOUND` or empty):

| option | default | effect |
|---|---|---|
| `MW2_LOGGING` | `ON` | `OFF` compiles out every log line of the game and the launcher, warnings included |
| `MW2_VERSION` | `tu6` | set by `cargo xtask` (`tu0` with `--tu0`): which executables in `mw2/` the launcher installs, by their SHA-256; with `tu0` the launcher installs the disc as it is |

The game is compiled for x86-64-v2 ([Optimisation](#optimisation)).

The launcher's `build.rs` reads the SHA-256 of the images in `mw2/` and `mw2/tu0/`
(the `.pe` files `cargo xtask prepare` writes, both titles' and the disc's whatever is built) and
of the update's fastfiles in `mw2/update/`, and `build.rs` the game's own image's:
a game executable runs only the code it was recompiled from, and the launcher
installs only a disc with that code and that disc's update. The image, not the
file: every region's executable decrypts to the same one under its own signed
header. Both hash with the `install` crate, which the workspace compiles
optimised in build scripts too (`[profile.release.package.mw2-install]`):
unoptimised, hashing the 128 MB of images slows every run of the launcher's
build script, which any change to its sources runs again.

### Optimisation

The game is built without a profile and without LTO across its crates.

- **x86-64-v2** (`target-cpu` in `.cargo/config.toml`). Below SSSE3 every
  big-endian vector load, store and permute of the recompiled code becomes sixteen
  byte moves. `src/runtime/cpu_level.rs` tells a player whose processor lacks the
  level.

See [performance.md](performance.md) for what each optimisation gains and the ones not used.

## The launcher

`mw2-launcher` (`launcher/`) is built with every build directory, beside
`mw2`. It is one executable: its window drawn with SDL's own renderer, the game's
SDL3, which `sdl3-sys` builds and rustc links, in three fonts from `assets/fonts/`
included in it, and, for the install, the `install` crate the game reads its
executable with ([The install crate](#the-install-crate)), whose patcher applies
the title update; and, for the custom maps, the map converter
([The map converter](#the-map-converter)). It has the shaders compiled by starting the
game for that ([rendering.md](rendering.md#every-shader-compiled-before-play)).

It is a cargo binary of the workspace (`launcher/Cargo.toml`), all Rust, which `cargo
xtask build` builds with the game's features (`diagnostics`, or none for `--release`) and
puts in the build directory as `mw2-launcher`. Its `build.rs` reads the version and the
logging from the environment, as the game's does. Without `MW2_BUILD_DIR`, which `cargo
xtask` sets, a `cargo check` of the workspace (an editor's) checks the Rust all the same. On Windows everything is linked
statically (`-static`), the icon is compiled by llvm-mingw's `windres`, and a release is a
GUI program (`windows_subsystem`) where the diagnostics build keeps its console. `main` is the C runtime's (`#![no_main]`), so
nothing of Rust's start-up runs: SIGPIPE is not ignored, which the game the launcher
starts would inherit. On Windows the arguments are read from the wide command line,
which has whole what the code page cannot spell.

The icons are in `assets/icons/`, the launcher's and the game's, `sp` and `mp`,
each an `.ico`, the `.rc` that names it and a `.bmp`. The `.rc` is compiled by
`windres` (the launcher's in `launcher/build.rs`, the title's in `build.rs`) and
linked into the Windows program as a resource; the `.bmp` is given to the window
on both systems, the launcher's included in it like the fonts, the game's by the
presenter. `tools/icons.py` makes all three from the
campaign's icon in the PC game's `iw4sp.exe`: the launcher's with the 2, its left
half as it is and its right half in the multiplayer's colours, and the game's
without the 2 (the numeral, its outline and glow masked, filled from the
background around, and the waveform it hid drawn again), the campaign's as it
is and the multiplayer's in its colours. `cargo xtask make steam-emblem`
makes `launcher/icon/steam_emblem.rs`, the Steam card's emblem, from Steam's own 256-pixel
icon: a coverage mask of its white parts, which the launcher tints. `tools/readme_art.py` draws the
README's banner, tiles and headings into `docs/images/readme/`.

| file | what |
|---|---|
| `src/main.rs` | the entry: `main`, the C runtime's, which hands its arguments to `src/terminal.rs` |
| `src/terminal.rs` | the command line, and the terminal modes: the install, the self-update, the compile pass and a map added, with their progress printed |
| `src/window.rs` | the window: its screens, what each entry does, the jobs it runs on a thread of their own, the file dialog and dropped files, typing a name or an address |
| `src/ui.rs` | the one screen, drawn by hand: a computed backdrop whose smoke drifts, the column of entries, the pane with its cards, progress, slider and picture, the wordmark |
| `src/preview.rs` | the street FOV shows, drawn at the angle with the game's projection |
| `src/input.rs` | the keyboard, a controller and the pointer read as Dear ImGui's IO and SDL3 backend read them: its event queue and repeats |
| `src/mods.rs` | mods: listed, added from a zip file or a web address, enabled for a game, both or neither (`MW2_MODS`), removed ([mods.md](mods.md)) |
| `src/catalogue.rs` | the curated mods BROWSE lists: the list downloaded and read, a mod's `mod.toml`, a mod installed with its SHA-256 checked ([mods.md](mods.md#curated-mods)) |
| `src/dlc.rs` | the map packs: a package of the title's downloadable content, or a zip holding it, checked and taken out into `dlc/`, listed, removed ([saves.md](saves.md#downloadable-content)) |
| `src/maps.rs` | custom maps: listed, added (a PC map converted, a 360 one checked, copied, a picture made from the `.iwd`), put in or out of the game, removed ([gameplay.md](gameplay.md)); the PC game's folder, Steam's copy found |
| `src/precompile.rs` | every shader of a game compiled before it is played ([rendering.md](rendering.md#every-shader-compiled-before-play)): that game started for its compile pass, its progress and result read over a pipe |
| `src/setup.rs` | the install: checks the disc, gets the update, patches the executables, copies the files, on the `install` crate; the progress a job reports to the window (`Progress`) |
| `src/download.rs` | one file over HTTPS: `URLDownloadToFileW` (urlmon) on Windows, the `curl` program elsewhere, or `wget` where curl is not installed; the install's and the self-update's |
| `src/update.rs` | the self-update: looks for a newer release and puts it in place of the running programs; its progress to the same `Progress` as the install's |
| `src/release.rs` | what the self-update reads in a release's description, and whether the release is newer: the package's library target, so that `cargo test -p mw2-launcher --lib` runs its tests, which the binary, whose `main` is the C runtime's, cannot |
| `src/settings.rs` | what the player sets for the game, kept in `.env`, which the game reads as it starts; numbers read as C's `atoi` and `scanf` read them (`src/cnum.rs`) |
| `src/single.rs` | one window a copy: a second start brings the first up in front and ends |
| `src/profile.rs` | the profile screen's changes to the files under `saves/` ([saves.md](saves.md#what-the-launcher-changes)); days by the C library's local time (`src/clock.rs`) |
| `src/playerdata_layout.rs` | generated: where the multiplayer's stats file keeps what `src/profile.rs` changes |
| `src/report.rs`, `src/scrub.rs` | a bug report: a run with its log kept, the system's description, the new-issue page; the log without what says who the player is |
| `src/sound.rs`, `src/fastfile.rs` | the game's two menu sounds, found in the installed `code_post_gfx.ff` at each start, decoded by the game's XMA decoder (the `wmapro` crate), and played as the entries are moved through and chosen, as the title plays them: in the front pair of a 5.1 stream, at the volume the player set in the game's options; none without an install |
| `src/play.rs`, `src/spawn.rs` | starting the campaign, the multiplayer or a new launcher with a copy of the launcher's environment, and whether a game is running |
| `src/boundary.rs` | paths as bytes: a path's own on Linux, its name in UTF-8 on Windows |
| `src/atlas.rs`, `src/draw.rs`, `src/present.rs` | the window's drawing as Dear ImGui did it: its four fonts rasterised into one atlas (on the `mw2-truetype` crate, with stb_rect_pack's packer), shapes and text made into triangles with smoothed edges, and those drawn with SDL's renderer; ports of Dear ImGui and stb_rect_pack, see `NOTICE.md` |
| `icon/steam_emblem.rs` | generated: the Steam card's emblem (`cargo xtask make steam-emblem`) |

An install (`src/setup.rs`), in order: the disc's two executables are read and
their images checked against the known disc's, by the SHA-256 the launcher's
`build.rs` takes of `mw2/tu0/*.pe` and, for what the update makes, `mw2/*.pe`; the disc is told by the media id in their
headers (USA/Europe `2C8C0267`, France `2BC527C6`, Germany `4BA1F097`, Italy `6F02EF28`,
Spain `11D15B16`), and each has its own title update 6: the same patches to the
code, with fastfiles in the disc's language. The German disc's scripts are the
others' but for the airport level ("No Russian"), where killing a civilian fails
the mission (`maps/_friendlyfire.gsc` in `common.ff`, `maps/airport_code.gsc`).
A fastfile's header carries a mask of its languages (`1 << language`: English
`0x01`, French `0x02`, German `0x04`, Italian `0x08`, Spanish `0x10`); the first the title
loads sets the game's language (`loc_language`), and a later one sharing no
language with it ends the run with "Language mismatch on download content", so
one disc's update cannot go with another. A mod's file and a custom map are read
as being in the game's language ([mods.md](mods.md#language)). The update is taken from the file or folder given, from a package left
beside the launcher, or downloaded from CoD Xenon's archive of title updates
(`codxenon/xbox360-title-updates`, its maintainer's suggestion), from a
fork that adds the other languages' (`PaulCombal/xbox360-title-updates`), at a
pinned commit; its three fastfiles are checked against that disc's (the
USA/Europe ones hashed from `mw2/update/` by `build.rs`, the others written in
`setup.rs`), and each patch is applied in memory and the result's image checked
against the one the build was made from.
Only then are the disc's `.ff`, `.pak` and `.bik` copied into `game/` (a file
already there with the disc's size and the disc's first 32 bytes is kept, so an
install cut short resumes; the size alone does not do, as 35 fastfiles of the
Spanish and the USA/Europe discs are the same size to the byte, only the
language in their header differing, and an install from one disc over the
other's kept them; each is written under a `.part` name and renamed when
whole), then the update's fastfiles, and
the two patched executables last: both present and the right ones is what a
finished install is. With the disc's executables already
in `game/` (an install made by the disc version), only the update is applied
and no disc is asked for. A `--tu0` build installs the disc as it is.

The window tells what `game/` holds the same way, before its first frame
(`setup::state`): installed when both executables' images are the ones the
build was made from, needing the update when each is that or the disc's, and
not installed otherwise; and installed but mixed when a fastfile in `game/`,
signed (`IWff0100`) or not (`IWffu100`, the campaign's), but for a custom map's,
shares no language with `patch_mp.ff`, which every multiplayer start loads
(`common_mp.ff` in a `--tu0` build). The title stops on such a file when it
loads it, and an install from one disc over another's left them before the copy
compared headers. The game stays playable, since a file loaded for one level
stops no other, and REINSTALL comes first, naming the files: an install from the
disc replaces its own, and one the disc does not have is for the player to
remove. Decrypting and hashing an image is slow enough to
delay the first frame, so the two are hashed on two threads.

The window and the terminal mode run the install on a thread of their own
(`setup::install`), handing it the `Progress` the window draws or the terminal
prints, which it fills (the step and its title, the file being copied, the bytes
done of how many) and reads CANCEL from, and take its error back as text, worded
as the player reads it. The update is downloaded as the self-update's files are
(`src/download.rs`): Windows' own `URLDownloadToFileW`, and the `curl` program
elsewhere, or `wget` where curl is not installed (Debian and Ubuntu ship wget and
not curl, Fedora, Arch and openSUSE the other way round), with no HTTP or TLS code
built into the launcher. With neither, the player is told to install one, or to
fetch the update themselves and choose the file.

    mw2-launcher --install [<disc image or folder>] [--update <package or folder>]

does the same from a terminal; with no disc it updates the install in place.

The screen is a description (`ui::Frame`) that `src/window.rs` fills each frame from
a list of entries, each with an action and the text the pane shows for it.
PROFILES, GRAPHICS & AUDIO, NETWORK, DOWNLOADABLE CONTENT, MAPS, MODS and REPORT A BUG swap the list for their own (`profile_entries`,
`graphics_entries`, `network_entries`, `map_packs_entries`, `maps_entries`, `mods_entries`, `report_entries`).
DOWNLOADABLE CONTENT, as the game's menu names it, shows the two map packs, each INSTALLED or NOT INSTALLED: one
not installed is added from the file dialog, one installed is removed after a question; ADD DLC adds either. A
pack's file dropped on the window, on any screen, is added there, and `mw2-launcher --add-dlc <file>` adds one from a terminal
(`src/dlc.rs`). MAPS holds CUSTOM MAPS
(`MW2_CUSTOM_MAPS`), which turns off at once and on only from a screen that says first what a fastfile
nobody signed can do (`maps_warning`); PC GAME, the PC game's folder a conversion takes shared pictures and
sounds from (`maps::pc_game`, a folder dialog); ADD MAP; and one custom map at a time (left and right for
another), with IN THE GAME and REMOVE (`src/maps.rs`).
A map in the game has its files in `game/` (`<map>.ff`, `<map>_load.ff`, `<map>.arena`, and
`<map>_preview.ff`, its picture in the game's menus, when it was converted with one), which is all
the game looks at; one out of it
has them in `maps/` beside the launcher, which also keeps each map's picture, made when it was
added from the loading screen in the PC map's `.iwd` (a zip of DXT `.iwi` images). The game's
BONUS MAPS menu has room for 8, so IN THE GAME stops there. ADD MAP takes a file from the
system's file dialog, or `mw2-launcher --add-map <file>...` from a terminal, and the map's other
files beside it, which share its name (`<map>.ff`, `<map>_load.ff`, `<map>.arena`, `<map>.iwd`). A PC map's fastfiles (`IW4x`, or version 276) are converted first, on the job
thread the install uses, its progress and CANCEL on the same screen ([maps.md](maps.md)); the
log of a conversion is kept as `maps/<map>.log`. A 360 fastfile is taken as it is, and refused
when it is not an unsigned one of the game's own version. MODS ([mods.md](mods.md#the-launcher))
adds a mod from a zip file (the file dialog, or one dropped on the window while it shows) or a web address
typed or pasted, past a screen that says first what a mod can do, once a run (`mods_warning`); and
shows one mod at a time (left and right for another), with ENABLED SP, ENABLED MP, ENABLED BOTH or DISABLED and REMOVE (`src/mods.rs`); BROWSE
lists the curated mods, one at a time, with INSTALL or UPDATE (`browse_entries`, `src/catalogue.rs`); `mw2-launcher
--add-mod <zip file or web address>` adds one from a terminal, `--browse-mods` lists the curated ones and
`--install-mod <name>` installs one of them; `MW2_MODS_INDEX=<address>` names another list, `file://` for a test. An entry with a range (FOV,
RESOLUTION, ANTIALIASING...) sets `ui::Frame::slider`, and the pane draws a track for it; FOV's also shows a street drawn at the
angle (`src/preview.rs`), with the game's projection, to say what the number does before the game
is started. The keys are read as Dear ImGui read them when it drew the window (`src/input.rs`): a
press and its release within one frame still a press, a held direction repeating after 0.275 s
every 0.1 s, a controller's first pad and its left stick as the arrows, ENTER or (A) to choose, ESC
or (B) to go back.
PLAY CAMPAIGN and PLAY MULTIPLAYER start `mw2-sp` and `mw2-mp` beside the
launcher, the names a release gives the two game executables. Before that,
and before REPORT A BUG starts either, the launcher checks the compiled
shaders, and compiles them first when they do not fit (SHADERS, with its
progress and CANCEL). It does the same after an install. After the first one
(`first_install`: no playable game in `game/` as it started, and no `MW2_FULLSCREEN`,
`MW2_RENDER`, `MW2_SCALE` or `MW2_NETWORK` in `.env`) a QUICK SETUP comes before that compile
(`quick_setup_entries`), as the resolution it picks is one the shaders are compiled for. Its
first step turns FULLSCREEN on and sets the shape and row `settings::suited` finds for the
screen the window is on, SDL's desktop mode in pixels: the shape nearest the screen's, and its
largest row that fits on the screen and is no taller than 1080 lines, 1200 at 16:10, so that a
large screen on a slow graphics card is not given more than it draws in time (3440x1440 gets
2560x1080, a Steam Deck 1280x800). FULLSCREEN, ASPECT RATIO and RESOLUTION change there as on
GRAPHICS & AUDIO. The second step chooses the NETWORK, with the NETWORK screen's cards, and VOICE
CHAT (`MW2_VOICE`: OFF, OPEN MIC, PUSH TO TALK), with cards of its own while it is the entry
chosen; it is always shown, whatever the network, since the network can change later. Each step
opens on its NEXT or DONE, so that two presses take what was picked, stay offline and leave the
microphone off. SKIP SETUP writes the console's picture, in a window, and NONE, and removes
`MW2_VOICE`, so that the setup is not offered again; a screen
not wider than tall, smaller than every row of its shape, or one that cannot be read, goes to
the network at once, with no BACK. In a diagnostics build
`MW2_QUICK_SETUP=1` opens it at the start, and `MW2_SETUP_SCREEN=<w>x<h>` stands in for the
screen. While either entry
is chosen, the pane shows two cards in the look of the game's callsigns
(`ui::Frame::cards`): the NETWORK setting the game will play on, and the
profile at the first controller. On Steam the name the other players see is
Steam's, which the launcher does not know, so that card says STEAM PROFILE.

    mw2-launcher --compile-shaders

has both games' compiled from a terminal, whether they fit or not, and prints
what each did. `mw2-launcher --play campaign|multiplayer [--device <id>]` is how the game
hands over when its shaders do not fit: the window, the compile, then the game.

The shader code's build, `MW2_SHADER_BUILD`, is a SHA-256 that `shaders/build.rs`
takes of the sources that decide what a compiled shader is: every `*.rs` under
`shaders/src/`, the compile pass (`src/runtime/compile_shaders.rs`) and the zone
reader with the definitions it reads (`zone/src/`, and the `.h` and `.txt` of
`zone/defs/`). A change to any of them makes a player's copy compile again.

### The zone crate

`zone/` (the `mw2-zone` crate) reads the game's fastfiles as its loader streams
them, for the shaders the compile pass builds. `src/fastfile.rs` inflates a
fastfile's zone, the hash blocks of a signed one left out, with the `install`
crate's inflate. `src/defs.rs` reads the structures from `defs/iw4_assets.h` and lays
them out as the 360's compiler does; `src/schema.rs` reads how the title streams them
from `defs/commands.txt` and `defs/assets/` (OpenAssetTools' ZoneCode format), with
their expressions (`src/expr.rs`), and `src/rules.rs` embeds `defs/` (`build.rs`) and
reads it once. `src/walker.rs` walks every asset of a zone in the loader's order,
keeping each memory block's position as the loader does, and fails unless the walk
ends at the zone's last byte with each block at the size the header gives.
A localised fastfile, a map pack's, holds an asset per language where the
rules say `zone_languages` (each sound alias's sound files), which `fastfile::read`
gives from the header's language mask and the walker is told (`Walker::languages`).
`src/shaders.rs` lists the shaders it meets, and the ones each executable carries,
as the game hands them to the renderer, named by `mw2_shaders::shader::hash`; vertex
shaders are bound for their pass's declaration as the title binds them
(`src/vertex_binding.rs`). Nothing in it panics on what a file holds: a size or an
offset past what the file could have is an `Error`.

The definitions are GPL v3 (`defs/NOTICE.md`, `defs_pc/NOTICE.md`); `defs_pc/`, the
PC game's, is the map converter's, which embeds it and reads it with this crate's
`rules::load`.

    cargo run --release -p mw2-zone --bin zone-shaders -- [--hashes dir] [--dump dir] \
        game/default_mp.xex game/default.xex game/*.ff

prints each file's shader count, how long it took and how much of that was the
inflate; `--hashes` writes each file's sorted `<pixel> <hash>` lines, `--dump` each
shader's microcode, named as `MW2_DUMP_SHADERS` names what a run draws with.

### The map converter

`mapport/` (the `mw2-mapport` crate) makes a map made for the PC game into one the 360's
multiplayer loads ([maps.md](maps.md)); the launcher's maps screen runs it
(`launcher/src/maps.rs`), and so does `map-port` (`mapport/map_port.rs`, built with
`cargo build --release -p mw2-mapport`), with the checks it is held to. It reads the 360's
zones by the zone crate's rules and a PC map's by `zone/defs_pc/`, which its `build.rs`
embeds, into a tree of nodes (`src/tree.rs`): every node of a conversion is in one
`Store`, named by its place there, so that a pointer back to earlier data names its
target as itself. `src/reader.rs` walks a zone as the loader streams it, reading a tree
or writing one back out; a stock file read on a thread of its own is read into a `Store`
of its own, which the conversion's absorbs. What it writes is deflated as zlib 1.3.1's
`compress2` deflates at level 6 (`src/deflate.rs`), so that a converted map is the same
bytes whatever built it. Its text, a zone's names and the paths in its messages, is
bytes, a char each (`src/text.rs`), turned back into the bytes it stands for where it is
printed or shown. Nothing in it panics on what a file holds: a damaged file is an
`Error`, and a conversion stopped from the window is `Error::Cancelled`, which no step
takes for an error.

### The install crate

`install/` (the `mw2-install` crate) is the one reader of what a player's disc
and update hold, so that the files `cargo xtask` builds from, the files the
launcher installs and the executable the game checks at every start are read
the same way. The game and the launcher take it as a dependency; `xtask/`,
a workspace of its own, as a path dependency, which is why the crate uses
nothing but std.

| file | what |
|---|---|
| `crypto.rs` | AES-128 in CBC with a zero IV, to decrypt an executable, SHA-256, to know one, and SHA-1, which a patch's blocks are checked with |
| `xex.rs` | an XEX2's memory image, decrypted with the retail key and its basic compression undone (encryption none or normal, compression none or basic: all the disc and a patched executable use), and the header fields a wrong disc is told apart by: title id, media id and version, from the execution info |
| `xdvdfs.rs` | a disc image, or the folder a disc was extracted to: the files at its root, read by range or copied whole |
| `stfs.rs` | a title update's package, of the read-only kind (`LIVE`, `PIRS`): its files, with the folders above them |
| `patch.rs` | a title update's executable patch (`.xexp`) applied to the disc's executable: a port of XenonRecomp's patcher (MIT), which follows Xenia's |
| `lzx.rs` | the LZX decoder the patch is made of: a line-by-line port of libmspack's `lzxd.c` (LGPL 2.1, see the crate's `NOTICE.md`) |

A disc image's game partition starts at one of five offsets, depending on how
the disc was dumped (a full dump carries the video partition first); its volume
descriptor is sector 32 of it, and a folder is a binary tree of entries. Only
the root's files are listed: everything the title reads is there, and the one
folder a disc has beside them is the console's system update. A name that is
not one file in a folder (a separator, a drive's colon, `..`) is no disc's and
is skipped, since an install copies a file under the name the disc gives it.

A read-only package keeps one hash table for each group of 170 blocks, and a
second-level one every 0x70E4; a file's next block is in its entry of the
table. A console-signed package (`CON`) keeps two tables a group and lays its
blocks out differently, and is refused, as is one that names a file with a path.

A patch is an XEX of its own whose payload is records, each of which zeroes a
run of the executable, moves one, or decompresses one with LZX, the run it
replaces as the window's reference data. The first records rewrite the header;
the rest come in blocks, each checked by the SHA-1 the block before it holds,
and rewrite the image once it is decrypted and its compression undone. The
result is stored with neither, as an update leaves it on the console. A patch
is for one executable: the image key it holds, decrypted with the new header's
key, must be the executable's own, so another region's patch is refused
(the Polish and Russian updates on the discs the launcher installs) rather than
applied to bytes it was not made for; the French, German, Italian, Spanish and
USA/Europe ones apply to any of them. Both ports follow the C step by step and
make the same bytes as XenonRecomp's patcher for each of those, and refuse what
it refuses.

A damaged disc, package or executable is an error that says what is wrong,
never a panic: every read is checked against the data there is, a chain of
blocks is no longer than the package, an image no larger than the
console's memory, and a patch record or LZX match that would reach outside the
executable or the window is refused, as libmspack refuses a damaged stream.

### Updating itself

CHECK FOR UPDATES (`src/update.rs`, which the window and the terminal mode call)
looks only when the player asks. It fetches
GitHub's description of the newest published release
(`api.github.com/repos/.../releases/latest`), which has the release's tag and,
for each archive, its name, size, SHA-256 and address, and compares the tag
with its own. The workflow gives the build its tag
(`--release-tag v0.3.0`, the game's and the launcher's `build.rs`'s `MW2_RELEASE_TAG`); a build without
one has nothing to compare and the entry is off. The archive it wants is the
one for its system, `mw2-<tag>-<linux|windows>`. A launcher of a release up to
v0.7.x, built once per online service, wants `mw2-<tag>-<system>-<steam|lan>`,
which releases after v0.9.0 do not publish: it finds no archive of its name and
offers no update, so its player downloads a release by hand.

Choosing UPDATE TO downloads that archive into `update/` beside the launcher,
checks its SHA-256, unpacks it with the system's `tar` (Windows 10 and later
have one, and it reads a `.zip`), and swaps each file in: the one it replaces
is moved to `update/old/` first, and moved back if a later one fails. A
running program can be moved but not deleted, the launcher included, so
`update/` is removed by the next start, which the launcher makes itself.
That start is told so (`MW2_LAUNCHER_TAKES_OVER`), and waits up to five
seconds for the old one to end: a copy has one launcher window, and any other
start of the window brings the one open to the front and ends (`src/single.rs`;
an abstract socket named after the folder on Linux, a named mutex and event
on Windows). `--play` runs whatever else is open.
`game/` and `saves/` are not touched; a release built from another version of
the game shows UPDATE GAME as any install of another version does.

    mw2-launcher --upgrade

does the same from a terminal. `MW2_UPDATE_URL=<address>` names another
description of the same form: a mirror's, or a file as `file://` to try an
update without publishing one.

The multiplayer asks too, once a start, when its online service starts:

    mw2-launcher --newest

prints `newer <tag>` when a release newer than the launcher's own is out with a
build for its system, `current` when none is (and always for a build without a
tag), or `unknown` when GitHub could not be asked. What a look found is kept in
`cache/newest-release.txt`, beside the compiled shaders: the time of the look
and the newest tag with a build for this system. It
answers for a day; a CHECK FOR UPDATES writes it as well. The game reads the answer on a thread of its own and, with a
newer release out, refuses Find Game ([multiplayer.md](multiplayer.md#versions));
no answer, or none yet, refuses nothing.

### Reporting a bug

REPORT A BUG (`src/report.rs`) starts the campaign or the multiplayer with
`MW2_REPORT=1` and `MW2_LOG_FILE=reports/run.log`, and waits for it to end;
the title one starts from its menus writes on in the same log. In that mode
the game's log names the graphics driver and ends, at exit or at a fault, with
how the run performed (`src/runtime/report.rs`): the frame rate in play, how the
frame times spread, what was compiled in the middle of a draw, and where the
ring consumer's thread spent play. That last line says what holds a slow run
back: the thread itself when it is at work nearly all the time, the graphics
chip when much of that work is waiting for it, and the title's own threads or
the display when it is neither. Of the work, it also gives the share that went
on reading textures and on compiling at a draw.

Three more lines say whether the machine itself was short of something. Once a
second of play the report reads the processor time of the whole system, of
the process and of each thread the runtime registered (`crash::register_thread`
hands them to `report::thread_started`), and the free memory and the commit
charge (`platform::processor_load`, `thread_time`, `memory_state`). From them:
how busy the processor's threads were in play, and how much of that was the
game rather than other programs; the busiest of the game's threads, in % of
one processor thread, the rest being the driver's and the system's threads;
and the memory, with what the hardware keeps for itself (an integrated
graphics chip's share, on Windows), the least that was free in play and the
game's own peak. The reading is made once a second, on the ring consumer's
thread. A fourth line counts the memory watch's write faults and changes of page
protection a second of play (`src/runtime/gpu/memory_watch.rs`), and what the
changes cost, which is more on Windows than on Linux and more again with Memory
Integrity on. They are counted and timed only in this mode.

The launcher then writes `reports/mw2-report-<date>-<time>.txt`: the version,
the system, processor, memory, the memory modules the firmware lists (how many
of its places are filled, each one's size, type, speed and place, which names the
channel on most machines: built-in graphics read the system's memory, and one
module where two could be halves what they can read; Windows hands the table to
any program, and on Linux udev's record of it, `/run/udev/data/+dmi:id`, is
readable where the table is root's), whether Windows' Memory Integrity runs, whether
a laptop is on its battery, the power mode (Windows' best power efficiency,
balanced or best performance, the power plan and the energy saver; on Linux the
platform profile, the frequency governor and the energy preference; a laptop's
power limit is set in its firmware, where no system call reads it), graphics and
displays, the game's own summary,
what `vulkaninfo --summary` says of the drivers and devices where the system has
it (vulkan-tools on Linux, `System32`'s on Windows, never one beside the
launcher): asked when the run starts, so that the report does not wait on it,
stopped and left out if it has not ended within ten seconds, without the lines
naming one card (its UUIDs) and with only the folders taken out, since its
versions read as addresses to the log's scrub; and the log. An issue is public, so the log first loses the player's name, IP
addresses, the session keys of a `connect` line, account numbers, other
players' names, and the game's and the home folder's paths; the log as the
game wrote it is deleted. GitHub's new-issue page is opened with the same
description filled in, in place of the text an issue written by hand starts
with (`.github/ISSUE_TEMPLATE/issue.md`, which sends people to the launcher), and
the folder with the file beside it: the launcher
has no account to file an issue with and a page cannot be handed a file, so
the player drags it in.

The game ends cleanly when it is told to from outside, so its summary is
written. The launcher may be ended along with it (Steam's "Exit game", the
only way out on a Steam Deck in Gaming Mode): the log is then still there,
and the next start of the launcher asks whether to send it: YES makes the
report from it, NO deletes it.

## Windows

`cargo xtask build --windows --title mp --release --llvm-mingw <dir>` produces
`build-win-mp-release/mw2.exe`: cargo builds for `x86_64-pc-windows-gnullvm`, with
llvm-mingw's clang as the linker, against the UCRT, and
SDL built with `cmake/sdl-mingw-w64.cmake` as its toolchain. XenonRecomp itself is built
with the host's clang-18. The executable needs nothing beside it:

- Rust's runtime, its unwinder and threads are linked statically;
- `vulkan-1.dll` comes with the GPU driver, so `shaders/build.rs` makes an import
  library of the one entry ash links, `vkGetInstanceProcAddr`, with llvm-mingw's
  `dlltool`, for the game, the launcher and `translate-shader`;
- the executable asks for 16 MB thread stacks (Linux gives 8 MB), since the
  recompiled code nests deeply on the host stack;
- a release build is a windowed program (`-mwindows`) that attaches to the
  terminal it was started from, if any.

It needs Windows 10 1803 or later, for the placeholder mapping of guest memory.

## Release workflow

`.github/workflows/release.yml` runs by hand from the Actions tab with a version
tag. It builds both titles of title update 6 for Linux (Ubuntu 22.04,
so the binaries need glibc 2.35 at most) and for Windows (cross-compiled on
Ubuntu with llvm-mingw),
the campaign's build with the launcher and the multiplayer's with the game
alone (`--targets`). It then packages `mw2-sp` and
`mw2-mp` with the README per platform,
and drafts a GitHub Release. A third job builds the relay's image
([relay.md](relay.md)) for amd64 and pushes it to
`ghcr.io/<owner>/mw2-relay:<tag>` with the workflow's own token. The release's
`mw2-tools-<tag>.zip` holds the relay and `map-port` for Linux and Windows, with
`playlists.info`, the licence and their notices: the Linux relay is the image's
static binary, the rest are built by the job of their system. The registry makes a new package private: it is
made public once, in the package's settings on GitHub. The two executables come from a
private repository named by the secret `ASSET_REPO`, read with
`ASSET_REPO_TOKEN`, which holds `default.xex` and `default_mp.xex` at its root
and the update's two patches and three fastfiles under `title-updates/TU6/`.
It packages `mw2-launcher` with them, and the fonts' licence.

## Layout

| path | what |
|---|---|
| `xtask/` | the whole build (`cargo xtask`) |
| `Cargo.toml`, `build.rs`, `src/` | the executable |
| `shaders/` | the shaders crate the game and the launcher share ([The renderer](#the-renderer)) |
| `install/` | what the game, the launcher and `cargo xtask` read the disc, the update and the executables with, and apply the update's patches with ([The install crate](#the-install-crate)); its LZX decoder is LGPL 2.1 and its patcher MIT, see its `NOTICE.md` |
| `zone/` | the reader of the game's fastfiles, for the shaders the compile pass builds ([The zone crate](#the-zone-crate)); the zone definitions (`defs/`, `defs_pc/`), GPL v3, see their `NOTICE.md` |
| `mapport/` | the map converter, the launcher's custom maps' ([The map converter](#the-map-converter)); GPL v3, see its `NOTICE.md` |
| `XenonRecomp-rs/` | the recompiler, a submodule |
| `cmake/` | SDL's toolchain files for `sdl3-sys`, Linux's and llvm-mingw's |
| `config/MW2.toml`, `config/MW2MP.toml` | recompiler config, campaign and multiplayer; `*.tu0.toml` for the disc version |
| `ppc_rs/`, `ppc_mp_rs/` | generated Rust and the kernel stubs (`kernel_stubs.rs`) (gitignored) |
| `src/` | the host runtime ([The runtime](#the-runtime)) |
| `tools/` | generators, reverse-engineering scripts, capture helpers |
| `tools/routes/` | recorded walks and flights for `MW2_WALK_PATH` and `MW2_FLY_PATH` |
| `launcher/` | the launcher, a cargo binary: install, starting the game, custom maps ([The launcher](#the-launcher)) |
| `assets/icons/` | the game's and the launcher's icons, made by `tools/icons.py` ([The launcher](#the-launcher)) |
| `assets/fonts/` | the fonts of the launcher and the system's screens (Barlow), and Aldrich for the README's title and tiles; SIL Open Font License |
| `relay/` | the relay server for NETWORK SERVER, and its Dockerfile ([relay.md](relay.md)) |
| `docs/` | this documentation |

### The runtime

| path | what |
|---|---|
| `src/runtime/run.rs` | the run: reserves the guest space, loads the image, starts the title, ends the run |
| `src/guest.rs`, `src/runtime/guest_memory.rs` | guest pointers, big-endian values, the address space |
| `src/env.rs`, `src/log.rs`, `src/runtime/settings.rs` | the switch readers, the log, the `.env` file |
| `src/runtime/platform.rs`, `windows.rs` | what Linux and Windows spell differently |
| `src/title.rs` | the guest addresses of `src/title.toml` for this build |
| `src/title.toml` | the guest addresses the runtime names, per executable; read by `build.rs` and `cargo xtask` with `xtask/src/title_table.rs` |
| `src/runtime/install/` | a player's start: the executable check (on the `install` crate), the hand-over to the launcher |
| `src/runtime/kernel/` | kernel and XAM imports: memory, objects and waits, threads, files, content and profile, input, networking, video, audio and the XMA decoder's contexts |
| `src/runtime/online/` | the online services (`lan`, `server`, `steam`), chosen as the game starts |
| `src/runtime/gpu/` | the command processor: ring and PM4 packets, interrupts, D3D9's command-buffer arena, texture fetch and tiling, the write watch, the image pool's block copy |
| `src/runtime/gpu/vulkan/` | the Vulkan renderer: draws, targets, resolves, frames, pipelines and pipeline libraries, the texture cache, the recorder thread, the display table, the presenter window, its backdrop, the GPU's busy time and RenderDoc capture |
| `shaders/` | the crate the game shares with the launcher: the shader translator (`src/shader/`, [shaders.md](shaders.md)), the device and pipeline layout (`src/pipeline.rs`), a shader's build (`src/shader_build.rs`) and the compile pass's marker (`src/marker.rs`); the `translate-shader` tool (`translate_shader.rs`): the translator against a real driver, without the game; `evaluate.py` runs the translator's SPIR-V against Xenia's results (with `evaluate_dump.rs`) |
| `wmapro/` | the XMA frame decoder, a port of FFmpeg's, which the game and the launcher's menu sounds share; LGPL 2.1 or later, see its `NOTICE.md` ([audio.md](audio.md)) |
| `src/runtime/screen.rs`, `signin.rs`, `friends.rs`, `guide.rs`, `marketplace.rs` | the system's screens over the title |
| `src/runtime/console.rs` | the scripted console: commands into the title's command buffer |
| `src/runtime/mods.rs` | `MW2_MODS`: the mods that are on, their settings and the fingerprint copies online must share ([mods.md](mods.md)) |
| `src/runtime/notice.rs` | the notice along the bottom of the screen at a start with mods enabled ([mods.md](mods.md#online)) |
| `src/runtime/player.rs` | the headless walker and route recorder |
| `src/runtime/shadow_resolution.rs` | which depth surface the title made for its shadow maps, for `MW2_SHADOW_SCALE` |
| `src/runtime/render_size.rs` | `MW2_RENDER`: the title's frame and scene sizes, the picture's shape, and 16:9 pictures covering another shape |
| `src/runtime/stutters.rs`, `pacing_trace.rs` | the stutter detector and the frame pacing timeline |
| `src/runtime/report.rs` | `MW2_REPORT=1`: the driver's name and a run's performance summary, for a bug report; the GPU's own busy time comes from `src/runtime/gpu/vulkan/gpu_time.rs` |
| `src/runtime/crash.rs`, `watchpoint.rs` | the fault handler, the write watchpoint |
| `src/hooks/` | hooks into the title: print and error paths (`engine_log.rs`, `com_error.rs`), spin waits (`predicate_waits.rs`), D3D9 (`d3d_hooks.rs`, `shader_preload.rs`, `image_move.rs`), a pass's surface lists drawn in two calls (`draw_stream_resume.rs`), `MW2_FOV` (`field_of_view.rs`), `MW2_ANISOTROPY` (`texture_filtering.rs`), `MW2_RENDER` (`render_size.rs`), custom maps (`unsigned_fastfiles.rs`, `custom_map_list.rs`), mods' settings (`mods.rs`), scripts and the functions they call (`mod_scripts.rs`, `script_functions.rs`, `bots.rs`, which follow CoD Xe: `NOTICE.md`), the network version (`network_version.rs`, and Spec Ops' co-op's, `coop_version.rs`), and the security fixes ([security.md](security.md)) |
| `src/runtime/gpu/stream_capture.rs`, `src/runtime/gpu_replay.rs` | the GPU capture and its replay (diagnostics) |

### Tools

The tools are `cargo xtask` commands (`xtask/`: Rust's standard library and `install/`'s inflate, no crate); each
lists its own when run without one.

| command | what |
|---|---|
| `cargo xtask run <scenario>` | the game run as a check or a measurement, in a memory scope, the kernel log read for GPU faults (`xtask/src/run.rs`, `online.rs`; `cargo xtask run` lists the scenarios): `guarded` (how a script or an agent runs it, as `replay-diff` does), `flight` and `tour` (A/B numbers, [performance.md](performance.md)), `replay-diff` (a GPU capture replayed by two executables and compared, [rendering.md](rendering.md)), `profile` (perf on the ring's consumer), `wine-level`, `flash-hunt`, and copies on one machine: `relay up`, `relay-find`, `lan-private`, `steam-two`, `fake-host` |
| `cargo xtask report <kind>` | what a run left, read (`xtask/src/report.rs`): a flash hunt's marks (`flash-hunt`) and the marked frame's draws against its neighbours' (`flash-draws`), a thread's waits from `MW2_TRACE_PACING` (`pacing-waits`), the leaves under a function in `perf script` (`perf-under`), and `sampler/`'s profiles (`samples`, `samples-libs`) |
| `cargo xtask image <question>` | questions about a title's guest image (`xtask/src/image.rs`; `cargo xtask image` lists them): its XEX's headers, the functions in a range, a function's callers and callees, the entry points into a range, the code that makes an address, the strings a range of code names, a recompiled function's PowerPC instructions, the other executable's copy of a function (`twin`, [multiplayer.md](multiplayer.md)), and the extents of jump-table functions for `config/MW2*.toml` (`bounds`) |
| `cargo xtask shaders <question>` | shader microcode offline (`xtask/src/shaders.rs`): every program out of the fastfiles (`extract`), one disassembled (`show`), and which opcodes and features a folder of them uses (`survey`) ([shaders.md](shaders.md)) |
| `cargo xtask renderdoc <what>` | RenderDoc around the game and Xenia (`xtask/src/renderdoc.rs`): captures by hand from this runtime (`capture`, F10) or from Xenia (`xenia`, F12), and an analysis script run in qrenderdoc that is closed afterwards whatever the script does (`script`), the only way to run one |
| `cargo xtask close-window [--net] <id>` | closes a window as its close button does, so that the game ends cleanly and writes its reports (`--net` asks the window manager, for a game under Wine), speaking X's protocol over its socket (`xtask/src/x11.rs`) |
| `cargo xtask make <file>` | the committed files made from outside the repository: `steam-emblem` (`launcher/icon/steam_emblem.rs`) and `playerdata-layout` (`launcher/src/playerdata_layout.rs`, [saves.md](saves.md)) |

What stays in `tools/` needs what xtask does not have: a picture library, the kernel's
uinput, or a library preloaded into the game.

| path | what |
|---|---|
| `rd_thumbs.sh` | the picture from every `.rdc` as a PNG, plus a contact sheet |
| `sampler/` | `sampler.c`, an `LD_PRELOAD` profiler for when perf is refused |
| `padwalk.py` | walks a release build along a recorded route with a virtual controller ([performance.md](performance.md)) |
| `icons.py`, `readme_art.py` | the icons and the README's art ([The launcher](#the-launcher)) |
| `routes/` | the recorded routes and flights the runs replay |

### Docs

| file | what |
|---|---|
| [building.md](building.md) | this page |
| [runtime.md](runtime.md) | how the runtime stands in for the console |
| [switches.md](switches.md) | every `MW2_*` switch |
| [d3d9-seam.md](d3d9-seam.md) | where the title meets the GPU: the statically linked D3D9, the ring, the flip handshake |
| [shaders.md](shaders.md) | Xenos microcode translated to SPIR-V |
| [textures.md](textures.md) | fetch constants, tiling, upload and invalidation |
| [rendering.md](rendering.md) | render targets, resolves, pipeline state, gamma and MSAA |
| [gameplay.md](gameplay.md) | getting from the menu into a level |
| [mods.md](mods.md) | mods: settings run after the startup configs, files in place of the game's |
| [multiplayer.md](multiplayer.md) | the multiplayer executable and the online services |
| [relay.md](relay.md) | running a server for NETWORK SERVER, and its protocol |
| [audio.md](audio.md) | the audio driver and the XMA decoder |
| [saves.md](saves.md) | content packages, saved games and the profile |
| [performance.md](performance.md) | what each optimisation gains, how it was measured, and the ones not used |

## Local changes to XenonRecomp

These are in [XenonRecomp-rs](https://github.com/PaulCombal/XenonRecomp-rs), the
fork the `XenonRecomp-rs/` submodule holds:

- **`XenonRecomp/recompiler.cpp`**
  - Instructions MW2 uses that upstream's recompiler does not handle: load/store update
    forms (`lhzu`, `lhau`, `lfsu`, `lfdu`, `sthu`, `stfsu`, `stfdu`, `stbux`,
    `lbzux`, `lhzux`, `lwzux`, `ldux`, `lfsux`, `sthux`, `stdux`), `lhbrx`,
    `dcbst` (no-op), `bdzf`, `eqv`, `addc`, `addme`, `subfze`, `mulhdu`,
    `frsqrte`, `vsubuws`, `vpkswss`/`vpkswss128`, `vcfpuxws128`, `vsel128`.
  - `vpkd3d128`/`vupkd3d128`: the 10-10-10-2 signed normalised format (x in the
    low bits, w unsigned in the top two), and `float16_2` packing.
  - A jump table switches on the low 32 bits of the index register: the guard
    ahead of it is `cmplwi`, and the high half may hold other bits.
  - A jump table's `default:` returns instead of `__builtin_unreachable()`, which
    lets the compiler drop the bounds check.
  - `mftb` reads `PPC_QUERY_TIMEBASE()`, a 50 MHz counter the runtime supplies,
    instead of `__rdtsc()`.
- **`XenonRecomp/register_flow.cpp`** (new), with `recompiler.cpp` and
  `recompiler.h`: the configs turn the `*_as_local` options on, so registers
  are host locals, which the host compiler keeps in host registers, instead of
  fields of `PPCContext` that every instruction loads and stores. A local
  belongs to one function, which is only correct while no value crosses a call
  in a register that becomes one, and MSVC's output does not always keep to
  the calling convention: `__chkstk` takes its size in r12, exception handler
  funclets take their parent's frame in r12 and read its non-volatile
  registers, a function `setjmp` returns to twice resumes with the registers
  the host `longjmp` restores from the context, and XenonAnalyse splits a few
  functions in two that share registers. `register_flow.cpp` finds those
  functions by data flow over every instruction, with what each reads and
  writes taken from what `recompiler.cpp` emits for it, and what a call reads
  and writes from the callee, to a fixed point over the call graph. They keep
  every register in the context (about 140 of 28,000 in each executable; the
  recompiler prints the count and why), and so do the register save/restore
  helpers, which the other functions skip. `PPCContext` keeps every register:
  the `PPC_CONFIG_*_AS_LOCAL` defines are not emitted.
- **`XenonAnalyse/main.cpp`**: jump-table patterns for XDK 8276's instruction
  order, which schedules the index shift between the `lis` and the `addi`; the
  table and base address pairs are located by opcode rather than fixed offset,
  and `nop` padding inside a pattern is skipped.
- **`XenonAnalyse/function.cpp`**: a `bclr` ends a function only when its BO
  ignores both the condition and the counter. `bdzlr` tests the counter, and
  treating it as a return cuts `memset` short.
- **`XenonUtils/ppc_context.h`**: `simde_mm_vctuxs` (float to unsigned word with
  saturation), and the `PPC_QUERY_TIMEBASE` declaration.
