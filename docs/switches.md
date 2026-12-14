# Switches

The runtime is configured through `MW2_*` environment variables. A flag is on
when set to anything but empty or `0` (`src/env.rs`).

## The settings file

A file named `.env` beside the executables (in the current directory for a
development run) holds switches as `NAME=value`, one a line. The runtime reads
it first thing (`src/runtime/settings.rs`) and sets each `MW2_` switch the
environment does not already have, so a variable given on the command line
decides. The launcher writes its own settings there (FULLSCREEN is
`MW2_FULLSCREEN`, ASPECT RATIO and RESOLUTION are `MW2_RENDER` and `MW2_SCALE`, STRETCH is `MW2_STRETCH`, ANTIALIASING is `MW2_MSAA` or
`MW2_NO_MSAA`, ANISOTROPY is `MW2_ANISOTROPY`, SHADOWS is `MW2_SHADOW_SCALE`, FPS LIMIT is `MW2_FPS_LIMIT`, FOV is `MW2_FOV`, VOICE CHAT is `MW2_VOICE`, MICROPHONE is `MW2_VOICE_DEVICE`, CUSTOM MAPS is `MW2_CUSTOM_MAPS`) and keeps the other lines. When the
file has no `MW2_FPS_LIMIT`, the launcher writes the screen's refresh rate as
it opens (60 for a 60 Hz screen, which is the console's pacing). `MW2_LAUNCHER_SOUNDS=0`, written there
by hand, keeps the launcher's own menus silent. `MW2_PC_GAME=<folder>` is the PC game's folder, whose
pictures and sounds ADD MAP gives a converted map (MAPS → PC GAME chooses it). When `.env` has no such line,
the launcher looks for Steam's copy once a run and writes the line when it finds one; an empty
`MW2_PC_GAME=` says there is none. The environment's value decides over the file's
([maps.md](maps.md#inputs)).

Switches marked **R** are read by every build. The rest are diagnostic: a build
without diagnostics (`cargo xtask build --release`) treats
them as unset whatever the environment says, and also drops the keys `F5`, `F7`,
`F9`, `F10` and `F11`, `kill -USR2` and the end-of-run reports.

## Running

| switch | | effect |
|---|---|---|
| `MW2_WINDOW=0\|1` | R | the window, which every build opens; `MW2_WINDOW=0` keeps it shut, for a headless run. Closing it ends the run as `MW2_RUN_SECONDS` does, with the reports. The frame keeps its proportions in any window shape |
| `MW2_FULLSCREEN=1` | R | starts fullscreen, borderless at the desktop's resolution. `F8` toggles it |
| `MW2_STRETCH=1` | R | the frame fills the window or screen whatever their shapes, instead of keeping its proportions between black bars: for a TV that shows a widescreen signal at 4:3, with a 4:3 frame (`MW2_RENDER`) |
| `MW2_LOG_FILE=<path>` | R | writes the log there, creating its folder. The log goes to stderr, so `> file` does not catch it. A title started from the other one's menus writes on in the same file |
| `MW2_REPORT=1` | R | what a bug report needs, as the launcher's REPORT A BUG sets it: the log names the graphics driver and ends with the run's frame rate, frame time spread, what was compiled at a draw, how much of the time the graphics chip was at work by its own clock (a timestamp pair around every submission), and the processor and memory in play: how busy, how much of it this game's and which threads, how much memory was free, what the memory watch's protection changes cost ([building.md](building.md)) |
| `MW2_LOG_TIME=1` | | stamps every log line with the time since start |
| `MW2_CONSOLE="30:map af_caves;45:god"` | R | queues commands into the title's console command buffer at the given wall-clock seconds; see [gameplay.md](gameplay.md) |
| `MW2_CUSTOM_MAPS=1` | R | the multiplayer loads fastfiles nobody signed: a map converted from the PC game. Off, it refuses them as the console does, and the launcher's shader pass reads only the game's own fastfiles ([gameplay.md](gameplay.md)) |
| `MW2_MODS=<folder>[:sp\|:mp],...` | R | the mods to load, folders in `mods/` beside the game folder, each for the campaign (`:sp`), the multiplayer (`:mp`) or both (no suffix); a later one decides over an earlier one. A mod's `sp.cfg` or `mp.cfg` runs after the title's startup configs, and its other files stand in for the game's of the same name ([mods.md](mods.md)) |
| `MW2_NET_LINK=0\|1` | R | whether the Ethernet link is reported up. Default down for the campaign, up for the multiplayer, which starts no match without one |
| `MW2_NO_AUDIO=1` | R | opens no playback device; the mixer and decoder still run ([audio.md](audio.md)) |
| `MW2_RUN_SECONDS=<n>` | | reports and exits after n seconds |
| `MW2_WATCHDOG=<seconds>` | | when it fires: the `MW2_DUMP` blocks, what every guest thread is blocked on (handle and caller) or spinning on, and every thread's backtrace, which is the guest call stack; then exits |
| `kill -USR2 <pid>` | | every thread's stack, as the watchdog prints them, and the run continues (Linux). Sent a few times, it tells a stuck thread from a looping one |
| `MW2_INPUT_SCRIPT="20:start,26:a"` | | presses pad inputs at wall-clock seconds. An entry names a button (`a b x y lb rb start back up down left right lthumb rthumb`), a trigger (`lt`, `rt`) or a stick direction (`lx+ lx- ly+ ly- rx+ rx- ry+ ry-`), with an optional hold time: `"40:lt:25"` holds the left trigger 25 s. Default hold 0.2 s. A name ending in `@2`, `@3` or `@4` is that player's controller, which the script then stands in for: `"5:a@2"`. `guide` is the Guide button, which opens the sign-in screen |

## Online

Read by every build; see [multiplayer.md](multiplayer.md).

| switch | effect |
|---|---|
| `MW2_NETWORK=none\|lan\|server\|steam` | the online service; `none` (default) keeps system link on this machine, `steam` is lan when Steam is not running. The launcher's NETWORK entry sets it |
| `MW2_SERVER=<host>[:<port>]` | server: the relay's address (port 3074 when none is given) |
| `MW2_SERVER_PASSWORD=<text>` | server: the password the relay asks for |
| `MW2_NAME=<name>` | lan and server: the player's name, instead of his profile's; the name of the first profile when it is made |
| `MW2_LAN_PORT=<port>` | lan: the shared broadcast port (3074); lan and server: each copy's own port is the first free one above it |
| `MW2_LAN_JOIN=<name>` | lan and server: joins that player's party or lobby when it is seen |
| `MW2_LAN_ACCEPT=1` | lan and server, diagnostics builds only: accepts every invitation at once, for runs nobody is at the controls of; a player accepts one from the guide |
| `MW2_STEAM_APPID=<id>` | steam: the app id to run as (480, Spacewar) |
| `MW2_STEAM_ROOT=<path>` | steam: the Steam install to use, when it is not found or several are running |
| `MW2_TRACE_ONLINE=1` | every datagram through the service (diagnostic) |
| `MW2_VOICE=off\|open\|push` | voice chat's microphone ([multiplayer.md](multiplayer.md#voice-chat)): `off` (default) opens none, `open` is the console's open microphone, `push` talks while T is held in the game's window. The launcher's VOICE CHAT entry sets it in the settings file |
| `MW2_VOICE_DEVICE=<name>` | the recording device voice chat opens, by the name SDL gives it; the default one when unset or when no device has that name now. The launcher's MICROPHONE entry sets it in the settings file |
| `MW2_VOICE_FILE=<file>` | diagnostics builds only: raw 16 kHz mono 16-bit little-endian samples, looped, stand in for the microphone when `MW2_VOICE` is `open` or `push` |

## Moving the player

Diagnostic. The multiplayer refuses `setviewpos`, so a spot is reached by
walking to it.

| switch | effect |
|---|---|
| `MW2_WALK_TO="x,y[,radius[,yaw]]"` | walks to a point and holds there, facing the yaw given or turning slowly; reports the closest approach and how often it got itself unstuck |
| `MW2_WALK_PATH=<file>[,<file>...]` | walks a recorded route (`x y z yaw pitch` per line), looking where the player looked; with several, the one starting nearest the spawn. A line `left x y z yaw pitch` or `fire x y z yaw pitch` goes to the spot, turns to the aim, and presses d-pad left or the right trigger there |
| `MW2_TEAM_UP=1\|2` | on the team selection, taps Up that many times before choosing, instead of Auto-assign, so a run spawns on the same side every time |
| `MW2_WALK_REACH=<units>` | how near a route's point the walk has to come before heading for the next: 24 for a point recorded with its view, 140 for a route whose points stop at yaw |
| `MW2_WALK_PAUSE=<seconds>` | stands still at every corner of the route |
| `MW2_QUIT_AFTER_ARRIVAL=<seconds>` | ends the run that long after the walk arrives, or after it stops getting nearer for `MW2_QUIT_IF_STUCK` seconds (45) |
| `MW2_RECORD_FLIGHT=<file>` | writes where the camera is and when, twenty times a second, as a flight for `MW2_FLY_PATH`; noclip and all |
| `MW2_FLY_PATH=<file>` | replays a recorded flight by placing the camera with `setviewpos`, at the same moments counted from the first frame with a player; campaign only, and `MW2_QUIT_AFTER_ARRIVAL` counts from its end |
| `MW2_RECORD_PATH=<file>` | writes where the player goes as a route for `MW2_WALK_PATH`, a point every `MW2_RECORD_SPACING` units (110), with d-pad left and right-trigger presses and their aim |
| `MW2_F5=<command>` | with the window open, `F5` runs that console command: `MW2_F5=noclip` after `devmap`, to fly once a level's opening is behind |
| `MW2_TRACE_VIEWPOS=1` | logs where the player stands once a second |
| `F9` | with the window open and `MW2_ENGINE_LOG=1`: runs the title's `viewpos` and logs the position, whose five numbers `setviewpos x y z yaw pitch` takes in single player |

A release build has none of these. `tools/padwalk.py` walks a route there from
outside the game, which runs unchanged as its child (Linux only; not through a Flatpak
Steam, which forks the game elsewhere):

    MW2_CONSOLE="3:map mp_afghan" systemd-run --user --scope -p MemoryMax=6G \
        tools/padwalk.py --route tools/routes/route.txt,tools/routes/route2.txt \
        --title mp --team-up 1 --quit-after-arrival 5 -- out/<build>/mw2 mw2/default_mp.pe mw2/game

It makes a controller through the kernel's `uinput` (write access to `/dev/uinput`
needed), under a test id no real device has, and the game is shown that controller alone
(`SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT`), so a physical one plugged in is left out.
It reads the player's position through `/proc/<pid>/mem`: the guest memory starts
0xA0000000 below the first mapping of `mw2-physical`, the shared memory object
`src/runtime/guest_memory.rs` places there, so a stripped executable will do, and the
addresses are those of `src/title.toml`. It steers as `MW2_WALK_PATH` does, with
`--team-up`, `--reach`, `--quit-after-arrival` and `--quit-if-stuck` for the switches of
the same names, and ends the game with SIGINT, which the game takes as its window
closed. One difference: a menu is told by the position not moving in x and y alone, as
the title writes the height twice a frame and a read from outside sees both values.

## The guest

| switch | effect |
|---|---|
| `MW2_ENGINE_LOG=1` | the title's own `Com_Printf` output in the log |
| `MW2_TRACE_ERRORS=1` | the guest call stack under every `Com_Error`; one wrapper raises every error, so the message alone does not say where it came from |
| `MW2_TRACE_CBUF=1` | every command queued to the title's console, which shows what a menu runs |
| `MW2_TRACE_FILES=1` | every file opened, read and written. The files asked for and not found are listed at exit regardless |
| `MW2_TRACE_XMA=1` | every XMA decoder kick with its buffers |
| `MW2_DUMP=<hex>[:words][,...]` | blocks of guest memory to print when the watchdog fires (16 words by default) |
| `MW2_WATCH=<hex>[:bytes]` | a write watchpoint (Linux): the page is made read-only, and every guest write into the range is reported with its call stack and thread, up to `MW2_WATCH_REPORTS` (20); the command processor's writes there are reported too. It logs when it gives up on a busy page |

## The command stream

| switch | effect |
|---|---|
| `MW2_DUMP_SHADERS=<dir>` | every distinct shader's microcode, for `cargo xtask shaders show` and `translate-shader`; and the built-in shaders as SPIR-V, for `spirv-val`: the window's backdrop (`builtin_backdrop_vertex.spv`, `builtin_backdrop_pixel.spv`), the display's colour table (`builtin_display_table.spv`) and the drawn depth resolve's (`builtin_drawn_resolve_cover_vertex.spv`, `builtin_drawn_resolve_fetch_depth.spv`), each when it is first made |
| `MW2_DUMP_TEXTURES=<dir>` | every distinct bound texture, untiled, as PNM with each mip level, its fetch constant logged. A volume's guest bytes are written too; `MW2_DUMP_TEXTURES_AFTER=<seconds>` starts later, since a streamed texture is empty at its first bind |
| `MW2_CHECK_TEXTURE_WATCH=1` | every answer the texture cache's memo of the write watch gives without walking the texture's pages ([textures.md](textures.md)) is followed by the walk, and a disagreement whose groups' counts have not moved is logged |
| `MW2_CHECK_TEXTURE_PARTS=1` | every re-read in parts ([textures.md](textures.md#read-again-in-parts)) is followed by a whole read: the report counts the parts whose bytes differ with none of their pages written since (missed by the watch; each logged), those written after their read, and the bytes the copy's regions put elsewhere than the parts' bytes say, worked out from the regions as the Vulkan specification addresses a copy |
| `MW2_COUNT_PAST_ROWS=1` | the report counts the texture changes caught only past each level's whole rows (a tiled slice under 4 KB, a 1D tail): bytes the reader reads that whole rows' extents leave out, which the write watch and signature cover ([textures.md](textures.md)), zero included, so a run shows the switch was on; off by default, as it signs most new textures a second time while they are read |
| end-of-run reports | packets by opcode and register runs by window and length, frame times, draws and presents per second, arena copies with the census of what they were (constants by kind, why a fetch block or a vertex window was copied, vertex bytes an earlier draw of the frame copied), draws per render target, texture and shader work |

## Drawing

| switch | | effect |
|---|---|---|
| `MW2_SCALE=<2 to 4>` | R | draws every surface that many times wider and taller than the title's: a 2560x1440 or 3840x2160 frame from the console's 1280x720, a 5120x1440 one at 4 from a 32:9 1280x360. The launcher's RESOLUTION entry sets it in the settings file ([rendering.md](rendering.md#resolution-scale)) |
| `MW2_RENDER=<w>x<h>` | R | the frame the title draws, in place of the console's 1280x720, and so the picture's shape: 960x600 is 16:10, 640x480 4:3, 1280x540 21:9, 1280x360 32:9. 640x360 to 1280x800, a whole number of 16 pixels wide and 4 tall. The launcher's ASPECT RATIO and RESOLUTION entries set it in the settings file, with `MW2_SCALE` ([rendering.md](rendering.md#the-titles-frame-and-the-pictures-shape)) |
| `MW2_FPS_LIMIT=<n>` | R | how many frames a second the title draws at most. Unset or 60 is the console's pacing, a frame at every blank. Any other number takes the title off the blank, with that number as its own limiter's; 0 is no limit. The limiter counts whole milliseconds a frame, so 120 gives 125 and 144 gives 166. The launcher's FPS LIMIT entry sets it in the settings file ([rendering.md](rendering.md#more-than-60-frames-a-second)) |
| `MW2_FOV=<degrees>` | R | the field of view, 65 (the console's) to 120, counted as the title's `cg_fov` is: the width of a 4:3 picture, so 65 is 81 degrees across the 16:9 one and 90 is 106. It scales every view the title draws, a weapon's sight included, and leaves the title's own settings to its scripts. The launcher's FOV entry sets it in the settings file ([gameplay.md](gameplay.md#field-of-view)) |
| `MW2_MSAA=<n>` | R | draws every surface the title multisamples at n samples, rounded down to what the device offers |
| `MW2_NO_MSAA=1` | R | draws the title's 2x and 4x surfaces at one sample |
| `MW2_SHADOW_SCALE=<2 to 4>` | R | draws the sun's and the spots' shadow maps that many times wider and taller than the title's 1024x2048 and 512x2048, and never smaller than `MW2_SCALE` draws them. The launcher's SHADOWS entry sets it in the settings file ([rendering.md](rendering.md#the-shadow-maps-scale)) |
| `MW2_ANISOTROPY=<2, 4, 8 or 16>` | R | the anisotropic filtering every mipmapped texture gets at least: the title's `r_texFilterAnisoMin`, the PC game's setting, registered with it as its default. Unset or 1 is the console's, 1:1 to 4:1 as each material asks. The launcher's ANISOTROPY entry sets it in the settings file ([rendering.md](rendering.md#anisotropic-filtering)) |
| `MW2_ARENA_MB=<n>` | R | the upload arena for constants, vertices and indices, shared by the frame slots (512) |
| `MW2_TEXTURE_BUDGET_MB=<n>` | R | the texture cache's budget, past which it lets go of what has not been bound lately, even textures whose memory is unchanged (default half the device-local memory, within 256 MB to 2 GB) |
| `MW2_PIPELINE_CACHE=<file>` | R | keeps the driver's compiled pipelines across runs, in place of a player's `cache/pipelines.bin` or `pipelines-scaled.bin` |
| `MW2_SHADER_CACHE=<file>` | R | records every pipeline a run needed and builds them at the next start-up |
| `MW2_NO_PIPELINE_LIBRARIES=1` | R | builds each pipeline whole at its first draw instead of linking it from shaders compiled at load ([rendering.md](rendering.md)) |
| `MW2_TRACE_SHADER_LOADS=1` | | each shader handed over at load (a pixel shader as it is made, a vertex shader once D3D binds it: "made" and "bound"), each distinct shader the command stream loads (an `IM_LOAD_IMMEDIATE` at address 0), and each the renderer builds at a draw ("shader drawn"), with its hash |
| `MW2_SHADERS_COMPILED_FOR=<id>` | R | set by the launcher on a game it starts: the device the shaders were compiled for. A player's start that still finds them not fitting on that device says so and plays on, instead of starting the launcher again ([rendering.md](rendering.md#every-shader-compiled-before-play)) |
| `MW2_TRACE_DRAWS=<n>` | | describes n draw packets in full; `MW2_TRACE_DRAWS_AFTER=<presents>` starts later |
| `MW2_TRACE_FRAME=<n>` | | narrates n frames' render targets and resolves |
| `MW2_TRACE_RENDER_AFTER=<frames>` | | where the traces below start, unless the walk arrives first |
| `MW2_TRACE_PASSES=<n>` | | a frame's passes in order: target, colour mask, depth state, scissor |
| `MW2_TRACE_SHADER_VERTS=<hex>[,...]` | | for draws with those shaders: the first float constants, the fetch constants and the vertices they name |
| `MW2_RENDER=0` | | executes and counts the stream but draws nothing |
| `MW2_ONLY_SHADER=<hex>[,...]`, `MW2_SKIP_SHADER=<hex>[,...]` | | draws only, or all but, the draws using those shaders |
| `MW2_NO_CULL=1`, `MW2_NO_DEPTH_TEST=1` | | take culling or the depth test out of every pipeline |
| `MW2_NO_SHADOW=1` | | no shadow of guest memory: every draw copies its vertex data into the arena |
| `MW2_STORAGE_RANGE=<bytes>` | | takes the device's `maxStorageBufferRange` as at most that, and no less than Vulkan's 128 MB: the arena and the shadow of guest memory are fitted within it as on a device that reaches no further ([rendering.md](rendering.md#the-shadow-of-guest-memory)) |
| `MW2_RECORD_THREAD=0` | | makes the Vulkan calls on the ring consumer instead of the recorder thread |
| `MW2_IN_PLACE=0` | R | draws the sun's shadow cascades into EDRAM and copies them out, as the console does, instead of straight into the shadow map texture ([performance.md](performance.md)) |
| `MW2_FUSED_PRESENT=0` | | blits the front buffer into the presented image and then runs the display colour table over it, in two passes, instead of one compute pass doing both ([rendering.md](rendering.md#resolves), [performance.md](performance.md)) |
| `MW2_COPY_THREAD=1` | R | makes the vertex copies into the frame arena on a thread of their own instead of the ring consumer ([rendering.md](rendering.md#the-copy-thread)) |
| `MW2_TIME_RENDER=1` | | where the ring consumer's time goes, and how long it waits on the GPU |
| `MW2_TIME_PASSES=<seconds>` | | from that far into the run, the GPU's time a frame by rendering instance (by target size, samples and format), resolve and the work between them, from a timestamp at each; a table at exit |
| `MW2_TRACE_PACING=<file>` | | a timeline written at exit: the consumer's batches and swaps, the title's presents, and every guest thread's engine waits, kernel waits and sleeps with their callers ([multiplayer.md](multiplayer.md)) |
| `MW2_STUTTERS=1` | | (at the console's pacing only, not under `MW2_FPS_LIMIT`) from the first 30 consecutive world frames on, logs `STUTTER` for every world frame 25 ms or more after the previous one, with what the renderer spent the gap on, and `DISPLAY` when a frame is held or dropped by the window; totals at exit. When play stops for a second it logs `STALL` with what every guest thread waits on and every thread's stack (Linux), once a stall. The pad's Y and `F7` log a `STUTTER MARK` |

## Checking the renderer

What makes one build's renderer a reference for another's ([rendering.md](rendering.md#checking)).

| switch | effect |
|---|---|
| `MW2_TRACE_COMMANDS=<file>[:<first frame>:<frames>]` | every Vulkan call the renderer makes that creates, destroys, records or submits, one normalised line each, from that frame for that many (all of them unset) |
| `MW2_HASH_FRAMES=1` | reads every present image back and logs `renderer: frame <n> hash <fnv64>` |
| `MW2_DETERMINISTIC=1` | none of the renderer's decisions taken by the clock: every submission waited for before it counts as done, no shader workers or optimised links, every doomed texture destroyed at once, no GPU timing |
| `MW2_FORCE_INSTANCE_DEPTH_RESOLVE=1` | resolves a multisampled depth surface by a rendering instance where a draw would |
| `MW2_IN_PLACE_ANY=1` | offers every single-sampled depth pass for drawing in place, not only the shadow maps the title's memory names, which a replay has none of |
| `MW2_IN_PLACE_ROW0=1` | draws in place only the passes whose copy lands at the texture's row 0: with `RADV_DEBUG=nohiz`, bit-exact with `MW2_IN_PLACE=0` |
| `MW2_FORCE_IN_PLACE_AS_QUEUED=1` | every pass waiting to be drawn in place drawn into EDRAM and copied, as when the rule refuses it |
| `MW2_FORCE_IN_PLACE_COPY_BACK=1` | copies every pass drawn in place back into its EDRAM surface at once, a path MW2 takes only now and then ([performance.md](performance.md)) |
| `MW2_DEPTH_CLEAR=pass\|transfer\|alternate` | the EDRAM clear's whole depth clears by a pass's load, by transfer, or each in turn for 600 frames, which the pass timing (`MW2_TIME_PASSES`) gives a row each, in place of the driver's choice ([rendering.md](rendering.md)) |
| `MW2_NO_MULTI_DRAW=1` | one call a draw, without `VK_EXT_multi_draw` |
| `MW2_FORCE_REFUSED_LIBRARIES=vertex\|pixel\|all` | treats the pipeline library of every vertex, pixel or every shader as refused by the driver, so that pipelines are built whole, a library's module made again for them |
| `MW2_FAKE_FORMAT_UNSUPPORTED=<VkFormat>[:<hex>],...` | the listed formats (VkFormat numbers) lose every feature, or with `:<hex>` those VkFormatFeatureFlags bits (`37:1000`: R8G8B8A8 not filterable), to the renderer's checks and fallbacks (docs/textures.md, docs/rendering.md); not to the depth format's choice (`shaders/src/shader_build.rs`, hashed into the shader build's id) |
| `MW2_SUBGROUP_CHECK=1\|2` | at the renderer's start, draws 10^6 one-to-three-pixel triangles, each its own draw, and says whether a subgroup of pixel invocations ever held two draws, which the pixel shaders' record relies on (docs/shaders.md), then runs its control, every triangle in one draw, and passes only where the control shows the device puts several triangles in one subgroup (else no verdict: the check could not fail there); `2` runs the control alone |
| `MW2_CAPTURE_GPU=<dir>:<after presents>:<presents>` | records the GPU's input into `<dir>`, from the batch where the command processor has met that many swap packets for that many more: a snapshot of memory and of the command processor, the ring, every page the GPU side read as the title had written it, image-pool moves and waits, each at its position (batch, packet) |
| `MW2_REPLAY_GPU=<dir>` | runs that capture with no title: the command processor and renderer take it as the title gave it, the window shows, and the run ends with the reports and `replay: <n> divergences, <m> wait timeouts`. `cargo xtask run replay-diff <dir> <exe A> <exe B>` replays one capture on two executables and compares what they did |

## Frames and captures

| switch | effect |
|---|---|
| `MW2_DUMP_FRAMES=<dir>` | finished frames as PNM, every `MW2_DUMP_FRAME_EVERY` frames (600); `MW2_DUMP_FRAMES_AFTER_SECONDS` starts later, `MW2_DUMP_WORLD_FRAMES=1` keeps only frames that drew the world |
| `MW2_DUMP_TARGETS=1` | every colour surface beside the presented frame |
| `F7` | with the window open: marks a flash in the log. `MW2_FLASH_FRAMES=<n>` keeps the last n frames and writes them at each mark into `MW2_FLASH_DIR` (`diagnosis/flashes`). `MW2_FLASH_HUNT=1` (or `MW2_FLASH_DRAWS=1`) also writes every draw of the kept frames as `draws_rNNNNNN.txt`; `MW2_FLASH_HUNT=1` makes the pad's Y a mark and logs every texture drawn empty. `MW2_MARK_EMPTY=1` paints those magenta. `MW2_FLASH_MARK_AT=<seconds>` makes a mark nobody pressed. `cargo xtask run flash-hunt` sets this up |
| `MW2_RENDERDOC=<seconds>[:<frames>]` | captures that many world frames (4) once the run is that old; `MW2_RENDERDOC_OUT` names the file prefix. RenderDoc must be injected before the Vulkan instance exists: run under `cargo xtask renderdoc capture` or `renderdoccmd capture` |
| `F10`, `F11` | with the window open: F10 captures the next four world frames; F11 captures every frame until pressed again (at most 120). The window runs a frame behind, so the picture in capture N was rendered in frame N-1 |
| validation | `VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation` enables the validation layer; its messages go to the log as `validation error:` / `validation warning:` lines, counted at exit. Add `VK_LAYER_ENABLES=VK_VALIDATION_FEATURE_ENABLE_SYNCHRONIZATION_VALIDATION_EXT` for hazards between submissions |

## Tools

| switch | effect |
|---|---|
