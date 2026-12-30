# Mods

A mod changes the game without changing its files. It is a folder in `mods/`, beside the
game folder (`mods/` next to `game/` in a player's copy, `mw2/mods/` for a development
run), and it is on when `MW2_MODS` names it:

    MW2_MODS=splitscreen_fill:sp,my_gametype:mp,hud_tweak

in `.env` or the environment ([switches.md](switches.md)); the launcher's MODS screen writes it
([below](#the-launcher)). The names are folder names, separated by commas, each for one game:
`:sp` the campaign and Special Ops, `:mp` the multiplayer, none both
(`shaders/src/marker.rs`, `mod_entries`); a game loads only the mods named for it. The order
matters: a later mod decides over an earlier one. A name without a folder is skipped with a
warning. The log names every mod that is on,
every setting it runs and every file it serves (`mods:` lines), so a bug report shows
them.

A mod holds settings, files, or both.

## Settings

`sp.cfg` (the campaign and Special Ops) and `mp.cfg` (the multiplayer) are console
commands, one a line, as a `.cfg` the title executes is written:

    set cg_coopSplitscreenViewWidth 1
    seta cg_hudChatPosition "5 200"

They run once a start, after the title's own startup configs (`src/hooks/mods.rs`):
`T_Com_Init`, the engine's start, executes `default.cfg` (`default_mp.cfg`) and
`language.cfg` for each local client and queues `default_720p.cfg`; when it returns, each
mod's lines are queued after that one, into local client 0's buffer, and run in the
first frame. So a mod's value decides over every startup config.

A setting the title registers only later keeps the mod's value. `set` makes a setting
the title has not made yet, and when the title registers it (a level's load registers
the co-op views', for one) it keeps the value it finds: measured on
`cg_coopSplitscreenViewWidth`, set to 1 at the start and read as 1, default 0.8, once a
level was loaded.

What the title writes later is another matter, and a mod's setting holds only until
then:

- its scripts: `cg_fov` is put back at every multiplayer spawn and `cg_fovScale` at every
  level load ([gameplay.md](gameplay.md#field-of-view));
- the multiplayer's mode configs, which its menus run on entering split screen, System
  Link or Xbox LIVE (`default_splitscreen.cfg`, `default_systemlink.cfg`,
  `default_xboxlive.cfg`, then `default_720p.cfg` again): they reset or set the HUD's
  sizes and the game rules (`reset cg_fovscale`, `set scr_player_maxhealth 100`, ...).
  A game rule belongs in the game mode's script, which a file mod changes.

The campaign runs no config when a second player signs in.

A line is at most 191 bytes; a longer one is skipped with a warning.

## Files

Every other file in a mod's folder stands in for the game's file of the same path, or is
one the game asks for and has not got. Every open of a file that is not in a save
package goes through one lookup (`src/runtime/kernel/files.rs`, `resolve_on`): the mods
are tried first, the last one named first, case-insensitively as the game folder is,
and only a file is taken there, so a folder in a mod never hides the game folder's.
The game lists no folders: it opens its fastfiles, movies and image archives by name
(every open of a start and a level load, traced with `MW2_TRACE_FILES`).

So a mod replaces a fastfile by carrying one of the same name, which is how mods for the
console were made: an edited `patch_mp.ff` carries the multiplayer's game-mode scripts
(`maps/mp/gametypes/*.gsc`), its killstreaks and its menus. The campaign has no
`patch.ff`; it looks for one on the update drive and on the disc and goes on without
(`Loading patch.ff from disc, not from the update drive`), so a mod's `patch.ff` is
loaded where the title would have loaded the update's, after `code_post_gfx` and before
`ui` and `common`.

When two loaded zones hold an asset of the same name, the first one loaded keeps it and
the later one's is ignored (`Ignoring asset ... between fastfiles patch_mp and
common_mp`): the title loads `patch_mp` before `common_mp` so that its scripts are the
ones that run. A mod's script therefore goes in the zone that holds the script it
replaces, or in an earlier one.

### Scripts

The title compiles its scripts from the raw files in its zones and opens no file for one,
so the lookup above never sees a `.gsc`. The compiler asks one function for each script's
text, `Scr_AddSourceBuffer(name, name.gsc)`, which copies the raw file's into the hunk's
temporary memory, or answers null when no zone has it; a mod's file of that path is
answered first, the same way (`src/hooks/mod_scripts.rs`), found as every open finds a
mod's file. So a mod's `maps/mp/gametypes/_callbacksetup.gsc` replaces the title's, and
a script no zone has, `maps/mp/bots/_bot.gsc`, is compiled when another names it. A
script larger than 8 MB is left out with a warning, and every script served is in the
log (`mods: maps\mp\bots\_bot.gsc from bot_warfare`). Multiplayer only, the scripts of
title update 6.

The folder is laid out as CoD Xe's, and script functions are named as there, so a mod made
for it is added from its zip or copied into `mods/` as it is ([CoD Xe mods](#cod-xe-mods)).

### Unsigned fastfiles

A fastfile anyone but the publisher makes is unsigned (`IWffu100`). The campaign loads
one as it is. The multiplayer refuses one with the dirty-disc report, unless
`MW2_CUSTOM_MAPS` is on ([gameplay.md](gameplay.md#game-data)) or the file comes from a
mod: `src/hooks/unsigned_fastfiles.rs` lets in the zone being started when `<zone>.ff` is
a file of an enabled mod's folder, the file the lookup above served. The same file in the
game folder, without the mod, is still refused.

Nothing checks what an unsigned fastfile holds: the loader takes its sizes, offsets and
scripts as they come. A mod is therefore trusted as a program is, and naming it in
`MW2_MODS` is that trust. No mod comes from another player: the title has no path that
fetches a file.

### Language

A fastfile is marked with its languages, and the title stops on one that shares none with
the first it loaded, the disc's ("Language mismatch on download content"). What `map-port`
and the launcher make is marked with the language of the disc whose files it was made from,
and would so be refused on another's. The runtime reads an added fastfile as one made
for the game's disc (`src/runtime/kernel/files.rs`, `install/src/language.rs`): one a mod
serves and, in the multiplayer, an unsigned one, which is a custom map. The file itself is
not changed, and its texts stay as they were written. Two things of its header are:

- its language mark, by which the loader also finds the table of the pictures it streams;
- where those pictures are. The discs' picture archives (`imagefile<n>.pak`) are the same
  but for one picture of `imagefile3.pak`, at byte 6252633, whose size is each language's:
  the archive has 11832561 bytes on the USA/Europe disc, 11832550 on the French, 11832552 on the German, 11832542
  on the Italian and the Spanish. What follows that picture is moved by the difference, unless it
  already is where a file of the game's disc has a picture: the map converter used to mark
  every map English, whatever the disc it was made from.

A file is refused as before when it is in several languages, as it holds some assets once
for each, or when it streams a picture that is at no place of the game's disc even so. A
PC map is not converted from a game folder that mixes two discs' files.

A streamed sound is not moved: where it is in `packfile1.pak`, which differs from disc to
disc, is inside the file's compressed zone. A custom map can hold one, its background
ambience, and on another language's disc than its own plays the wrong part of the archive
there, or nothing when the archive ends before it. A PC map converted on the disc it is played with has it right.

The disc's and the update's files keep the check. So do the map packs' own, which need
nothing: their maps are marked with eight languages, every disc's the launcher installs
among them, and the two files they hold in English alone, `patch_mp.ff` and `dlc2_ui_mp.ff`,
are loaded from the title update instead.

### Shaders

A mod's fastfiles carry shaders, which must be compiled before the game starts like the
game's own ([shaders.md](shaders.md)). The compile pass reads the fastfiles of
the mods `MW2_MODS` names after the game's, and the marker that says the cache is complete
lists them (`file mods/<mod>/<name>`, `shaders/src/marker.rs`, `game_files` and
`mod_folders`) -- every mod named, for either game, since the cache holds both games' shaders, so a mod turned on, off or changed sends the launcher through the pass
again, as a changed game file does.

## Script functions

A mod's scripts can call these, which the title has not, under CoD Xe's names
(`src/hooks/script_functions.rs`, `src/hooks/bots.rs`). The compiler finds a builtin by
its name through `Scr_GetFunction` and `Scr_GetMethod`, and at the VM's start the same
two, called with no name, register every builtin's code with `Scr_RegisterFunction`, a
list of 1,024: a call to code not in that list is passed over without a word, the
statement doing nothing (measured: a `printconsole` between two `setdvar`s, both of which
ran). With a mod enabled for the game, these names are answered and registered first,
each with an address in the 92 bytes after the title's code that no function has
(`T_DATA_FreeCode`), behind which runtime code is placed, so the VM's call reaches it as
it reaches the title's. Any other name is the title's, and without mods every name is.
The title's own `openfile` and `closefile` are a developer's builtins, which its builds
compile to nothing; its `addtestclient` is answered with one that also names the bot.

| function | what it does |
|---|---|
| `printconsole(text)` | prints to the console and the log |
| `fileread(file)` | the file's text, at most 65,535 bytes, or undefined |
| `filewrite(file, text, "write" \| "append")` | 1 written, 0 not |
| `fileexists(file)` | 1 or 0 |
| `openfile(file, "read")`, `readstream()`, `closefile()` | a file read a line at a time, one open at once: 1 or -1; the line with its end, at most 4,095 bytes, or undefined; 0 or -1 |
| `addtestclient([name])` | a test client, named when a name is given |
| `<bot> botaction("+name" \| "-name")` | a button held or let go: `fire`, `ads`, `melee`, `frag`, `smoke`, `reload`, `sprint`, `gostand`, `gocrouch`, `goprone`, `leanleft`, `leanright`, `holdbreath`, `usereload`, `activate`, `remote` and a few more names |
| `<bot> botstop()` | nothing held, no movement |
| `<bot> botmovement(forward, right)` | -127 to 127 each |
| `<bot> botangles(pitch, yaw, roll)` | where the bot looks |
| `<bot> botremoteangles(pitch, yaw)`, `<bot> botmeleeparams(yaw, distance)` | a remote-controlled killstreak's angles, a melee lunge's |

A file is named by its path from the mod's folder, as in CoD Xe: `scriptdata/` and then
plain names, `/` or `\` between them. Any other name -- outside `scriptdata/`, with an
empty part, `.` or `..`, a drive, a name Windows takes for a device (`CON`, `NUL`, `COM1`)
or trims (a trailing dot or space) -- is refused with a warning in the log, the function
answering as for a file that is not there (`kernel/files.rs`, `script_data`), and so is a
name that goes through a link below the mod's folder, `scriptdata` itself, a dangling one or,
on Windows, a junction, so that a write follows none out of it: a script reaches no file
outside the mods' `scriptdata/` folders whatever string it builds, and a string can come
from another player, a name or a chat line. Measured with a test mod:
`scriptdata/../../default_mp.pe`, `../mp_test/mp.cfg`, `/etc/passwd`, `scriptdata/c:/x`,
`scriptdata/CON`, `scriptdata/nul.txt`, `scriptdata/com1`, `scriptdata/dot.`, a link
out of `scriptdata/`, a dangling link and `scriptdata` made a link refused; a write, an
append, a read back and a file read a line at a time as written. A file is read from the last mod that has it, as any file is; a write
goes there too, or, for a file no mod has, into the last mod's folder, its folders made. A
file left open is closed at the level's end. `scriptdata/` is not in the online
fingerprint ([Online](#online)): the scripts write it while they run, and only the host's
read it.

### Bots

A test client is a client of the server's with no one behind it: each server frame
`SV_BotUserMove` makes its command -- none, or a random walk under the `testClients_`
settings -- and hands it to `SV_ClientThink`, as a player's comes off the network. Once a
script has called one of the bot methods for a client, its command is made of what was
set instead: the buttons, the movement, the angles less the player state's
`delta_angles`, and the weapon of the server's last switch for it
(`G_SelectWeaponIndex`), an alternate mode's with the weapon it belongs to. A client no
script drives keeps the title's command. A driven bot's ping is zero, and the
use-and-activate hold, which skips its use check for a test client
(`T_RET_ActivateHold_IsBot`), lets a driven bot through it, as CoD Xe does by removing that
branch; the rest is the scripts'. The level's end forgets what was set.

Bots are the host's, clients of its server: a joining copy gets them as it gets any player
of the host's, and, the mods being in the fingerprint, has the same mods. Split screen
gives the server four clients, which CoD Xe enlarges by rewriting three instructions (read
in its source, not tried here); a recompiled image cannot take that, and it is not done.

Bot Warfare ([ineedbots/iw4_bot_warfare](https://github.com/ineedbots/iw4_bot_warfare),
its CoD Xe build) is a folder of scripts, waypoints and names, `_codxe/mods/bot_warfare/`
in its zip, `mods/bot_warfare/` from 2.5.0; the launcher's ADD FROM FILE and `--add-mod`
take a zip laid out either way, its one folder in `_codxe/mods/` or `mods/` the mod (`launcher/src/mods.rs`, `codxe_mod`), or the folder is
copied into `mods/`. Its `maps/mp/gametypes/_callbacksetup.gsc` starts its own scripts
with each game. Its settings are dvars, which `mp.cfg` sets:

    set bots_manage_fill 6       // players kept in the game, bots making up the rest

Measured with `MW2_MODS=bot_warfare:mp` and `map` from the console (`none`), 3 to 7 bots on
mp_afghan and mp_rust, diagnostics and release builds: the bots join named from its
`botnames.txt`, the map's waypoints load from its csv (292 on mp_afghan, 192 on mp_rust),
they cross the map and switch weapons, and their commands carry crouch, aim, aim and fire,
smoke, sprint and a killstreak's remote button (traced). In Search and Destroy they killed
one another (first blood, a headshot, last alive) and the use-and-activate hold let a bot
through; no bomb was planted in 100 s, every round ending in kills. `mp.cfg`'s
`bots_manage_fill 4` alone gave three bots beside the player, and `map mp_rust` in the
middle of a game had the scripts load that map's waypoints and add and drive three bots
again. The frames keep their pace: 2,661 of 2,677 swaps 12 to 20 ms apart over 45 s with 4
bots on mp_afghan, 1,465 of 1,473 without mods (a diagnostics build; the bots' scripts not
profiled). The weapon a switch selects is the one the player state then holds
(`PS_WEAPON`), and a test client's ping is 999 before it is made zero, which checked the
offsets taken from CoD Xe. Not measured: a second copy joining a game with bots, a bomb
planted or defused by a bot.

## CoD Xe mods

[CoD Xe](https://github.com/michaeloliverx/codxe) is a modding environment for the 360's Call of
Duty games, a plugin run on a modded console or in Xenia Canary, with mods of its own: Bot Warfare's
Xbox build is one. Its multiplayer build for title update 6 is the executable this port runs, so
its addresses are this one's, and a mod made for it is made for the same scripts. What carries over:

- the folder: a mod's files at the game's paths, `maps/`, `scripts/`, `scriptdata/`; in `mods/`
  here, `_codxe/mods/<name>/` or `_codxe/games/iw4/mods/<name>/` there ([Scripts](#scripts)),
  `mods/<name>/` in a zip made to be unpacked into `_codxe/`;
- its zip, as the launcher adds it ([The launcher](#the-launcher)), and its `mod.arena`, which
  MODS shows for a mod with no `mod.toml`;
- its scripts, loose `.gsc` files that stand in for the title's or add to them;
- its script functions for files, the console and bots, under the same names and with the same
  answers ([Script functions](#script-functions), [Bots](#bots)).

What does not, so that a mod that uses it does not run here as it is:

| CoD Xe | here |
|---|---|
| `codxe.json`'s `active_mod`, one mod at a time | `MW2_MODS`, any number, each for a game |
| `exec(command)`, a console command from a script | not offered: any mod's script could run any command on the host |
| `<player> disableplayercliponintersectingbrushes()`, the `noclip_brushes` dvar | none |
| the `clientflags` and `entityflags` fields of a player | none |
| loose map entities, its user maps and its menus for them, its in-game mods menu, its console | custom maps and MODS in the launcher ([maps.md](maps.md)) |
| the dvars it unprotects (read-only, write-protected and cheat), its rocket jump (`bg_rocketJump`), its commands (noclip, ufo, god mode, `startrecord` and `startplayback`, `unlockstats`) | the title's as they are |
| split screen with 18 clients, its fastfile signatures off, any language's fastfiles on the English update | the title's limits; a mod's own fastfiles load unsigned ([Unsigned fastfiles](#unsigned-fastfiles)) |
| its campaign build, for title update 9 | the campaign here is title update 6, and loads no loose script |

A script that calls a function this port has not fails to compile: the level ends with the title's
"script compile error", "unknown function" (`Com_Error`, measured with a call to `exec`). The CoD Xe functions here are answered only while a mod is enabled for the
game, so without mods the scripts are the title's alone.

## map-port

`map-port` (`mapport/map_port.rs`) is the command-line tool of `mapport/`, the crate that
reads and writes the 360's fastfiles: the map converter's commands
([maps.md](maps.md#the-tool)) and the ones a mod is made with. Each release has it, for
Linux and Windows, in `mw2-tools-<release>.zip`, apart from the game's packages. It builds
from this repository, with the compiler `rust-toolchain.toml` names
([building.md](building.md#requirements)):

    cargo build --release -p mw2-mapport        # target/release/map-port

It needs neither the disc image nor a build of the game: it reads the fastfiles of an
installed game folder (`game/` in a player's copy, `mw2/game/` for a development run), and
writes a new file, never touching the game's.

### Commands

    map-port list  <file.ff>                         the asset list: index, type, struct, name
    map-port show  <file.ff> <type> <name>           every number and string of an asset
    map-port get   <file.ff> <type> <name> <path>    one of them
    map-port patch <file.ff> <out.ff> <type>:<name>... [--set <type>:<name>:<path>=<value>]...

A type is as `list` names it in its second column: `menu`, `material`, `techset`,
`rawfile`, `weapon`, `fx`, `xmodel`, `localize`, `stringtable`, `sound`, `xanim`, ... A
menu is found in the menu lists (`menufile`) that hold it too, and a weapon by its internal
name. `common.ff`, for one, holds 4,225 localized strings, 2,328 sounds, 1,682 animations,
484 raw files and 8 menu lists; `ui.ff` the front end's menus.

`show` prints one line a member, `path = value`. A path is the member's names joined by dots
and `[k]` for an element; a pointer prints as `->` and what it points at follows under its
own path, or `-> null`, or `-> 340 bytes of data` for data the tool does not break up:

    window.rect.y = 375
    window.foreColor[3] = 1
    window.group -> null
    items[0].floatExpressions[0].expression.entries[2].data.operand.internals.intVal = 60

`get` prints one path's value, and `--set` on `patch` changes it. `--set` changes numbers
(integers, floats, enums) only; a string or what a pointer points at it refuses
(`window.name: name is a pointer; name a member of what it points at`), as it refuses a
value the member cannot hold, an index on what is no array or one past its end. `patch`
prints every change it made (`menu subtitles items[0]....intVal: 60 -> 0`) and the size of
what it wrote.

### Finding what to change

A menu's `show` runs to thousands of lines (`subtitles` 6,145), so the way in is a word or a
number already known: what the menu's source says, what is seen on screen. Search the output
and try the candidates one by one:

    map-port show game/common.ff menu subtitles | grep -n 'rect\|Expressions'

A menu's position can come from `window.rect` or, as here, from an expression the menu
evaluates every frame (`items[k].floatExpressions[k]`, its `target` naming what it sets):
an expression is a list of entries, operators (`type = 0`, `data.op`) and operands
(`type = 1`, `data.operand`), and only an operand's value is the number to change. A
union, such as `internals` here, prints each of its readings; the one its type names
(`dataType = 0`, an integer: `intVal`) is the one that counts.

### What a patch holds

`patch` (`mapport/src/patch.rs`) makes a campaign mod's `patch.ff` from one of the game's
own fastfiles, holding only the assets named. It is an unsigned file the campaign loads as
it is ([Unsigned fastfiles](#unsigned-fastfiles)), and since the campaign loads `patch`
before `ui` and `common`, its copy of an asset is the one the game uses
(`Ignoring asset 'subtitles' of type menu, between fastfiles patch and common` in the
engine log).

What the chosen assets point at elsewhere in the stock file goes into the patch with them:
a struct they point at the start of (and what it points at, looked through the same way),
and the stock asset holding anything else (a material's technique set, a menu list that
shares a menu). Those copies are the stock assets unchanged. Before a patch is kept it is
read back and written again, which must give the same bytes, and each chosen asset read
back must hold every number and string it held as changed, but for a union that can hold
a pointer (a shader argument's constant), whose numbers may be that pointer; a patch that
fails either is refused, not written. Every menu of `ui.ff` and `common.ff` makes one
(198), as did the first 42 materials, technique sets, raw files, effects and localized
strings of `trainer.ff`; of its first 42 models 2 were refused, and 7 of its 42 weapons,
where a physics preset or an effect's visuals are shared in ways not carried over (a weapon
leading into the level's effects world). In the game: the subtitles patch below, and a
patch of `compassv2` and `pausedmenu` that took eleven assets (materials, technique sets,
`ui/hud.txt` and `ui/ingame.txt` whole) loaded `trainer` without an error, the engine log
naming every asset taken from it. An animation's translation frames are not carried: of
every tenth animation of `trainer.ff`, the 18 of 95 that have them are refused, and so is
whatever leads to one.

Data a stock file shares between assets is one copy in the patch too: `subtitles` and
`subtitles_chaplin` have one expression, and a change to one is a change to both (`patch`
says so).

### What it does not do

- Strings, and what a pointer points at, cannot be set: a localized string's text, a
  material's picture, a menu's action.
- A script's text: `show` on a `rawfile` gives its length and `-> N bytes of data`, its
  compressed text, and no command reads or writes it. The library does
  ([Making a fastfile](#making-a-fastfile)).
- The multiplayer: its `patch_mp.ff` holds the game modes, killstreaks and menus, and a
  mod's would replace it whole, so `patch` refuses that name. A multiplayer mod that changes
  a stock asset is a whole `patch_mp.ff`, made with the library.
- One patch takes its assets from one stock file; two files' assets are two patches, and the
  campaign loads one `patch.ff`.
- The launcher's shader pass finds no shader in a material's patch, which is not looked into.

### Example: centred subtitles

The campaign's dialogue subtitles are drawn 60 units left of the screen's centre on the
console (and on Xenia), by an expression on the `subtitles` menu's item whose third entry, an operand, holds
the 60. The curated `subtitles_centred` mod sets it to 0:

    p='items[0].floatExpressions[0].expression.entries[2].data.operand.internals.intVal'
    map-port patch game/common.ff mods/subtitles_centred/patch.ff \
        menu:subtitles menu:subtitles_chaplin --set "menu:subtitles:$p=0"

which writes a 6,058-byte `patch.ff` of two assets, the curated mod's byte for byte. With a
`mod.toml` beside it ([Curated mods](#curated-mods)) the folder is the mod; `MW2_MODS` names
it, or the launcher adds it from a zip of the folder.

### Making a fastfile

What the commands do not, the crate does as a library: `fastfile::read_fastfile` gives a
stock file's zone, `reader::read_tree` its assets, `query::rawfile_text` and
`query::set_rawfile_text` a script's text, `reader::write_tree` (with `keep_bytes`) the
zone again and `fastfile::xbox_fastfile` the unsigned file. A script edited that way in
`patch_mp.ff` and served from a mod runs: `setdvar` added to `maps/mp/mp_afghan.gsc`'s
`main` set its dvar once the map loaded.

## The launcher

MODS (`launcher/src/mods.rs`) lists the folders in `mods/`, one at a time, with what each holds
(its settings' lines, its files), which game it is enabled for and its place among those enabled. Its
entry, chosen, goes ENABLED SP, ENABLED MP, ENABLED BOTH, DISABLED and round, by rewriting `MW2_MODS`:
a mod newly enabled goes after the others, one switched to another game keeps its place; REMOVE
deletes its folder after a question. A mod whose `mod.toml` names one game (`game = "campaign"` or
`"multiplayer"`, [below](#curated-mods)) goes only ENABLED SP or ENABLED MP and DISABLED (`next_game`
in `launcher/src/window.rs`), as an added one is enabled for that game; this is the screen's alone,
and `MW2_MODS` written by hand may still name the mod for the other game. A mod with no `mod.toml`
is shown by its `mod.arena`, CoD Xe's description of a mod, when it has one: its `longname`,
`description`, `author` and `revision`, read as CoD Xe reads them (`catalogue::about`); it names
no game.

ADD FROM FILE takes a zip file from the file dialog, or one dropped on the window while the screen
shows; ADD FROM WEB ADDRESS downloads one (`http://` or `https://`, with the downloader the install
uses, `launcher/src/download.rs`). The first add of a run comes after a screen that says what a mod
can do. The archive is unpacked into `mods/.adding` and then moved into place, so a failure leaves
nothing half written:

- when everything in it is in one folder (a mod zipped with its folder, a repository's archive),
  that folder is the mod and names it, unless the game folder has a folder of that name, whose
  files the mod stands in for; otherwise the archive's name does (the file's, or the last
  name of the address, `%XX` decoded, without `.zip`);
- a CoD Xe mod's archive, everything in `_codxe/` and one folder in `_codxe/mods/` (Bot Warfare's
  Xbox build to 2.4.0) or in `_codxe/games/iw4/mods/` (CoD Xe's documentation now), or
  everything in `mods/` and one folder in it (Bot Warfare's from 2.5.0, to be unpacked into
  `_codxe/`), `_codxe/` or `mods/` at the
  archive's top or in its one folder with loose files beside it (a readme), is that folder,
  named after it; the rest of `_codxe/` (its `codxe.json`) and the loose files are left out, an archive holding several such
  mods is refused, and so is one of another game's, `_codxe/games/iw3/` for one (`codxe_mod`;
  measured with Bot Warfare's `iw4bw-2.4.0-xenon.zip` and `iw4bw-2.6.0-xenon.zip`, the folder
  added the archive's file for file, and with made-up archives of the other three kinds);
- the name keeps letters, digits, `-`, `_` and `.`, the rest made one `_`, as `MW2_MODS` can carry
  it;
- an archive with an entry that would land outside the folder (`..`, an absolute path, a drive) is
  refused whole; macOS's `__MACOSX` folder is left out;
- a mod of the same name is replaced (moved aside first, and back should the new one not go in),
  and keeps the game it was enabled for; a new one is enabled for the game its `mod.toml` names
  (`campaign` SP, `multiplayer` MP), else for both;
- CANCEL stops between entries, and after a download, which is let finish.

A folder whose name has a comma or a colon, or spaces around it, is not listed: `MW2_MODS` could not
name it.

BROWSE lists the curated mods ([below](#curated-mods)), one at a time, with what each does and whether it
is installed, and INSTALL, UPDATE when the one installed is of another version, or INSTALL AGAIN.

`mw2-launcher --add-mod <zip file or web address>` adds one from a terminal as the ADD entries do,
and refuses as they do while the game runs. The game reads the
list when it starts, and the launcher's shader pass reads the mods' fastfiles before it
([Shaders](#shaders)): a change applies from the next start.

## Curated mods

The mods BROWSE lists are in their own repository,
[mw2-recompiled-mods](https://github.com/PaulCombal/mw2-recompiled-mods), a folder each, apart from
the game's: its fastfiles are large and binary, and a mod made from one of the game's carries the
publisher's data, which this repository does not. A push builds its site on GitHub Pages
(`tools/build_site.py` there): a zip a mod, holding its folder, named after the start of its SHA-256 so
that a changed mod is a new file no cache serves stale; `index.toml`, which the launcher reads; and a
page for people.

A curated mod's folder has a `mod.toml`, which the launcher shows for an installed mod as well and the
game never opens:

    title = "Split-screen fill"
    description = "Special Ops in split screen: each player's view fills its half of the screen."
    author = "MW2 Recompiled"
    version = "1"
    game = "campaign"

`game` is `campaign`, `multiplayer` or `both`: the game an added mod is enabled for, and the only one
MODS offers for it ([The launcher](#the-launcher)); `title` and `author` may go. `min_version =
"0.9.3"` (a `v` before it or not), which may go too, is the oldest release the mod runs on, one
that has what it uses, a script function for one; a launcher of an older release
(`launcher/src/release.rs`, `older_than`, 0.9 read as 0.9.0) does not enable it: MODS shows
NEEDS 0.9.3 in place of DISABLED and says why, ADD FROM FILE and `--add-mod` add it disabled,
BROWSE shows it and INSTALL refuses, as does `--install-mod`; a mod updated to a version that
needs a newer release is disabled, and said so. A build of no release, a
development one, runs everything, and a value that is not a version is one no release meets.
Only the launcher reads it: `MW2_MODS` written by hand still loads the mod, and launchers before
the one that reads it ignore it. The site's build checks it and copies it into `index.toml`.
Measured with a launcher built as v0.9.2 and made-up mods needing 0.9.3 and v0.9.2. `index.toml` is a
`[[mod]]` table a mod, with the same keys and `name` (its folder), `zip` (relative to the index) and
`sha256`. The launcher reads both with one reader of that much of TOML: `key = "text"` lines, the
headers, comments (`launcher/src/catalogue.rs`); the site's build refuses a `mod.toml` that reader
would read otherwise than TOML does, so a pull request that would break it fails its check.

INSTALL downloads the zip, refuses it unless its SHA-256 is the index's, and adds it as ADD FROM WEB
ADDRESS does; the mod the zip holds must have the index's name. The index is downloaded each time
BROWSE is chosen. `mw2-launcher --browse-mods` lists it and `--install-mod <name>` installs one;
`MW2_MODS_INDEX=<address>` names another index, a mirror's or a `file://` one to try a mod before it
is published.

## Performance

The lookup a mod's files go through runs when the title opens a file, a few dozen times a start and a
level load, and once for each script it compiles at a level load; never in a frame. Without
mods it is an empty list; with them, one look in each mod's folder. What is read after the open is read as any file is. Settings are queued once.

An unsigned fastfile skips the signature check, and its stream is zlib's: the campaign's `ui.ff`
(14 MB) written unsigned (`mapport`'s `xbox_fastfile`, zlib level 6) was read in 0.214 and 0.224 s
where the signed one took 0.202 and 0.199 s, runs interleaved: about 20 ms once a load. A mod's
shaders are compiled with the game's before it starts, so none is compiled in play.

## Online

A copy with mods enabled plays online only with copies that have the same mods enabled, in
the same order; a copy without mods plays with every copy of its release, as before mods
were. A mod can change the game's rules, data the host sends, or give one player an edge,
and the title compares no files, so copies of different mods are kept apart instead.

What two copies must share is a fingerprint of the mods (`src/runtime/mods.rs`,
`fingerprint`): a SHA-256 over every file of each mod enabled for this game that it can load --
its settings file and the files that stand in for the game's, by path and contents, mod
after mod -- hashed once at the start. Each file's own SHA-256 is kept in `mods/.hashes` with its
size and date, and a later start hashes only a file that changed: a 300 MB fastfile took 2.2 s the
first time and nothing after. `mod.toml` and CoD Xe's `mod.arena` and `preview.dds`, the other
game's settings file and `scriptdata/` ([Script functions](#script-functions)) are left out. A mod with no such file counts as none, and so does one enabled for the other game
only: a campaign mod does not keep a player out of the multiplayer's games.

The network number the release already gives every check (`src/runtime/version.rs`,
`network`) is then made of the release and the fingerprint, so everything that keeps
releases apart keeps mods apart ([multiplayer.md](multiplayer.md#versions)):

- the multiplayer's protocol: System Link lists no game of other mods, a host refuses a
  player of other mods, and Find Game, which lists and searches by that protocol (its
  property `0x10000014`), finds no game of other mods, on the server and on Steam.
  Measured with two copies on the relay: a copy with a mod and one without never matched,
  one with the same mod as the other did, also for a mod whose only file the game never
  reads;
- the refusal says what the host has: "Server is a different version: v0.9.1 with mods:
  mp_test", the mods its fingerprint counts, or "... without mods"
  (`src/hooks/network_version.rs`);
- Steam's listings and invitations carry the full 64-bit number
  (`version::network_long`), so mods are told apart where the 15 bits of the protocol
  may not be, by a chance of one in 32767;
- Spec Ops' online co-op: the title's own check compares one protocol byte, so the joining
  copy appends its 64-bit number to the "coopConnect" message, right after the fields the
  title reads, and the host turns the byte into another unless its own number is there,
  so that the title refuses the player ("coopReject COOP_WRONGPROTOCOL",
  `src/hooks/coop_version.rs`). The joining copy sends that message again with its other
  messages until the host acknowledges it, so the number is looked for after the name,
  not at the packet's end. Those resends are a bundle, a sequence byte and a command per
  message, which the host reads one after the other from where the last command's handler
  stopped; the title's handler stops before the number, so the host steps over it, or it
  would be read as a command of its own, take the next message (`coopAcceptAck`) with it
  and leave the host acknowledging a sequence byte made of its bytes. A copy of an older
  release sends none and is refused too: co-op, which had no version check, is now kept
  to one release as the multiplayer is. Measured with two copies on lan, the host's
  `listen` and a LAN invitation accepted: without mods, and with the same mod, the player
  joined the lobby (`Adding xuid ... (slot 1)`); with a mod on one copy only, the host
  refused it and the player saw `COOP_WRONGPROTOCOL`.

The log says what the mods come to online (`mods: online, ... hashed in 2 ms`, for a
228 KB fastfile), and the host what it decided (`co-op: refusing a player ...`).

A start with mods enabled shows a notice along the bottom of the screen for twelve
seconds: "You have mods enabled. Online, you only play with people who have the same mods
enabled." It is drawn as the system's screens are, but opens none, takes no input and lets
play go on (`src/runtime/notice.rs`).
