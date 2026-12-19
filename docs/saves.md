# Saved games and the profile

The runtime gives the title one storage device, content packages to save into,
a writable filesystem inside them, and a profile that keeps its settings. The
title saves and loads with its own code; nothing here knows MW2's save format.

Everything is kept under `saves/` in the current directory. A player's start
changes to the executable's folder first, so there it is beside the executable
and `game/`. It is never inside the game root, which is the disc and
read-only.

## How the title saves

The save system is two steps:

1. **Mount a package as a drive.** The memcard code fills an `XCONTENT_DATA`
   (the device, content type 1 for a saved game, a display name and the name on
   disk, `savegame.svg`) and calls `XContentCreate` with a create disposition
   in the low nibble of its flags. On the console this opens an STFS container,
   a signed archive, as the drive `save0:`.
2. **Write an ordinary file into it.** It opens `save0:\savegame.svg` with
   `CreateFile` (`GENERIC_WRITE` and `CREATE_NEW` to save, `GENERIC_READ` and
   `OPEN_EXISTING` to load) and reads or writes it like any other file.

The title never looks inside the container, so a package here is a
**directory**, `saves/<name on disk>/`, and mounting it is an entry in the file
layer's device table. The save is `saves/savegame.svg/savegame.svg`.

## Content calls (`src/runtime/kernel/content.rs`)

| call | behaviour |
|---|---|
| `XamContentGetDeviceState` | device 1 (`SAVE_DEVICE_ID`, `kernel/content.rs`) is connected; any other is not |
| `XamContentGetDeviceData` | one hard disk, 16 GB with 8 GB free: the title compares the free space with what it is about to write and refuses to save if it does not fit |
| `XamContentCreateEx` | honours the disposition (create new, create always, open existing, open always, truncate), reports whether the package was new or existing, and mounts it; a downloadable package (type 2) is only ever opened, with the licence it carries |
| `XamContentClose` | unmounts |
| `XamContentDelete` | removes the directory; refuses a downloadable package |
| `XamContentCreateEnumerator`, `XamEnumerate` (`kernel/xam.rs`) | type 2 lists the downloadable packages installed; every other type lists nothing |

**Create-always and truncate empty the package first.** That is what the
disposition means, and the title relies on it: it then creates its file with
`CREATE_NEW`, so a file left from the previous save would collide and the save
would fail.

Package names are sanitised to letters, digits, `_`, `-` and `.`, since they
become host paths.

## Downloadable content

