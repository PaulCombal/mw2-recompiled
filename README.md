<p align="center">
  <img src="docs/images/readme/hero.svg" width="100%" alt="Modern Warfare 2, recompiled">
</p>

<p align="center">
  <b>Call of Duty: Modern Warfare 2 (2009) for the Xbox 360, recompiled for Linux and Windows.</b><br>
  The game's code is recompiled ahead of time, and its console graphics are translated for PC as it plays.<br>
  No game files are included. You need your own disc.
</p>

<p align="center">
  <a href="../../releases/latest"><img src="docs/images/readme/download.svg" alt="Download the latest release"></a><br>
  <sub>— or —</sub><br><br>
  <a href="https://recomplauncher.com/game/mw2-recompiled"><picture><source media="(prefers-color-scheme: dark)" srcset="https://recomplauncher.com/assets/press/launcher/badge-light.svg"><img alt="Get it on RecompLauncher" src="https://recomplauncher.com/assets/press/launcher/badge-dark.svg" height="36"></picture></a>
  <a href="https://quiverlauncher.com/apps/call-of-duty-modern-warfare-2-mw2-recompiled"><img alt="Get it on Quiver" src="docs/images/readme/quiver.svg" height="36"></a>
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/images/readme/multiplayer-menu.jpg" alt="The multiplayer menu"></td>
    <td width="50%"><img src="docs/images/readme/split-screen.jpg" alt="Four players in split screen on Afghan"></td>
  </tr>
</table>

<a id="features" href="#features"><img src="docs/images/readme/h-features.svg" alt="Features" height="56"></a>

<img src="docs/images/readme/features.svg" width="100%" alt="60 fps or more; any resolution, 720p to 4K and ultrawide; 1 to 4 players in split screen; online play, opt-in: Steam invites, LAN or a server; public matchmaking: Find Game on Steam or a server; custom mods: PC maps (beta) and console mods">

- **Campaign and multiplayer**, with split screen for up to four controllers.
- **Online with friends**: private matches and system link, through Steam invites or on your local network.
- **Sharper than the console**: any window size or fullscreen; drawn at 720p, 1080p, 1440p or 4K, in 16:9, 16:10 or 4:3 (down to 640x480 for a CRT TV), or 21:9 and 32:9 for ultrawide screens, the HUD at the screen's edges; antialiasing up to 8x; 16x texture filtering; sharper shadows; wider field of view.
- **Your profiles**: set your rank and prestige, unlock everything, open any mission.
- **Maps and mods**: maps made for the PC game (beta), and mods, Bot Warfare's offline bots among them ([below](#mods)).
- **Xbox 360-style controllers**, with rumble.

<a id="requirements" href="#requirements"><img src="docs/images/readme/h-requirements.svg" alt="Requirements" height="56"></a>

| You need | |
|---|---|
| **Game** | an ISO of the Xbox 360 disc, version 1.0.557: the USA/Europe, French, German, Italian or Spanish one. The launcher checks it and downloads title update 6 itself. |
| **System** | Linux or Windows, 64-bit, with a processor that has SSE4.2 (Intel since 2008, AMD since 2011) |
| **Graphics** | Vulkan 1.2 |
| **Disk** | 8 GB |
| **Controller** | required to play; the keyboard covers the menus |

<a id="install" href="#install"><img src="docs/images/readme/h-install.svg" alt="Install" height="56"></a>

1. **Download** it for your system from the [releases](../../releases/latest), and extract it anywhere.
2. **Install**: start `mw2-launcher`, choose INSTALL GAME and pick your ISO. The game is copied into `game/` and updated to title update 6, then a quick setup picks fullscreen and a resolution for your screen, and asks how to play online and about voice chat.
3. **Play**: PLAY CAMPAIGN or PLAY MULTIPLAYER. (`mw2-sp` and `mw2-mp` start the game directly.)

<a id="launcher" href="#launcher"><img src="docs/images/readme/h-launcher.svg" alt="The launcher" height="56"></a>

