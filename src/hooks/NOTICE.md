# Notice

Three hooks follow CoD Xe (https://github.com/michaeloliverx/codxe), licensed under the GNU General
Public License v3.0: its `src/game/iw4/mp_tu6/` (`components/scr_parser.cpp`, `gsc.cpp`,
`sv_bots.cpp`, `symbols.h`, `structs.h`).

- `mod_scripts.rs` serves a mod's script where its `Scr_AddSourceBuffer` hook does.
- `script_functions.rs` offers its script functions under its names, with its arguments and
  answers, registered as it registers them (`Scr_GetFunction`, `Scr_GetMethod`,
  `Scr_RegisterFunction`).
- `bots.rs` makes a bot's command as its `SV_BotUserMove` does, from the same table of actions,
  and follows its weapon switch, ping and use-hold changes.

The guest addresses in `src/title.toml` for these hooks, and the offsets of the structures they
read (a usercmd, a client, a player state, a weapon's definitions), are CoD Xe's for the same
executable: each function address is a function's start in this one, and the weapon, ping and
name offsets were read back in play. The code is written for this runtime; none of CoD Xe's is
copied.