The multiplayer's map packs, the Stimulus Package (`dlc1.id`: Bailout, Crash,
Overgrown, Salvage, Storm) and the Resurgence Package (`dlc2.id`: Carnival,
Fuel, Strike, Trailer Park, Vacant), are Marketplace packages (content type 2)
of the title's. The multiplayer finds them itself as it starts
(`Content_FindContentPacks`, `sub_8230B4A0`): it lists them, mounts each as
`dlc<n>:` with `XContentCreate`, knows a map pack by the `dlc<n>.id` file in it,
and from then on loads that pack's zones, `imagefile<n>.pak` and `packfile<n>.pak`
through the drive when the game folder has no file of the name. Its map-pack flags
(`Setting map packs to <n>`: 2 for the game's own maps, and 4 and 8 for the packs) then
go into the lobby's searches and the party's messages (the context `mappacks`,
`0x10000015`). A search matches them exactly, as on the console: every matchmaking query of
the title's XLAST filters on it with `==` (THE_QUERY, JOIN_IN_PROGRESS_ONE_TRUESKILL_QUERY,
TOURNAMENT_QUERY), and Live applied those filters ([multiplayer.md](multiplayer.md#find-game)),
so Find Game finds only players with the same packs. On a server or Steam, the first
Find Game of a run with packs installed says so in a notice (`src/hooks/newer_release.rs`). The relay's and Steam's playlists name none of the packs' maps.

The launcher installs a pack (DOWNLOADABLE CONTENT, `launcher/src/dlc.rs`) by taking the
package's files out into `dlc/<file name>/` beside `game/`, with
`dlc/<file name>.txt` beside it: the package's display name on the first line, its
licence mask in hexadecimal on the second (the bits of the licences its header
carries, `00000001`). The file name is the package's own, which is its content id
in hexadecimal and `41`, or the content id alone when the file it came in was
renamed; the title only compares it. `content::packs()` lists the folders that have
their `.txt` and a name `XCONTENT_DATA` can hold, `XamEnumerate` gives them as
`XCONTENT_DATA` on the save device, and `XamContentCreateEx` mounts the folder. A
pack's fastfiles are localised: their picture table has an entry for each of the
eight languages the header's mask (`0x4DF`) names, and each sound alias as many sound
files, which the compile pass reads ([building.md](building.md#the-zone-crate)).

The multiplayer's "Downloadable content" (`xshowmarketplace`) asks for
`XamShowMarketplaceUI`, which shows the map packs, installed or not, and where a
missing one is added (`src/runtime/marketplace.rs`); without Xbox LIVE it asks for
the sign-in instead, and the notice says a network is chosen in the launcher.

## Files inside a package (`src/runtime/kernel/files.rs`)

A path under a mounted package resolves in the package directory, where files
are created, written, truncated and deleted as on NT. Every other path resolves
under the game root and is read-only, whatever disposition it is opened with
([runtime.md](runtime.md#files)).

## The device selector

`XamShowDeviceSelectorUI` writes device 1 as the choice, completes the
overlapped block and returns `ERROR_IO_PENDING`. The title's caller tests for
exactly that return and then polls `XGetOverlappedResult`; any other return,
success included, takes its "the player refused" path.

The memcard code keeps the device each controller saves to in a table of one
word per controller (`T_DATA_DeviceTable` in `title.toml`); zero means nobody has
chosen, which is what puts the prompt in front of the player. The console
remembers the choice in the profile, so it is made once ever. Here the table
starts empty at every launch, so the runtime hooks `Memcard_InitializeSystem`
and, when it returns, fills every empty entry with device 1. The table's address is known for the campaign only; in the
multiplayer build the seed does nothing.

## The profile (`src/runtime/kernel/profile.rs`)

MW2 keeps its own settings (controls, video, and what the player sets on the
first-boot calibration screens) in the two 1000-byte blobs the console reserves
for a title in the player's profile, `XPROFILE_TITLE_SPECIFIC1` and 2. It
writes them with `XamUserWriteProfileSettings` and reads them back at start-up,
with six system settings, through `XamUserReadProfileSettings`.

The runtime stores every setting the title writes in `saves/profile.bin` and
hands it back unchanged. That file is the first controller's player's; a
profile signed in at another controller ([gameplay.md](gameplay.md#signing-in))
has `profile_<id>.bin`. A setting is an id, a source and its bytes; nothing
interprets them. Settings never written (the six system settings among them)
are answered as unset, which is what an offline profile with nothing
configured looks like. An empty profile makes every launch a first boot, with
the calibration screens and defaults.

`XUSER_PROFILE_SETTING` is 40 bytes, as the title's reader walks it:

| offset | field |
|---|---|
| +0 | source; **zero means "not set"**, and the title checks it before anything else |
| +8 | user index |
| +16 | setting id; its top nibble is the type: 6 is a byte blob, anything else fits in the eight bytes at +32 |
| +32 | the value, or for a blob its size |
| +36 | for a blob, the address of its bytes |

A read returns a header (count, pointer to the entries) followed by the entries,
with blobs placed after the entry array and pointed to by their entries, so the
buffer size a caller needs depends on what is stored. A call with too small a
buffer gets the required size and `ERROR_INSUFFICIENT_BUFFER`, and callers size
their buffer with a first call.

`profile.bin` is `MW2PROF1`, a count, then id, source, length and bytes for each
setting, in host byte order for the header fields and the guest's byte order
for the values.

## Driving the first boot headlessly

The calibration screens accept nothing until their slider has moved, so a
scripted run has to push a stick. `MW2_INPUT_SCRIPT` (diagnostic builds) takes
stick directions with a hold time; the whole first boot (brightness,
horizontal margin, vertical margin, then the content notice) is:

    MW2_INPUT_SCRIPT="15:start,20:lx-:1,24:a,28:lx-:1,32:a,36:lx-:1,40:a,46:a"

## What the launcher changes

The launcher's PROFILES screen (`launcher/src/profile.rs`) edits two of these files
itself, without the title; each is copied to `<name>.backup` before its first
change.

**The multiplayer's stats.** A player's rank, unlocks and classes are one
buffer the title lays out by `mp/playerdata.def`. The online service keeps it
as `saves/online/user/<xuid>/mpdata`: a CRC-32 of the rest, high byte first,
then the buffer, 8188 bytes whose values are low byte first and which opens
with the layout's version (155) and checksum. The offline profile's is the
content package `saves/mpdata_<xuid>/`, the same with four bytes before and
one after. A file with another version or checksum is left alone. A profile
([gameplay.md](gameplay.md#signing-in)) has both, named by its number; the
screen shows it once, with the rank of each, and a change is made to both.
Stats under a number no profile has are listed as nobody's.

Where a value is in the buffer is the title's knowledge, in a signed fastfile,
as are the challenges' tiers and the ranks. `cargo xtask make playerdata-layout` reads
all three from a running multiplayer's memory and writes
`launcher/src/playerdata_layout.rs`, which is committed. From it:

| entry | change |
|---|---|
| RANK | `experience` to the start of the rank chosen, 1 to 70, or to the end of 70's; a file at that rank already keeps its own |
| PRESTIGE | `prestige` to the one chosen, 0 to 10 |
| UNLOCK EVERYTHING | each challenge's `challengeState` to one past its last tier and its `challengeProgress` to that tier's target; every bit of `titleUnlocked`, `iconUnlocked` and `killstreakUnlocked` |

RANK and PRESTIGE move with left and right, and are written as the screen is
left, by BACK or by the window closing; a file already holding what was chosen
is not written, nor copied to its backup. With the game running nothing is
written, since it writes its own copy as it ends.

The title's own console commands are the check on a change: `dumpPlayerData`
prints the whole buffer by name as the title reads it, `setPlayerData` and
`getPlayerData` take a path into it, `uploadStats` writes the file
(`MW2_CONSOLE`, `MW2_ENGINE_LOG=1`).

**The campaign's progress** is in the profile, in two of the title's
settings. Each is `SEMV`, two words, then numbered fields: a number, a type
and a value -- one byte (types 1 and 2), 32 bits (4 and 5), or a string (6) as
two 16-bit words (where it goes in the title's string area, and its room) and
its characters up to a zero.

- `0x63E83FFE`, the campaign's own: field 6 is `highestMission`, field 7
  `missionspecops`, fields `0x22` and `0x23` the highest difficulty each
  campaign and Special Ops mission was finished at, a digit per mission.
- `0x63E83FFF`, which both executables read: field `0x0E` is
  `percentcompleteso`, which despite its name is the number of Special Ops
  stars, and what the menus open the mission groups by.

The names are the title's, from its table of profile fields at `0x82011330`.

| entry | change |
|---|---|
| UNLOCK ALL MISSIONS | `highestMission` to 20 |
| ALL SPEC OPS STARS | the first 23 digits of field `0x23` to `4`, veteran, which is three stars, and the star count to 69 |

