# Multiplayer

The disc carries two programs. `default.xex` is the campaign and special ops;
`default_mp.xex` is the multiplayer, a separate build of the same engine with its
own fastfiles, menus and maps. The runtime is the same for both; what differs is
the recompiled tree it is linked against and the table of guest addresses it
hooks.

    cargo xtask build --title mp
    MW2_CONSOLE="8:map mp_afghan" ./build-mp/mw2 mw2/default_mp.pe mw2/game

## One runtime, two titles

| | campaign | multiplayer |
|---|---|---|
| executable | `mw2/default.xex` | `mw2/default_mp.xex` |
| flat image | `mw2/default.pe` | `mw2/default_mp.pe` |
| recompiler config | `config/MW2.toml` | `config/MW2MP.toml` |
| switch tables | `config/mw2_switch_tables.toml` | `config/mw2mp_switch_tables.toml` |
| generated Rust | `ppc_rs/` | `ppc_mp_rs/` |
| build directory | `build/` (`build-release/`) | `build-mp/` (`build-mp-release/`) |

Both are the executables title update 6 makes of the disc's; the disc's own
are a build option with names of their own
([building.md](building.md#the-disc-version)).

`cargo xtask` takes `--title sp` (the default) or `--title mp`, and so does
`cargo xtask image`, which reads the PE section table from the image because the
two executables lay their sections out differently.

`config/MW2MP.toml` has its own `[main]` block: the multiplayer's addresses of
the register save/restore helpers and of `setjmp`/`longjmp`, and its own list
of jump-table functions (`cargo xtask image bounds`).

### `src/title.toml`

Every function in the two images sits at a different address. `src/title.toml`
is the only place the runtime names guest addresses, one table per title and
version (`[mp.tu6]`, `[sp.tu6]`, `[mp.tu0]`, `[sp.tu0]`). `build.rs` reads the table
of the title and version being built and writes it as Rust, which
`src/title.rs` includes and everything else refers to the `T_*` entries by:

| in Rust | is |
|---|---|
| `T_x.call(ctx, memory)` | the function as a guest caller reaches it, through its hook if it has one (`sub_<addr>`) |
| `T_x.original(ctx, memory)` | the recompiled function itself, for its own hook (`__imp__sub_<addr>`) |
| `guest_hook!(T_x, \|ctx, memory\| { ... })` | defines the hook (`src/guest.rs`) |
| `#[cfg(T_x)]` | set for each entry the table has |

A function's entry is its symbol, `"sub_<addr>"`. A data entry (`T_DATA_*`)
is a number, an ordinary `u32` constant in Rust, and is zero where the address is not
known for a title; code that reads one checks for zero. A function not located
in one title has no entry there, and the hook naming it is compiled out under
`#[cfg(T_x)]` (`T_DB_MissingAsset` in the multiplayer). The client-state offsets used by the
walk autopilot are known only for the multiplayer, since the campaign accepts
`setviewpos`; the save-device table is known only for the campaign.

### `cargo xtask image twin`

Locates the other executable's copy of a function by code, not by name. The two
images are one engine linked twice, so a function's instructions match except
for what the linker filled in: branch displacements and the 16-bit halves of
absolute addresses. Masking those out of the first N words gives a signature;
a unique match with the same `.pdata` size is the same function.

    cargo xtask image twin 820C3390 8227CF18     # campaign -> multiplayer
    cargo xtask image twin --table               # every function in title.toml
    cargo xtask image twin --reverse 823FF900    # multiplayer -> campaign

Several matches mean the first words are a common prologue; `--words` uses more.
A unique match of a different size needs reading before it is trusted.

## What the multiplayer needs from the runtime

**Every fastfile.** The campaign loads the level it is told to; the multiplayer
chooses its own map and zones. A zone whose file is missing makes the title
report a dirty disc and fail, so `cargo xtask` and the launcher extract every
`.ff` and `.pak` on the disc (about 5.9 GB), and the campaign's Bink movies
beside them ([gameplay.md](gameplay.md#movies)); the multiplayer plays none.

**A network link.** The multiplayer refuses to start any match without one, and
a system-link match is how it reaches a map. `XNetGetEthernetLinkStatus`
(`src/runtime/kernel/net.rs`) reports an active 100 Mb/s full-duplex link in the
multiplayer build and no link in the campaign build; `MW2_NET_LINK=0|1`
overrides either.

**Sessions through XAM.** The title's session, matchmaking and statistics calls
reach the kernel as XAM messages through `XMsgStartIORequest`, not as imports of
their own. `XSessionCreate` is app `0xFB`, message `0x000B0010`, with a 28-byte
buffer `{ session, flags, public slots, private slots, xuid, session info out,
nonce out }`. `src/runtime/kernel/xam.rs` fills the 60-byte `XSESSION_INFO`: an
8-byte session id, the 36-byte `XNADDR` from `XNetGetTitleXnAddr`, and a 16-byte
key. It must be filled: the title reads the session back, and an all-zero id is
treated as a Live error (`Com_Error(XBOXLIVE_LIVEERROR)`). A session id's top
bits mark its kind: clear for system link, `0x80` for a Live session. A session
asking for Live features (presence, stats, matchmaking, arbitration) is refused
with `X_ONLINE_E_SESSION_NOT_LOGGED_ON` unless the online service carries
lobbies, and the title then takes its offline path.

**Occlusion queries.** The renderer issues them (the sun glare test) and a job
worker polls for the result, so `EVENT_WRITE_ZPD` must always write its
sample-count record. See [rendering.md](rendering.md).

**No `setviewpos`.** The multiplayer refuses it, so a spot is reached by walking
there (`MW2_WALK_TO`, `MW2_WALK_PATH`; [switches.md](switches.md)).

## The online service

What the title's network calls reach is a backend the player chooses as the
game starts, `src/runtime/online/`. The kernel side (`src/runtime/kernel/net.rs`
and `xam.rs`) keeps everything Xbox-shaped -- `XNADDR`s, session keys,
sockets, ports -- and asks the service only for what a service does:

| call | purpose |
|---|---|
| `start()` | log in; false leaves the title offline |
| `local_id()` | where other players reach this one; unique and stable for the run |
| `account()` | who the player is, stable across runs; the XUIDs are built from it |
| `local_name()` | the name other players see (the title shows 15 characters) |
| `send`, `broadcast`, `receive` | unreliable datagrams, addressed by the title's own port numbers; broadcast reaches everyone who could join, never self |
| `advertise`, `next_join` | optional: system-link invitations as the title's `connect` console line |
| `friends`, `invite_friend`, `invite_friends` | optional: the friends screen's list and one invitation; or, without a list, everyone invited at once |
| `lobbies`, `set_joinable`, `next_invite` | optional: Xbox LIVE parties and private matches |
| `matchmaking`, `list`, `search`, `search_results` | optional: Find Game |
| `title_file` | optional: a file of the title's every player must share (the playlists) |

    MW2_NETWORK=none     # default: system link on this machine
    MW2_NETWORK=lan      # plain UDP between machines
    MW2_NETWORK=server   # through a relay server (MW2_SERVER)
    MW2_NETWORK=steam    # through the player's Steam client, or lan without it

The launcher's NETWORK screen writes it, with the server's address and
password, to `.env`, and shows what the chosen one allows: split screen everywhere (it is offline only),
System Link as far as the network reaches, Xbox LIVE parties and private
matches but on `none`, Find Game on `server` and `steam`, and whom
invitations reach. Every build has every backend; a backend is a function
that makes it (`lan::make`), and `online::get()` tries the chosen one's
list in `src/runtime/online/mod.rs` and keeps the first whose `start()` succeeds: `steam` is
Steam and then lan, so a player whose Steam is not running plays over the local
network instead, as another player (below). The log names the service. Only
steam joins the Flatpak Steam's namespace at the start
(`enter_service_namespace`).

With `none` there is no service, and the title's sockets are host UDP sockets, enough
for system link on one machine. Only one copy can have the title's ports then;
a second one's binds fail, which the title takes for a fatal error and restarts
on, so `NetDll_bind` leaves its sockets unbound and it plays without a network:
a receive on such a socket finds nothing waiting, where Winsock would refuse a
socket never bound, which the title would take for a fatal error too.

The player's rank is the profile's, whichever service he plays through
([gameplay.md](gameplay.md#signing-in)): the offline stats under his offline
XUID and, signed in to Live, the Live stats under his online one
([saves.md](saves.md)).

With a service, the title's sockets are the service's and nothing is
bound on the host, so several copies can run on one machine. A peer's 64-bit id
travels inside its `XNADDR` (in `abOnline`, behind the tag `MW2O`), and
`XNetXnAddrToInAddr` hands the title a stand-in IPv4 address in `10.0.0.0/8`
for it. Datagrams to a stand-in address or to broadcast go to the service;
datagrams to this machine's own address come straight back.

`online::frame()` runs once a frame on the title's main thread (from
`XamInputGetState`). It hands an accepted Live invitation to the kernel, or, for
a system-link join, types the commands the System Link menu would run followed
by the host's `connect` line.

A system-link host logs the line another machine joins with:
`online: hosting; another machine joins with "connect <xnaddr> <key> <id>
<public> <private> <nonce>"` -- the same command the title's server browser
issues after a search. `MW2_TRACE_ONLINE=1` logs every datagram through the
service (diagnostic builds).

### LAN and server

The two are one service, `src/runtime/online/players.rs`, over two transports
(its `Transport`): a transport opens, says where this copy is reached and which
copy on the machine it is (its slot), sends to one peer or to all, and hands
over what arrived. The service frames the title's datagrams, keeps who is
there, and carries the Xbox LIVE lobbies, so both have the same System Link
list and private matches.

`src/runtime/online/lan.rs`: plain UDP on the local network. Each copy sends from a
port of its own, the first free one above the shared port; broadcasts go to the
shared port, `MW2_LAN_PORT` (3074). A peer id is the IPv4 address in the top
bits and the port in the low 16. The log names the network connections found
and the one announced.

`src/runtime/online/server.rs`: a relay server (`relay/`, [relay.md](relay.md)) at
`MW2_SERVER`, with `MW2_SERVER_PASSWORD`. The copy says Hello, answers the
relay's challenge with the token it was given, which every later packet
carries, and gets its id, 48 bits; one that has none within five seconds does not start,
and the title stays offline. "To all" is everyone on the relay, and every
packet goes through it, so nobody needs an open port and nobody learns another
player's address. A thread says Alive every second, so a copy stays known while
the title is loading a map and not polling; a relay that forgot it answers
Unknown, and the copy says Hello again with the id it had. Its own port is
picked as lan's is, for the slot.

The account is the profile at the first controller
([gameplay.md](gameplay.md#signing-in)) plus the copy's slot, so a second
copy on one machine is a second player; `MW2_NAME` is another name for him than
the profile's. The log says so when another machine has the same account.

Every copy announces who it is and what can be joined once a second to
everyone the transport reaches. `MW2_LAN_JOIN=<name>` joins that player's party or lobby as soon as
it is seen, as choosing a friend and "Join Session" does on the console. The
lobby's "Invite friends" invites every player seen. As on the console, an
invitation is the player's to accept: a notice along the bottom of the screen
names who sent it (`src/runtime/notice.rs`), and the guide gains "Join
<name>'s game" above Resume, which accepts it as XAM's message would. That
stays for as long as the game it named is still the inviter's and can be joined
(an inviter not heard from for five seconds has left), until a newer invitation
replaces it, or until the player is in that game: the kernel keeps the ids of
the sessions the title has (`xam::in_session`), so the host's own lobby, whose
"Invite friends" reaches everyone seen, invites nobody already in it twice. A
diagnostics build started with `MW2_LAN_ACCEPT=1` accepts every invitation at
once.

### Steam

`src/runtime/online/steam/` talks to the Steam client the player already runs.
It loads the client library from the install -- on Linux the one the running
`steam` process has its `steamclient.so` mapped from, else the first of the usual
location, the snap and the Flatpak; `steamclient64.dll` from the registry's
`SteamPath` on Windows; `MW2_STEAM_ROOT` names the install instead -- and calls its
versioned interfaces through their vtables, as `libsteam_api` does. Nothing of
Valve's is built in or shipped; the Steamworks SDK is a reference for slots and
structures only. Another install's library than the running Steam's connects
halfway, then fails its first calls (`IClientUtils::GetSteamRealm returned
failure code 12`) and crashes.

**The Flatpak's Steam** runs in a process namespace of its own and tells its
clients apart by process id: a client outside it has its connection dropped. So
when the running Steam is in another process namespace, the game joins it
first thing in `main`, before any thread exists
(`online::enter_service_namespace`): `setns` through a pidfd into its user and
process namespaces together (the user namespace is the player's own, so no
privilege is needed), or one after the other on kernels that refuse both at
once. A process namespace takes in only children made after joining, so the
game forks: the child goes on as the game, and the parent waits, hands it
SIGTERM and SIGHUP, and exits with its status. The mount and network
namespaces stay the host's.

The game runs as Spacewar, app 480 (`MW2_STEAM_APPID`). The app id is put in the
environment before the library loads, because the client reads it at load time
and its networking has no interface to give otherwise. Environment variables the
client adds for SDL are taken back, since they would hide every physical
controller from a game Steam did not start.

- Players are SteamIDs; datagrams are `ISteamNetworkingMessages`, with the
  channel carrying the title's port.
- Every player starts in a friends-only lobby of their own. The lobby is what
  the title's broadcasts reach, so a game a member hosts shows in every other
  member's System Link list. Networking sessions are accepted only from lobby
  members, since Spacewar is shared by everyone, except by a host and in Find
  Game (below).
- System Link is also shared with every Steam player. A player hosting a
  system-link game is listed: an invisible lobby of its own (`mw2recomp` = the
  release's number (Versions, below), `host` = its SteamID; 250 members, since a search never
  returns a full lobby). It is listed while the title's hosted session is on,
  from its creation (SV_SpawnServer) or XSessionStart to its XSessionEnd or
  XSessionDelete -- a map change ends one and creates the next. A broadcast
  from a player who hosts nothing also goes to every host listed, worldwide;
  Steam is asked for the list at most every 2 s (a listing Steam would not
  make is asked for again every 5 s). The title broadcasts only to search for
  system-link games and to answer a search. What a stranger reaches:
  - a host, while it hosts: it accepts anyone's session, and its broadcasts
    reach the strangers whose sessions are open;
  - a player who searched, on the ports its searches went to, from a host it
    found, for the rest of the run. Anyone can make a listing, with any `host`, so a listed host is a
    stranger like any other; a stranger can also join a listing and, once its
    host leaves, keep it listed under the host's id (there is no kick);
  - a player who chose to join a listed host's game (sent to it on its own),
    for the rest of the run;
  - a player listed for Find Game, while it is, which is from opening Find
    Game, with no public slots yet;
  - a player in a Find Game game (`InGame`). A party's members reach each other,
    any can be the next host, and the title tells each copy only some of their
    addresses, so such a game takes anyone's link. This lasts until the title
    deletes the session, about 40 seconds after leaving the match: it queues
    the delete. A friend's private match gives its invited players the same
    session flags, so the host marks a Find Game session in the last bit of its
    id. Every player has the id, however they came, and it stays through a
    migration; a session without the mark takes no stranger's link and is not
    listed, whoever comes to host it.
  Everything else from a stranger is dropped as it arrives (`Reaches`), so a
  player who stops hosting is closed to the strangers it played with. Their
  sessions are not closed: a host's map change ends its game and starts the
  next at once. Xbox LIVE parties and private matches stay among friends.
- The advertised game is the newest hosted system-link session that is on;
  `kernel/xam.rs` (`publish_hosted`) chooses it and tells the service under one
  lock, so threads ending one session and creating another cannot reorder it.
- F6, or the Xbox LIVE lobby's "Invite friends", opens the friends screen
  (`src/runtime/friends.rs`): the friends running this game, then how many
  others are online and offline. A friend counts as running it when Steam says they play app 480 and
  their rich presence has `mw2recomp`, which every copy sets to its executable
  and release (`mp:<release>`, `sp:<release>`); the rest of Spacewar's players
  have no such key. A friend in the other executable, or on another release,
  is listed but cannot be invited: the campaign's Spec Ops invitations and the
  multiplayer's do not carry into each other. Steam's overlay would need
  Steam to have started the game. A sends Steam's lobby
  invitation (`InviteUserToLobby`), which the friend accepts in Steam's chat; a
  friend can also be invited from Steam's own friend list. Accepting moves the
  friend into the host's lobby. With another service the screen says that
  choosing friends needs Steam; LAN still invites everyone on the network.
- The host's lobby data carries what joins its game: `xsession`, the Xbox LIVE
  party or private match the host is in, which the friend's copy takes as an
  accepted Live invitation; otherwise `connect`, the host's system-link join
  line, which the friend's copy types. Either is acted on once per lobby
  entered, and again when the friend accepts another invitation to the lobby
  they are in: the host may have started another party since, or the friend
  left it.
- Steam cannot launch the game from an invitation (it would start Spacewar), so
  the friend must already be running it.

#### Two accounts on one machine

Two Steam installs, each logged in to its own account, can run side by side, so
one person can test Steam play with a copy on each: the snap and the Flatpak, for
example, keep separate data and logins.

Every Steam listens for its clients on `127.0.0.1:57343`. The Flatpak shares the
host's network, so whichever Steam starts second is left without that address:
it logs in as usual and reports nothing, but a game on it reaches the other Steam
and crashes in `steamclient.so`. The environment variable
`steam_master_ipc_name_override` gives a Steam and its clients another address.
Both must have the same value, and it must be set when that Steam starts: one
started without it has to be restarted.

    flatpak run --env=steam_master_ipc_name_override=127.0.0.1:57344 com.valvesoftware.Steam

A copy on that Steam names the install and the address; a copy on the other names
only its install. `MW2_STEAM_ROOT` keeps each copy on its own Steam, library and
process namespace alike. Each runs in a folder of its own, as its saves are
relative to it, and has the other options as usual:

    MW2_NETWORK=steam MW2_STEAM_ROOT=~/.var/app/com.valvesoftware.Steam/.local/share/Steam \
      steam_master_ipc_name_override=127.0.0.1:57344 mw2 ...
    MW2_NETWORK=steam MW2_STEAM_ROOT=~/snap/steam/common/.local/share/Steam mw2 ...

The log's `online: steam as "<name>"` says which account a copy reached. The
accounts must be Steam friends for an invitation. The two copies talk through
Steam on one machine, so this tests invitations, lobbies and host migration, not
a poor connection between players.
`cargo xtask run steam-two` runs both copies through a private match, Find Game,
an invitation or System Link by the menus' own scripts.

## Versions

Only copies of the same release and the same mods play together, by the title's own
checks (`src/hooks/network_version.rs`, `src/hooks/coop_version.rs`). The multiplayer's
protocol number (`sub_8230A3D8`, 136; 128 on the disc) carries the console's
online-update version in the high half; that update never runs here, so the high half
carries the network number instead: `version::network()`, 15 bits of a hash of the
release tag (`MW2_RELEASE_TAG`, or `dev` for a build without one) and, with mods enabled,
of the mods' fingerprint ([mods.md](mods.md#online)). Without mods it is the release's
alone. The low half stays the title's.

- System Link leaves a game of another protocol out of the list
  (CL_ServerInfoPacket).
- A host refuses a client of another protocol (SV_DirectConnect) with
  `EXE_SERVER_IS_DIFFERENT_VER`, "Server is a different version: &&1". The
  title fills in "1.4", every copy's build number; the runtime puts the host's
  release and mods there ("dev with mods: mp_test", "v0.9.1 without mods").
- A party host refuses a member of another protocol
  (PartyHost_HandleJoinPartyRequest); the member sees "Unable to join game
  session", the one message the title has for any refused party join.
- Find Game lists a game under the protocol (property `0x10000014`) and searches for
  its own, so a search finds no game of another protocol, on the relay as on Steam.
- The Steam listing's `mw2recomp` value is the same number, with `-tu0` on the
  disc version, and with mods the whole 64-bit number after it
  (`version::network_long`), so a search finds only games it can join; a friend's rich
  presence carries it too, and the friends screen says "On another release or mods" of
  one who cannot be invited.
- Spec Ops' online co-op has a check of its own, one protocol byte (27) in the
  "coopConnect" message, the same in every copy: the joining copy appends its 64-bit
  number, and the host refuses a message without its own (`coop_version.rs`).

So a copy a newer release replaces would search Find Game and find nobody. It is
told why instead: the multiplayer asks the launcher, when its online service starts,
whether a newer release is out (`mw2-launcher --newest`, which looks at GitHub at
most once a day: [building.md](building.md#updating-itself)), and with one out,
opening Find Game's popup (`popup_findgame`, through `Menus_OpenByName`) opens the
lobby's error popup instead, which IW's server once had the title open for a build
it had expired, saying "Please update to the latest version to access public
matchmaking.", and a notice along the bottom names the release and says the launcher updates
to it (`src/hooks/newer_release.rs`). Private matches and System Link stay open,
for friends on one release. A build without a release tag never asks, and an
answer that does not come, or says `unknown`, refuses nothing.

The console's own path for this, the "ez patch", is in the title but never runs:
the menus run `xcheckezpatch` before Find Game and Private Match, which downloads
`ez_patch_version.txt` and then `ez_patch`, a package of fastfiles that takes
precedence over the disc's `patch*` and `dlc*` zones, saves it, and restarts the
title (`sub_8230A408`). It runs only with the `ezpatch` dvar on, which no
configuration sets, and could only ever replace data, never the program.

## Find Game

PLAY ONLINE's Find Game works on the server service, where every player is on one
relay ([relay.md](relay.md)), and on Steam. On `lan` a search finds nothing and
there are no playlists to choose from, so opening Find Game there shows a notice
that says so, or, when Steam was chosen and could not be reached, that Find Game needs
Steam and a restart (`src/hooks/newer_release.rs`).

The title's matchmaking is Live's, not IWNet's: `iwnet_searching` is off, so
LSP stays unused. It goes:

1. `xstartlobby` takes the chosen playlist and creates a lobby's session with no
   public slots.
2. `XSessionSearchEx` (`000B001C`) asks for 50 sessions. On the console the search's
   meaning is decided on Live's servers, so `kernel/xam.rs` takes what the title passes: its
   contexts and integer properties must all match, and the room for the party
   (`0x1000001A`) is a lower bound. They are the game mode, ranked or not, the
   playlist, the protocol (so a search finds only its own release), the map packs
   and the playlists' version. The skill bounds are doubles, and are left out.
   The title sends procedure 8 or 9 and fills them in alike.
3. `XNetQosLookup` is answered from the search, at once: the round trip,
   and a wide line. The title reads nothing else of a probe, and drops a host over
   its limit, which starts at `ping_default_min` (50 ms) and rises by
   `ping_increment` every `ping_searches_per` searches.
4. It joins the nearest host over the party's own protocol, the one private
   matches use, or, after `session_advertiseFailedSearchCount` failed searches,
   opens its own lobby's public slots and goes on searching.
5. With a lobby of `party_minplayers`, open `party_minLobbyTime`, the host starts
   the match, and a player who finds it running joins it.

What a host lists comes from `XUserSetContext`, `XUserSetProperty` and the
session: the newest it hosts with matchmaking and stats, which leaves out the
party's own session (`0x29`). `XSessionJoinRemote` and `XSessionLeaveRemote` count
the players in it. Once started, a session that takes nobody (`0x400`) leaves the
list. A search takes a moment, so it stays pending on its overlapped block,
finished by `online::frame`, and `XMsgCancelIORequest` withdraws it, since the
title reuses the block.

The title update's playlists are named `playlists.patch2`, the disc's
`playlists.info`; both come from the relay ([relay.md](relay.md#playlists)), or
on Steam from the game (below). The
table's walk stops at the first playlist with no entries, so numbering starts at 0.

`XUserReadStats` returns nothing, so the title balances no teams by skill.

### On Steam

Nothing stands between the players, so `src/runtime/online/steam/` does what a relay does:

- A game is listed in an invisible lobby of its own, apart from System Link's:
  `mw2game` = the release's number, `host` = its SteamID, and `game` = the
  session, its slots and its numbers, in one value. It is made the first time the
  player hosts something to list, and is searchable while there is one.
- A search asks Steam for those lobbies, up to 200, and applies the relay's rule
  itself. Steam answers one list at a time, so it waits for a System Link search,
  and the other way round.
- The round trip is measured, not estimated: the search opens a link to each host
  it found, with one message on a port no title uses, and takes the link's ping.
  This also finds the route before the player joins. A host with no link within 4
  seconds cannot be reached and is left out. A list Steam has not given within 10
  seconds counts as empty.
- The playlists are built into the game from `relay/playlists.info`, so a release
  has one list, and a search finds only its own release.

What a stranger reaches is in [Steam](#steam) and [security.md](security.md).

## Host migration

The title moves a Live party, a lobby or a running match to another player by
itself. Nothing in the runtime decides who hosts; `kernel/xam.rs` answers
`XSessionMigrateHost` (`000B001E`) and the title does the rest over its own
packets, which reach every player the way its game traffic does. The system
version says `0x200ED800`, the lowest with both this call (`0x200CE900`) and
`XSessionModifySkill`, since the title sends neither on an older one. A
system-link game has no party, and ends with its host.

`XSessionMigrateHost` changes only the host's address: the session keeps its id
and key. The new host passes a player's index and gets the session's info back;
it sends that to the others (`sessinfo`), who pass it in with no player. The listing
moves by itself, since a copy lists what it hosts ([relay.md](relay.md)). On
Steam the old host gives the new one the lobby too (`SetLobbyOwner`), since a
friend invited to a lobby joins its owner's game.

A lobby moves whenever the title finds a better host, so the player who opened
it may not host the match: a host can change seconds after a lobby fills.

What happens to a running match depends on how the host goes:

| | what the title does | |
|---|---|---|
| Ends the game from the pause menu | `hostmigration_start`: the players rate each other, the server streams its game state to the best one (`mstart`, `mhead`, `mdata`), and everyone reconnects to it | the match goes on without the old host, who is back at the Xbox LIVE menu; a spawned player stays where it was |
| The title's own "we suck as host" check | the same | the match goes on |
| Leaves with `disconnect`, crashes, or loses the connection | no state is sent. Players notice after 12 seconds without a packet from the host, choose a new one among themselves (`findbest`, `nominee`, `migrateto`) | the match is lost; the lobby goes on and starts another |

The stream needs the old host alive, so the last row cannot be improved from
outside the title. `migration_limit` and `migration_timeBetween` end a match
that migrates too often.

`XSessionModifySkill` (`000B001F`) comes with the same version. It succeeds and
keeps nothing, as nothing here keeps a skill.

## Xbox LIVE private matches

A service whose `Lobbies()` is true (lan, server and steam) has the player signed in to
Xbox LIVE, which opens PLAY ONLINE: the party, PRIVATE MATCH, the lobby, START
GAME. No Live service is involved; `src/runtime/kernel/xam.rs` answers what the
title asks:

| | signed in to Live | offline (`none`) |
|---|---|---|
| sign-in state | 2, Live-enabled | 1, local |
| XUID | online `0x0009` over the account's low 48 bits; offline `0xE0...` over the same bits | offline `0xE0...` |
| privileges | all granted | all denied |

Signed in, every new notification listener for the Live area hears
`XN_LIVE_CONNECTIONCHANGED` (connection established), since the connection came
up before the title was listening. `XOnlineGetNatType` reports an open NAT.

**Sessions** are kept by session object. The newest one this machine hosts with
presence and invitations enabled -- the party's in the Xbox LIVE menu, the
private match's in its lobby -- is the joinable session; its 60-byte
`XSESSION_INFO` is handed to the service (`set_joinable`) whenever sessions
change. The host logs the console line that joins it:
`online: joinable; another machine joins with "xpartyjoin <xnaddr> <key> <id>"`.

**Invitations** the service returns (`next_invite`) become the console's accepted
invitation: `XN_LIVE_INVITE_ACCEPTED` is posted, then `XInviteGetAcceptedInfo`
returns it. One accepted before the title listens waits for its first Live
listener.

**Live storage** is on this machine under `saves/online/` (see
[saves.md](saves.md)). The title names files by server path
(`//title.<id>/t:<id>/<file>`, `//tuser.<id>/u:<xuid>/<id>/<file>`):

| directory | contents |
|---|---|
| `title/` | the title's own files -- message of the day, playlists. Each reads as empty, unless the service holds it (`title_file`) |
| `user/<xuid>/` | what the title uploads: the player's multiplayer rank and stats (`mpdata`), starting at level 1 |

Enumerations of Live title servers and downloadable content end at once, empty.

When a Live-signed-in player joins a system-link game, the title asks which
stats to use; the automatic join answers Live (`set useonlinestats 1`), so the
rank is the same in private matches and system link. With `none`, the Live menu
refuses as signed out: its popup's Sign In (`xsigninlive`) asks for the sign-in
screen with online profiles only, which there is none of, and the runtime shows a
notice along the bottom of the screen instead, saying a network is chosen under
the launcher's NETWORK (`src/runtime/notice.rs`). The title asks for that screen
nowhere else; the privilege checks it makes every frame are no sign of a player
wanting Live.

## Voice chat

The title links the Xbox voice engine (XHV) into itself. It records, detects
speech, encodes and decodes, sends its 10-byte voice packets on the game's own
socket, where the online service carries them with the rest, and plays remote
voices in its own sound mix. Of XAM it asks the headset alone, through four
imports, which `src/runtime/kernel/voice.rs` answers:

- `XamVoiceCreate(user, 15, &handle)` when a local player joins a voice
  session, and `XamVoiceClose` when they leave it.
- `XamVoiceSubmitPacket(handle, direction, packet)`: direction 1 is a buffer for
  20 ms of microphone, direction 0 a frame for the headset's earpiece. XAM marks
  a packet pending and completes it later by writing its status.
- `XamVoiceHeadsetPresent(handle)`, which the engine's thread calls every 10 ms
  before it reads any status: the microphone's packets are completed there, on
  that thread, at 16 kHz, encoded with the title's own ADPCM codec
  (`T_XHV_Codec`, from the state at `T_DATA_XhvCodecStart`), so both ends run
  the same code. It reports a headset while a microphone, or `MW2_VOICE_FILE`, is open, which the
  lobby's headset icon shows.

`MW2_VOICE` says what the microphone does. `off`, the default, opens none, and
the engine is given silence at a microphone's pace. `open` is the console's open
microphone: the engine's speech detection decides when the player talks. `push`
gives the engine silence except while T is held in the game's window. The
microphone is the first player's: the recording device `MW2_VOICE_DEVICE`
names, through SDL, or the default one when it is unset or names none plugged
in. The launcher's VOICE CHAT entry, on GRAPHICS & AUDIO and on the quick
setup's second step, writes `MW2_VOICE`: OFF removes the line. Its MICROPHONE
entry, on GRAPHICS & AUDIO, goes round DEFAULT and the devices SDL lists,
sorted by name, as SDL renumbers them every run, and while it is chosen opens
the device for a level meter (`launcher/src/microphone.rs`).

Remote voices play whatever `MW2_VOICE` says. The dashboard's voice settings,
which the engine reads and nothing writes, answer not muted, through the
speakers, volume 100 (`src/runtime/kernel/profile.rs`): unset, they would read
as volume 0. Through the speakers, the voices are in the game's mix, and the
earpiece's frames are completed unplayed. The engine registers a talker only with
the communications privilege, which the runtime gives the first player when a
network is chosen: with `MW2_NETWORK=none`, and for the profiles signed in at
the other controllers, there is no voice.

## Switches

| switch | effect |
|---|---|
| `MW2_NETWORK=none\|lan\|server\|steam` | which online service; the launcher's NETWORK |
| `MW2_SERVER=<host>[:<port>]` | server: the relay's address |
| `MW2_SERVER_PASSWORD` | server: the relay's password |
| `MW2_NET_LINK=0\|1` | Ethernet link reported down or up (default: up in the multiplayer, down in the campaign) |
| `MW2_NAME` | lan and server: the player's name |
| `MW2_LAN_PORT` | lan: the shared broadcast port (3074) |
| `MW2_LAN_JOIN=<name>` | lan: join that player's party or lobby when seen |
| `MW2_LAN_ACCEPT=1` | lan and server, diagnostics builds: accept every invitation at once |
| `MW2_STEAM_ROOT=<path>` | steam: the install to use, the folder holding `linux64/steamclient.so`, or `steamclient64.dll` on Windows; on Linux a Steam must be running from it |
| `MW2_STEAM_APPID` | steam: the app id to run as (480) |
| `MW2_TRACE_ONLINE=1` | log every datagram (diagnostic builds) |
| `MW2_VOICE=off\|open\|push` | voice chat's microphone: none (default), open, or push to talk on T |

The full list is in [switches.md](switches.md).
