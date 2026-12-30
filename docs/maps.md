# Custom maps: converting a PC map

A map made for the PC game (IW4x, or the 2009 PC game: fastfile version 276) cannot be loaded by
the 360's multiplayer as it is: its structures are laid out for another compiler, its numbers
are little-endian, its shaders are PC shaders, its pictures are not tiled for the console's GPU,
and it leaves out what the PC game loads from its own files. The launcher converts one when it
is added (MAPS → ADD MAP, or `mw2-launcher --add-map`), with the map converter, `mapport/` (its
`NOTICE.md` credits the work it follows). What the game then does with a converted map is in
[gameplay.md](gameplay.md#game-data).

## Inputs

- the PC map: `<map>.ff`, and `<map>_load.ff` (its loading screen), `<map>.iwd` (a zip of its
  `.iwi` pictures) and `<map>.arena` (its names and teams) when they come with it; without an
  `.arena` the launcher writes one (`launcher/src/maps.rs`);
- the game's own fastfiles in `game/`, but for the custom maps installed there:
  `code_post_gfx_mp.ff` and `common_mp.ff`, which the game always has loaded, and the stock maps,
  which the conversion takes shader sets, render state, effects, sounds, animations, models and
  the teams from;
- the PC game's `.iwd` files, when the player has the PC game: a map made for it may use the
  pictures and sounds the game's own maps share without carrying them. The launcher takes the
  folder `MW2_PC_GAME` names (MAPS → PC GAME), else Steam's copy, which it writes there: the
  first Steam installation that has the game (its usual folders, the snap's and the Flatpak's;
  on Windows the registry's), in Steam's own folder or a library its `libraryfolders.vdf` names,
  at the folder the game's app manifest gives. Every `.iwd` in that folder and its subfolders but
  `usermaps/` and `mods/` is read, in the order of their paths (`game_iwds`). What the map's own
  `.iwd` has comes from it, the rest from there. Only the `.iwd` files are read: Steam's game is a 64-bit
  rebuild, and its fastfiles are not laid out as a 2009 PC map's.

## The tree

`src/reader.rs` reads a zone as the game's loader streams it, by the zone definitions
(`zone/defs/` for the 360, `zone/defs_pc/` for the PC), into a tree of nodes
(`src/tree.rs`):

- a `Struct` holds its bytes in its platform's layout; an embedded struct is a view of its
  owner's bytes; its pointers' targets are its `Children`;
- a pointer back to earlier data is a `Ref` (target, offset in it, element type); the writer
  works its value out anew from where the target was written;
- a temp-block asset's `Slot` is the pointer the loader makes for it, which later pointers name.

Nodes have identity: steps compare and mark nodes as themselves, and the order a tree is walked
in (`for_each`: depth first, a struct's embedded members, then its children) decides the order
assets go into the file. The writer (`write_tree`) streams a tree back out; written with
`keep_bytes`, a tree as read gives its zone back unchanged (`map-port roundtrip`), for every
stock multiplayer fastfile but `common_mp.ff`, whose animation data is read only roughly
(`lenient`): the conversion only looks things up in it.

## The conversion

`Porter` (`src/porter.rs`) turns the PC tree into the 360's, then `src/port.rs` writes it:

- **Structs** (`src/convert.rs`): each is rebuilt as the 360's struct of the same name, member by
  member, numbers big-endian; hooks handle what the platforms keep differently: world and model
  vertices (normals and tangents repacked to 10:10:10), placed models (packed axes), the culling
  trees' child offsets, the light grid's row headers, effect colours, water, glass.
- **Shader sets and materials** (`src/materials.rs`): PC shaders cannot run on the 360, so a shader
  set is swapped for the 360's own of the same name (a map ported from CoD4 names its sets as
  CoD4 did, then `.3x`, one from MW3 `.5x`: MW2's names, without it), or else for the nearest the
  stock files have that draws as the material does. How it draws is the material's own state, not
  the set's name: solid, cut out by its alpha, blended, added or multiplied. The state comes from
  the stock material of the same name and set, or else from another using that set and drawing
  the same way, solid or see-through by its draw order as the PC's is (`templates_ordered`). The
  two are drawn in passes of their own, and the game's list of the see-through models a view has
  is 1,024 bytes, an eighth of the solid ones': solid props put there fill it, and those past its
  end vanish and come back as the player walks. Its draw order, face culling, and how it tests,
  writes and is offset in the depth buffer stay the PC's (`with_depth`): with a decal's offset a
  solid prop shows through what is in front of it, and glass that writes depth hides what is
  behind it. But a material the stock files have, by its name and shader set, has the draw order
  it has there (`stock_drawn`): a map's copy can have its maker's, such as a sea drawn with the
  glass, which then covers the glass in front of it. Solid stays solid, though, and see-through
  stays see-through. The sun must have its
  own: the game also draws its glow at a fixed place on the screen, which only the culling of
  back faces hides.
- **Shader constants** (`fill_constants`): the game looks up each constant a set's shaders read by
  its name's hash in the material's table, with no end to the search, so one the material lacks
  is looked for through the memory after it, milliseconds for every draw. A material is given
  each constant its new set reads and the PC's lacks: the value the game's own material of that
  name has, if it has the shader set the PC material had; else the one that does nothing, from
  what the game's shaders compute (`idle_constant`): nothing moved, no depth added, white, no
  fading; else, for one that always does something, as a shine's, the value most stock materials
  have with the set.
- **Pictures** (`src/pictures.rs`, `src/images.rs`): read from the `.iwd` (DXT, plain, or wavelet:
  `src/wavelet.rs`), resized when the 360 cannot take them, normal maps made DXN, then tiled. A
  picture a stock map streams from the console's picture packs is taken from it instead.
  The map's pictures are counted as the 360 tiles them (but its loading screens, and those the
  stock files stream or the game has loaded); over 40 MB, the largest picture with mip levels
  loses its top one, again until they fit. A shine map counts double, so it goes first: its
  loss shows least. Lightmaps, reflection probes and cube maps count, but keep their levels.
  Past the 3,584 pictures the game has room for, with those of the files loaded beside the map,
  the map's smallest relief and shine maps, as many as are too many, become the flat ones the
  game has (`fit_pictures`, `src/port.rs`).
  Each is typed as what it was made, flat or a cube, not as the PC file says: some maps leave
  the type 0, and the game places the smaller levels of any type but flat as a cube's, six
  times too far, so that the surface is black or wrong but from close by.
  A picture missing, magenta stands in: a flat one, or a cube of six faces where a stock
  material on the same shader set reads a cube at that place (a sky's), which a flat picture
  would draw as garbage.
- **The world** (`src/world.rs`, `src/decals.rs`): decal layers merged into the ground under them as
  the 360's compiler does (composite materials), the surfaces put in the 360's order, their
  bounds and the culling trees' boxes filled in. A surface without a lightmap has the number 31;
  where its shader set here reads one (the lit, see-through one that hides an HDR portal), it
  gets the first: the game looks the list up unchecked, and past its end it draws with
  whatever texture description the memory there makes. A map with no lightmap at all is
  refused if it has such a surface.
- **From the stock files** (`src/stock.rs`, `src/teams.rs`): effects, animations, models and scripts
  a stock map has under the same name, the breakable parts the map's destructibles need, and the
  two teams' soldiers, flags and icons, which the 360 keeps in each map's file. A team MW2 has not
  (MW3's Delta, CoD4's Marines) is replaced by one it has, in the map's script and in the `.arena`
  the converter writes beside the map, which the launcher installs: the game takes the teams from
  the `.arena` first, and shows one it does not know with no name and no emblem. So too what every
  stock map carries and the game has not loaded, which a PC map leaves to the PC game's own
  files: sound aliases (explosions, footsteps, breathing, physics impacts: about 120) and the
  menus' award pictures; and the models it names that are in a stock map: the ghillie suits of
  its arena's `environment` (desert, arctic, urban or forest; the teams' script dresses a sniper
  in them), and those its entities name. A copy is made to stand alone (`Localize`): pointers
  back into the stock file are replaced by what they point at.
- **Scripts the map leaves to the game's files**: one the map's scripts call that neither the map
  nor the files always loaded have is copied from the stock map that has it, with the animations
  it names.
- **Sounds** (`src/sounds.rs`, `src/xma.rs`): an alias list a stock file has comes from it, audio and
  all. One no stock file has keeps the PC's numbers and plays the PC's audio, encoded as XMA,
  the only format the 360 game plays: a sound the map loads, or one the PC streams, from the
  map's or the PC game's `.iwd`, which becomes a loaded one (the 360 streams only from its disc).
  The audio is 16-bit PCM, in a `.wav` or as the PC map loads it, or MP3, in a `.mp3` or a
  `.wav` (`src/mp3.rs`: tags skipped, the encoder's delay and padding cut, as its info frame
  gives them).
  The encoder writes the subset of WMA Pro FFmpeg's decoder reads: 512-sample frames, one MDCT
  each, per-band scale factors, run-level coded coefficients, in 2,048-byte packets. A sound the
  game has loaded already is only named; one without audio gets the stock "null" alias's
  silence.
- **Sounds the game never plays** (`src/unplayed.rs`) are left out first. The game plays an alias
  by its name, which it finds whole (in an asset that points at the alias or names it, a script,
  its own code), composes in its code (a prefix and the surface underfoot: `step_run_plr_sand`,
  else `step_run_plr_default`), or composes in a script from strings it holds (the announcer:
  the team's voice prefix, `1mc_`, the line). A composed name begins as one of its strings does.
  So an alias goes when nothing names it whole, no alias that can play chains to it, and its
  first word, up to the first underscore, begins no word of any text the game holds: the map's
  scripts and other assets, the stock files' scripts, tables and aliases, the executable's
  strings (`default_mp.xex` beside the stock files; without it none goes). A map ported from
  CoD4 carries its announcer and faction music (`IW3_RU_1mc_…`, 775 aliases in IW4x's
  `mp_shipment`), which would take more than the room the game has for loaded sounds.

The assets are counted against the room the game has for each kind, with those of the files loaded
beside the map and those only another asset points at. A map past it is refused, naming the kind
and the count. The multiplayer's room for sounds and effects, and for the scripts it compiles, is
larger here than the console's (`src/hooks/asset_room.rs`), so such a map plays on this runtime
only; the 3,584 pictures and 1,536 models are the title's, whose texture streaming has a table
entry for each. The map's loading screen stays loaded and counts too, as does an asset a loaded
file only names and none has, for which the game keeps its default under that name (twelve menu
materials `patch_mp.ff` names). The menus leave `menu_background`, and a material for each map
their list showed: the 64 places of that list are kept free for them.

Stock maps not among the files the conversion takes from are scanned too, for effects and shader
sets the map uses and for the pictures they stream; they are read several at a time.

The file is written as an unsigned 360 fastfile (`src/fastfile.rs`): the pak table of the stock
pictures it streams, then the zone, deflated.

The surfaces of the brush models that move or break (docks, a collapsing building, window
panes) come after the static ones, so each such model's first surface moves by as many as
merging the decals adds to the static ones. The game sorts each model's surfaces in place
when a level starts: a wrong first surface draws static decals where the model is, and
reorders static surfaces under culling boxes that are no longer theirs.

One size in the zone's header is of data no file carries: the callback block, which the game
fills as it loads and never checks the end of, so that one too small is written past, over the
pictures after it. The writer counts what the game will take (`taken_at_load`,
`src/reader.rs`): 4 bytes a material texture, 4 a model surface, 16 a sound alias's file, and up
to 15 objects for each vertex declaration. The same count gives the stock files' own sizes, but
for the alignment.

The converted loading screen is written a second time as `<map>_preview.ff`, the picture the
game's menus show of the map: its `$levelbriefing` material alone, named `preview_<map>`,
as a stock map's picture is, and laid out as the downloadable maps' are in `dlc1_ui_mp.ff`
(a 2D material on the `,2d` shader set, one picture of one level). PC maps carry no such
picture; IW4x's arenas name one all the same (`mapimage`).

## Limits

- A fastfile of another version than 276, one made for a test build of the game among them, is
  refused.
- Sounds in a format other than 16-bit PCM and MP3 (ADPCM, 8-bit or float `.wav`, Ogg, FLAC)
  stay silent: they are not decoded. So do the sounds past the first 12 MB encoded (stock maps carry 4 to 8 MB of sounds),
  and an ambience track the 360's own replaces.
- Animations no stock file has are left out.
- IW4x's own maps take pictures from IW4x's shared `.iwd` files as well, which come with IW4x and
  not with the PC game: they are read when they are in the PC game's folder, where IW4x installs.
- Pictures the map takes from the PC game's own files, without the PC game: magenta stands in, or
  a flat normal map, or no shine. With it, a map can still name a picture neither has (one from
  another mod or game).
- A map's script can call what only later PC patches have; a stock map's own script replaces the
  PC's when there is one.

## The tool

`map-port` (in the release's `mw2-tools-<release>.zip`, or `cargo build --release -p
mw2-mapport`, in `target/release/`) runs the
converter and its checks from a terminal:

    map-port port <map.ff> <out dir> <stock dir> [PC game folder]
                                                   convert, the stock files from a folder
    map-port roundtrip <file.ff>...                read and write back: the same bytes
    map-port canonical <file.ff> <zone>            write as converted files are written
    map-port list <file.ff>                        the asset list
    map-port iwi <file.iwd> <picture> <out>        a picture as the converter reads it
    map-port fit <file.iwd> <picture> <limit> <out> a picture as the converter resizes it
    map-port xma <file.wav> <out>                  a sound encoded as the converter encodes it

`MAP_PORT_TIMES=1` puts the time before each line of `port`'s log.
