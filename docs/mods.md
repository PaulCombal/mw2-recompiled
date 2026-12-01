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

### Shaders

A mod's fastfiles carry shaders, which must be compiled before the game starts like the
game's own ([shaders.md](shaders.md)). The launcher's compile pass reads the fastfiles of
the mods `MW2_MODS` names after the game's, and the marker that says the cache is complete
lists them (`file mods/<mod>/<name>`, `shaders/src/marker.rs`, `game_files` and
`mod_folders`) -- every mod named, for either game, since the cache holds both games' shaders, so a mod turned on, off or changed sends the launcher through the pass
again, as a changed game file does.

### A stock asset changed: map-port patch

`map-port` (`mapport/map_port.rs`, `mapport/src/patch.rs`) makes a campaign mod's
`patch.ff` from the game's own fastfiles, holding only the assets changed:

    map-port show  <file.ff> <type> <name>          every number and string of an asset
    map-port get   <file.ff> <type> <name> <path>   one of them
    map-port patch <file.ff> <out.ff> <type>:<name>... [--set <type>:<name>:<path>=<value>]...

A type is as `map-port list` names it (`menu`, `material`, `rawfile`, `weapon`, ...); a menu
is found in the menu lists that hold it too. `show` prints one `path = value` line a
member, and a path names a member for `get` and `--set`: names joined by dots, `[k]` for
an element. `--set` changes numbers (and enums) only, not strings or what a pointer
points at. The patch is an unsigned file the campaign loads as it is. Since the patch
loads before `ui` and `common`, its copy of an asset is the one the game uses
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
whatever leads to one. The launcher's shader pass finds no shader in a material's patch,
which is not looked into.

Data a stock file shares between assets is one copy in the patch too: `subtitles` and
`subtitles_chaplin` have one expression, and a change to one is a change to both (`patch`
says so). The multiplayer is not served: its `patch_mp.ff` holds the game modes, killstreaks
and menus, and a mod's would replace it whole, so `patch` refuses that name.

The campaign's dialogue subtitles, for one, are drawn 60 units left of the screen's centre
on the console, by an expression on the `subtitles` menu's item (`rect` x = -60); a mod that
centres them:

    p='items[0].floatExpressions[0].expression.entries[2].data.operand.internals.intVal'
    map-port patch common.ff mods/subtitles_centred/patch.ff menu:subtitles menu:subtitles_chaplin \
        --set "menu:subtitles:$p=0"

## The launcher

MODS (`launcher/src/mods.rs`) lists the folders in `mods/`, one at a time, with what each holds
(its settings' lines, its files), which game it is enabled for and its place among those enabled. Its
entry, chosen, goes ENABLED SP, ENABLED MP, ENABLED BOTH, DISABLED and round, by rewriting `MW2_MODS`:
a mod newly enabled goes after the others, one switched to another game keeps its place; REMOVE
deletes its folder after a question.

ADD FROM FILE takes a zip file from the file dialog, or one dropped on the window while the screen
shows; ADD FROM WEB ADDRESS downloads one (`http://` or `https://`, with the downloader the install
uses, `launcher/src/download.rs`). The first add of a run comes after a screen that says what a mod
can do. The archive is unpacked into `mods/.adding` and then moved into place, so a failure leaves
nothing half written:

- when everything in it is in one folder (a mod zipped with its folder, a repository's archive),
  that folder is the mod and names it, unless the game folder has a folder of that name, whose
  files the mod stands in for; otherwise the archive's name does (the file's, or the last
  name of the address, `%XX` decoded, without `.zip`);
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

`game` is `campaign`, `multiplayer` or `both`; `title` and `author` may go. `index.toml` is a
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

The lookup a mod's files go through runs when the title opens a file: a few dozen times a start and a
level load, never in a frame. Without mods it is an empty list; with them, one look in each mod's
folder. What is read after the open is read as any file is. Settings are queued once.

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
first time and nothing after. `mod.toml` and the other game's settings file are
left out. A mod with no such file counts as none, and so does one enabled for the other game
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
  messages for as long as it is in the lobby, so the number is looked for after the name,
  not at the packet's end. A copy of an older release sends none and is refused too: co-op,
  which had no version check, is now kept to one release as the multiplayer is. Measured
  with two copies on lan, the host's `listen` and a LAN invitation accepted: without mods,
  and with the same mod, the player joined the lobby (`Adding xuid ... (slot 1)`); with a
  mod on one copy only, the host refused it and the player saw `COOP_WRONGPROTOCOL`.

The log says what the mods come to online (`mods: online, ... hashed in 2 ms`, for a
228 KB fastfile), and the host what it decided (`co-op: refusing a player ...`).

A start with mods enabled shows a notice along the bottom of the screen for twelve
seconds: "You have mods enabled. Online, you only play with people who have the same mods
enabled." It is drawn as the system's screens are, but opens none, takes no input and lets
play go on (`src/runtime/notice.rs`).

## Making a fastfile

`mapport/` reads and writes the 360's zones: `fastfile::read_fastfile` gives a stock
file's zone, `reader::read_tree` its assets, `query::rawfile_text` and
`query::set_rawfile_text` a script's text, `reader::write_tree` (with `keep_bytes`) the
zone again and `fastfile::xbox_fastfile` the unsigned file. A script edited that way in
`patch_mp.ff` and served from a mod runs: `setdvar` added to `maps/mp/mp_afghan.gsc`'s
`main` set its dvar once the map loaded.