| Screen | |
|---|---|
| **PROFILES** | rename yourself or switch profile; set the multiplayer rank and prestige; unlock everything; open the campaign's and Special Ops' missions |
| **GRAPHICS & AUDIO** | fullscreen, aspect ratio, resolution, stretching, antialiasing, texture filtering, shadows, frame rate limit and field of view (below); voice chat and the microphone, with a level meter |
| **NETWORK** | how the multiplayer reaches other players: NONE (this PC only), LAN, SERVER or STEAM ([below](#online)) |
| **DOWNLOADABLE CONTENT** | adds the multiplayer's DLC, its two map packs, the Stimulus and Resurgence Packages, from their Xbox 360 downloads: the package itself, or the zip holding it (dropping it on the window works too) |
| **MAPS** *(beta)* | adds a map made for the PC game ([below](#mods)) |
| **MODS** | installs a curated mod (BROWSE), adds one from its zip file or web address, and turns mods on or off ([below](#mods)) |
| **CHECK FOR UPDATES** | installs a newer release over this one |
| **REPORT A BUG** | runs the game once with its log kept, writes a report and opens a new issue with your system filled in |

| Graphics | As on the console | Also |
|---|---|---|
| FULLSCREEN | | `F8` in the game |
| ASPECT RATIO | 16:9 | 16:10, 4:3, 21:9, 32:9 |
| RESOLUTION | 720p | 1080p, 1440p, 4K, or their 16:10 sizes (faster graphics cards); 640x480 to 2880x2160 in 4:3; 2560x1080, 3440x1440 (3408x1440 and thin bars) and 3840x1600 in 21:9; 3840x1080 and 5120x1440 in 32:9 |
| STRETCH | off, black bars on a screen of another shape | on, the picture fills it (for a CRT TV) |
| ANTIALIASING | 2x | 4x, 8x, off |
| ANISOTROPY | 1x to 4x | 2x to 16x at least (sharper ground and walls at a slant) |
| SHADOWS | console | 2x, 3x, 4x (smoother shadow edges; faster graphics cards) |
| FPS LIMIT | 60 | higher, or none |
| FOV | 65 | up to 120 |

<a id="mods" href="#mods"><img src="docs/images/readme/h-mods.svg" alt="Maps and mods" height="56"></a>

**Maps** *(beta)*. MAPS → ADD MAP converts a map made for the PC game (IW4x); it then shows in a private match under BONUS MAPS. Such maps borrow pictures and sounds from your copy of the PC game, which the launcher finds on Steam by itself (PC GAME). Some maps don't convert yet, and some that do don't play.

**Bots.** The game never had bots in multiplayer; the Bot Warfare mod adds them, and they play offline. Download its Xbox 360 build from [CoD Xenon's releases](https://github.com/codxenon/iw4-bot-warfare-xenon/releases), add the zip as it is under MODS → ADD FROM FILE, and set it to ENABLED MP. Host a SYSTEM LINK game (split screen holds four players at most) and open its menu with d-pad down.

**Mods.** Mods made for CoD Xe on the Xbox 360 are added the same way, from their zip. Online, a copy with mods plays only with players who have the same ones. To make one: [docs/mods.md](docs/mods.md).

<a id="online" href="#online"><img src="docs/images/readme/h-online.svg" alt="Online" height="56"></a>

Everyone runs `mw2-mp` from the same release, with the same NETWORK chosen in the launcher.

**Steam.** With Steam running, the game shows as *Spacewar*. SYSTEM LINK lists the games every Steam player hosts, worldwide, and anyone can join yours; FIND GAME finds a match among them. For a game among friends, host PLAY ONLINE → PRIVATE MATCH and choose *Invite friends* (or press `F6`): it lists your Steam friends who are playing. Your friend accepts in Steam's chat while their game is running. Other players see your Steam name. Without Steam running, it plays as LAN.

**Server.** Everyone on the same server sees each other's games in SYSTEM LINK, can join each other's private matches, and finds games together with FIND GAME, from anywhere. Whoever hosts a match plays in it. Enter the server's address and password under NETWORK; nobody but the server's owner needs to open a port. To run one, see [docs/relay.md](docs/relay.md).

**LAN.** For a system link game, one player hosts it from SYSTEM LINK, and the others find it listed there and join: nobody invites anyone. For a private match, the host goes to PLAY ONLINE → PRIVATE MATCH and chooses *Invite friends* in the lobby (or presses `F6`), which invites everyone on the network. The invitation shows at the bottom of their screen; they join from the guide (the Guide button, or `Home` on the keyboard).

**Voice chat.** Off unless you turn it on, under GRAPHICS & AUDIO: OPEN MIC sends your voice when you speak, PUSH TO TALK while you hold `T`. It works on Steam, a server or LAN; the others' voices come out of the game's sound.

Everyone must have the same release: the launcher updates it. Another release's games don't show in SYSTEM LINK, and joining one says *Server is a different version*.

<a id="safety" href="#safety"><img src="docs/images/readme/h-safety.svg" alt="Playing online safely" height="56"></a>

The known security bugs in the game's 2009 network code are fixed ([docs/security.md](docs/security.md)). It is still old code: play online only with people you trust.

- **Steam**: anyone on Steam can join a SYSTEM LINK game you host, and can reach your game while you host one. While you look for games in SYSTEM LINK, any game listed there can answer. Otherwise the game ignores traffic from anyone not in your lobby, and a private match is always among friends.
- **Server**: anyone on the server can join your games. The server sees all the traffic; the other players don't see your address.
- **LAN**: anyone on the same network can reach the game.

<a id="settings" href="#settings"><img src="docs/images/readme/h-settings.svg" alt="Settings" height="56"></a>

What the launcher sets is kept in a file named `.env` beside the executables, one setting per line. Environment variables work too.

| Setting | |
|---|---|
| `MW2_FULLSCREEN=1` | FULLSCREEN |
| `MW2_RENDER=<w>x<h>`, `MW2_SCALE=<2 to 4>` | ASPECT RATIO and RESOLUTION |
| `MW2_STRETCH=1` | STRETCH |
| `MW2_MSAA=<n>`, `MW2_NO_MSAA=1` | ANTIALIASING |
| `MW2_ANISOTROPY=<2 to 16>` | ANISOTROPY |
| `MW2_SHADOW_SCALE=<2 to 4>` | SHADOWS |
| `MW2_FPS_LIMIT=<n>` | FPS LIMIT; 0 is no limit |
| `MW2_FOV=<65 to 120>` | FOV |
| `MW2_MODS=<folder>[:sp\|:mp],...` | MODS: the mods that are on, folders in `mods/` beside the executables, each for the campaign, the multiplayer or both |
| `MW2_NO_AUDIO=1` | no sound |
| `MW2_LOG_FILE=mw2.log` | keeps the log, to attach to a bug report |

Saves are in `saves/` beside the executables.

<a id="developers" href="#developers"><img src="docs/images/readme/h-developers.svg" alt="Developers" height="56"></a>

Building, the source layout and how the runtime works: [docs/building.md](docs/building.md), [docs/runtime.md](docs/runtime.md), [docs/switches.md](docs/switches.md) and the rest of [docs/](docs/).

<a id="license" href="#license"><img src="docs/images/readme/h-license.svg" alt="License" height="56"></a>

[GPL-3.0-only](LICENSE) (`SPDX-License-Identifier: GPL-3.0-only`). It covers this project's own code: the runtime, tools, patches and build files. It grants nothing for the game: Activision's code and data, and the Rust generated from the game's executables, are not part of this repository and not under this license.

No game code or data is included; the builds only run with files from your own disc. Not affiliated with Activision, Infinity Ward, Microsoft or Valve.
