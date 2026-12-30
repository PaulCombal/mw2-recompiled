# The runtime

`runtime/` is the host side of the recompilation. It stands in for the Xbox
360: it reserves the guest address space, loads the title's image, provides
the kernel and XAM imports, runs guest threads on host threads, and executes
the GPU command stream through Vulkan and the audio hardware through SDL.

MW2 links D3D9 and XAudio2 statically, so both are recompiled guest code. The
runtime meets the title at the kernel imports (`Vd*` for the GPU, `XAudio*` and
`XMA*` for sound) and, where it needs more than those show, by hooking
individual guest functions.

| topic | doc |
|---|---|
| the GPU seam: ring buffer, flip handshake, D3D9 hooks | [d3d9-seam.md](d3d9-seam.md) |
| shaders, textures, render targets | [shaders.md](shaders.md), [textures.md](textures.md), [rendering.md](rendering.md) |
| sound | [audio.md](audio.md) |
| saved games and the profile | [saves.md](saves.md) |
| networking and the online services | [multiplayer.md](multiplayer.md) |
| security fixes in the network code | [security.md](security.md) |
| switches | [switches.md](switches.md) |

## Guest address space

The recompiled code addresses memory as a 32-bit offset from one host base
pointer, so the whole 4 GiB guest space is a single reservation
(`guest_memory.*`). A guest pointer is dereferenced as `base + address`, with
nothing in between to translate or hook.

| guest range | contents |
|---|---|
| `0x82000000`..`PPC_IMAGE_BASE + PPC_IMAGE_SIZE` | the XEX image |
| image end .. `+ PPC_CODE_SIZE * 2` | the function table `PPC_LOOKUP_FUNC` indexes |
| `0x84600000`..`0xA0000000` | virtual heap (`NtAllocateVirtualMemory`, stacks, thread blocks) |
| `0xA0000000`..`0xC0000000` | physical heap (`MmAllocatePhysicalMemoryEx`), 512 MB |
| `0xC0000000`..`0xE0000000` | the same 512 MB again |

The physical range is exactly the console's 512 MB of RAM because the title
turns a virtual address into a physical one by masking off the top three bits,
which only round-trips when the heap ends at `0xC0000000`.

The console reaches its RAM through several address windows, and the title uses
two of them for the same bytes: D3D9 hands the command processor addresses
formed as `(address & 0x1FFFFFFF) - 0x40000000` (the `0xC0000000` window) and
later reads its own structures back through them. The second window is
therefore the same memory, not a copy: one shared memory object is mapped at
both `0xA0000000` and `0xC0000000`.

- **Linux**: the space is one `MAP_NORESERVE` anonymous mapping, backed on
  first touch; the physical bank is a `memfd` mapped `MAP_FIXED | MAP_SHARED`
  over both windows.
- **Windows**: a view can only replace a placeholder of exactly its size, so the
  space is reserved with `VirtualAlloc2(MEM_RESERVE_PLACEHOLDER)`, split at the
  two windows, the bank mapped into both with `MapViewOfFile3`, and the rest
  turned into an ordinary reservation. This needs Windows 10 1803 or later.
  Windows only backs committed pages, so the fault handler commits a reserved
  page (in 64 KB chunks) the first time the guest touches it, as Linux does by
  itself.

### Heaps

`kernel/memory.rs` keeps two heaps, virtual and physical. Freed blocks are merged
with their neighbours and reused first-fit, and are zeroed when handed out
again, as the console's pages come. Everything above a heap's high-water mark
has never been used and is already zero.

`MmAllocatePhysicalMemoryEx` aligns every block to at least 64 KB, whatever
alignment the caller asks for. The console serves physical memory in 64 KB
pages (16 MB for the largest requests), so a title never sees a large block at
an odd 4 KB offset, and MW2 depends on it: it takes one 444 MB block for nearly
all of its memory, asked for with 4 KB alignment, and on a base that is only
4 KB aligned its own sub-allocators corrupt the script compiler's data during
level loads.

`MmGetPhysicalAddress` (`kernel::to_physical`) is exactly the sequence the title
inlines: `(va & 0x1FFFFFFF) + (((va >> 20) + 0x200) & 0x1000)`.
`kernel::from_physical` goes the other way for the GPU side; it prefers the
physical heap, since everything the GPU is handed comes from there.

## Loading the image

The run (`src/runtime/run.rs`) gets the image one of two ways (`src/runtime/install/`):

- **A player's start** (no arguments): the executable works from its own
  folder. It reads `game/default.xex` or `game/default_mp.xex`, decrypts and
  decompresses the XEX2 in memory, where it has either (the `install` crate's
  `xex.rs` and `crypto.rs`, which the launcher and `cargo xtask` share), and
  takes the image only if its SHA-256 is the one `build.rs` baked in from the
  image in `mw2/`: another version has other code
  at other addresses, while every region's disc has this code under its own
  signed header (media id, version, region), so the file's own hash would turn
  them away. With no such executable there -- nothing installed,
  or an install of another version -- it starts `mw2-launcher` beside it and
  ends; installing is the launcher's ([building.md](building.md#the-launcher)).
- **A development run** names the image and the game folder:
  `./build/mw2 mw2/default.pe mw2/game`. The image is the flat PE that
  `cargo xtask` writes; the disc version also takes the disc's XEX
  itself, decrypted on the way in.

The campaign and the multiplayer are two executables, and the title's menus
go from one to the other with `XamLoaderLaunchTitle`, after leaving what the
other should know with `XamLoaderSetLaunchData` (1000 bytes it reads back at
its own start). Here they are two programs: the call ends the run, and once
the window and the sound are let go, and the ports the title and the online
service bound (the title's 1000, lan's and the relay's own port), it starts
`mw2-sp` or `mw2-mp` beside the running one, with the launch data in the
`MW2_LAUNCH_DATA` environment variable (`src/runtime/kernel/misc.rs`,
`src/runtime/install/`). The new program binds the same ports within a second
of its start, which can be before the old one has ended, and the title takes a
socket it cannot receive on for a fatal error, after which it starts itself
again. Windows lets only the program in front put another there, and by the
time the new one shows its window the old one's is gone: the run allows it
ahead, while its window is still there (`hand_over_front`), as the launcher
does before it starts a game. A development run only logs the request, since
nothing tells it where the other build and its image are.

Sys_Error, the title's way out of an error it cannot drop back from (one on
the fastfile thread, say), works the same way: it leaves its message in the
launch data, its kind at +4 and its text after it, and starts its own
executable again, whose menus show the message and clear it. A Sys_Error that
finds a message still there clears it and restarts with none, so an error the
start itself raises would restart the title for ever, a process each time: a
fastfile in another disc's language does it ("Language mismatch on download
content"). That second Sys_Error ends the run instead, and the error is shown
in a box once the window is gone (`src/hooks/sys_error_restart.rs`).

The image is copied to `PPC_IMAGE_BASE`, and every recompiled function from
`PPCFuncMappings` is written into the function table, so an indirect call
finds its target with `PPC_LOOKUP_FUNC`. The main thread then gets a 1 MB guest
stack and a thread block, and enters the XEX entry point (`T_ENTRY_POINT` in
`title.toml`). The guest never returns in practice. A run ends through
`run::request_exit` (the window closed, a run deadline), through a fault, or
when the title calls `HalReturnToFirmware`; the first two print the same
end-of-run reports.

## r13, the KPCR and thread ids

`r13` is the Xbox 360 thread pointer: it points into the KPCR, and the
recompiled code makes around 1100 r13-relative accesses. `kernel::create_thread_block`
allocates one block per guest thread:

| part | size | notes |
|---|---|---|
| KPCR | 0x8000 | `r13` points 0x4000 in, so negative offsets stay inside |
| KTHREAD | 0x1000 | also the thread object's dispatcher header |
| TLS | 0x200 | a copy of the image's TLS template (from the PE's TLS directory) |

| field | offset |
|---|---|
| `KPCR.TlsData` | r13 + 0 |
| `KPCR.CurrentThread` | r13 + 256 |
| `KPCR.CurrentProcessorNumber` | r13 + 268 (byte) |
| `KTHREAD.ThreadId` | KTHREAD + 332 |

Rules the block has to satisfy:

- The thread id must be real. The recompiled `GetCurrentThreadId` reads
  `[[r13 + 256] + 332]`, and IW4's render lock compares thread ids; with every
  thread reporting 0 the lock's owner test is always true and its ticket lock
  deadlocks. The main thread is id 1; created threads draw from 2 upwards, so
  code running from XAudio2's voice callbacks does not pass the title's "is
  this the main thread" checks.
- `TlsData` must point at a populated TLS block: the CRT hangs its per-thread
  allocator off it, and a null pointer sends every thread to one pool at
  address 0.
- The processor number must be the one the thread was put on. IW4 dispatches on
  the byte at r13+268 (the renderer's command-buffer jobs are only accepted on
  processors 1 and 2), and XAudio2's workers wait for each other by processor
  number. `ExCreateThread` takes it from the top byte of the creation flags and
  `KeSetAffinityThread` from its affinity mask, each a one-bit mask over the six
  hardware threads.

## Kernel and XAM imports

Every import is a function `__imp__<Name>` the recompiled code calls. The kernel
defines them with `kernel_import!(<Name>, ...)` in `src/runtime/kernel/`:

| file | what |
|---|---|
| `memory.rs`, `mod.rs` | virtual and physical memory, the heaps, thread blocks, APCs, the time stamp bundle |
| `objects.rs`, `sync_objects.rs` | the object table; events, semaphores, mutants, timers and the waits on them |
| `sync.rs` | critical sections, spinlocks, TLS slots |
| `threads.rs` | thread creation, resume, affinity |
| `misc.rs` | clocks, the timebase, delays, module queries, launch data |
| `files.rs` | file I/O |
| `content.rs`, `profile.rs` | content packages and the profile ([saves.md](saves.md)) |
| `input.rs` | gamepad |
| `video.rs` | `Vd*`, the GPU's kernel surface ([d3d9-seam.md](d3d9-seam.md)) |
| `xam.rs` | users, notifications, UI calls, sessions, enumerators and Live stand-ins |
| `net.rs` | XNet and Winsock |
| `audio.rs`, `xma.rs` | `XAudio*`, `XMA*`, the render driver and the XMA decoder's contexts ([audio.md](audio.md)) |

An import the recompiled code declares and nothing defines is a generated stub
(`kernel_stubs.rs`, `xtask/src/generate.rs`) that logs its name once and returns
0; the end-of-run report lists the stubs a run reached.

Two kernel exports are data, not functions, and nothing resolves them, so
`kernel::initialise` writes them into the image:

- **The time stamp bundle** (`T_DATA_TimeStampBundlePtr`): interrupt time,
  system time and a millisecond tick count, kept current by the runtime.
  `GetTickCount` reads it, so an unresolved pointer freezes the title's clock.
- **`KeDebugMonitorData`** (`T_DATA_DebugMonitorPtr`): a pointer to a zero word,
  as on a retail console. XAudio2's mixer calls through it when the word is not
  zero.

### Clocks

Every `mftb` reads `PPC_QueryTimebase`, a 50 MHz counter, and
`KeQueryPerformanceFrequency` reports 50 MHz. The console's timebase runs at
that rate and titles assume it without asking: MW2's server thread converts
ticks to milliseconds with a constant 1/50000. System time is 100 ns ticks since
1601.

### Calling guest code from the host

`kernel::call_guest` runs a guest function on the caller's stack, below its frame
and red zone, with the caller's r13. It restores MXCSR afterwards: the console
keeps the scalar and vector float modes in separate registers, x86 has one,
and the recompiled code tracks which mode it last set, so a callee that leaves
flush-to-zero on would make the caller's scalar code flush from then on.

### setjmp and longjmp

`Com_Error` leaves an error with the CRT's `longjmp` to the `setjmp` in the
thread's frame loop (the main loop, the renderer, the workers each have one).
Both recompiler configs name the pair (`setjmp_address`, `longjmp_address`), so
the recompiler emits host `setjmp`/`longjmp` there, saving the guest registers
at the `setjmp` and restoring them when the `longjmp` lands. Recompiled as
ordinary functions, the `longjmp` would return into the code that raised the
error, which carries on in a state the title never expects. A function that calls `setjmp`
keeps its registers in the context, where the host `longjmp` restores them,
although the others keep theirs in locals ([building.md](building.md)).

A host `longjmp` skips every host frame between the two, destructors included.
Runtime code that calls back into guest code -- a hook's `.original()`, an APC,
the scripted console -- must not hold a lock or an owning object across the
call.

## Threads

Each guest thread is a detached host thread with its own guest stack (what it
asked for, and at least 512 KB), thread block and `PPCContext` (`kernel/threads.rs`). Its host stack is
the size a C `pthread` gets, as the recompiled code nests deep on it:
glibc's default on Linux, which `RLIMIT_STACK` sets (8 MB), and on Windows what
the executable asks for (16 MB, `build.rs`). Rust's own default, 2 MB, is
not enough.

- `ExCreateThread` enters XAPI's thread-startup shim (its fourth argument) with
  the routine and context as arguments, not the routine itself: the shim
  installs the per-thread state the CRT and zlib allocate from.
- A thread created suspended waits on a resume gate. `NtResumeThread` opens it
  by handle, `KeResumeThread` by thread object (XAudio2 starts its mixing
  thread that way). `NtSuspendThread` reports success without suspending.
- A thread is a dispatcher object, signalled when it exits.

## Objects and waits

`kernel/objects.rs` is one object table for handles and guest objects, as the
console keeps it. `Nt*` calls name an object by handle and `Ke*` calls by the address
of its dispatcher header in guest memory; a header names its object by holding
the handle and a signature in its wait list. A header the title initialises
inline, with no kernel call, is taken up as a new object with the type and
signal state it holds, so a synchronization event made that way still
auto-resets.

Waits follow NT's dispatcher: one lock guards every object's state, a wait on
several objects (wait-any or wait-all) is satisfied atomically, and a waiting
thread sleeps until something it waits on is signalled. Timeouts follow NT's
convention: null waits forever, negative is relative, positive is an absolute
system time. Waiting on something that is not a dispatcher object (a file) is
always satisfied.

The one lock also holds the handle table and the headers, so a call takes it
once. A waiting thread has a condition variable of its own, registered with
every object it waits on, and is woken once a sleep however many of them are
signalled: a wake is a system call, and one for a thread that is awake already
costs most where the lock is wanted most.

Critical sections are the console's `RTL_CRITICAL_SECTION` in guest memory,
taken with an atomic on the lock count; only a thread that finds one held
sleeps, on its header as a synchronization event. A spinlock is a guest word
holding its owner's r13. IRQL and critical regions are no-ops.

### APCs and asynchronous reads

User APCs are queued per thread and delivered only when that thread enters an
alertable wait (`Ke/NtWaitFor*`, `KeDelayExecutionThread` with the alertable
flag), which then returns `STATUS_USER_APC`, as NT does. An `NtReadFile` with a
completion routine performs its transfer at delivery time, not at the call: the
title double-buffers on the assumption that a read it issued is still in
flight while it decompresses the other buffer.

### XOVERLAPPED

Asynchronous XAM calls take the console's `XOVERLAPPED`, which is not Win32's:
the result is at +0, the length at +4 and the event to signal at +12.
`kernel::complete_overlapped` fills it and signals the event, so a call that
completes inline still looks finished to a caller that polls or waits.

## Files

Guest paths look like `game:\zone\common.ff` or `\Device\Cdrom0\...`
(`src/runtime/kernel/files.rs`). The device prefix is split off and looked up in a mount table:

- A path under a mounted content package (`save0:` and the like, mounted by
  `content.rs`) resolves under that package's directory and may be created,
  written, truncated and deleted.
- Everything else resolves under the game root, which is the disc and
  read-only. Truncation depends on the path being writable, not on the
  disposition, so a disc file opened with `FILE_OVERWRITE_IF` is not emptied.

Resolution is case-insensitive, one component at a time. Deletion follows NT:
a file marked for deletion goes when its last handle closes. A read sees what
any handle wrote before it, as NT's does: nothing is read ahead or kept between
calls. Reads go through a
host buffer and are copied into guest memory, because a system call writing
into a page the GPU watch has made read-only fails instead of faulting (see
[the write watch](#the-fault-handler-and-the-write-watch)).

## Input

`src/runtime/kernel/input.rs` answers `XamInputGetState` from SDL3 gamepads, one per user index.
With the window open, the keyboard also drives the pad: Return is Start, Escape
Back, arrows the d-pad, Z/X/C/V are A/B/X/Y, Q/E the bumpers. The packet number
changes only when the state does, since the title reads a new packet as
"something changed". Diagnostic builds add scripted presses and the headless
walker ([switches.md](switches.md)).

## Networking

`src/runtime/kernel/net.rs` implements XNet and Winsock. Every call answers
definitively, since the title spins on "pending" answers (single player polls
`XNetGetTitleXnAddr`). The Ethernet link is reported down in the campaign and
up in the multiplayer, which refuses to start a match without one
(`MW2_NET_LINK` overrides). With an online service chosen, the title's sockets
and addresses go through it; see [multiplayer.md](multiplayer.md). Without one,
a title socket is a host UDP socket of the standard library's, made when it is
first bound or used, as a host binds a socket that sends before it is bound.
Ports below 1024 are shifted up by 30000, since binding them needs privileges.

## The fault handler and the write watch

`crash.rs` installs signal handlers on Linux and a vectored exception handler
on Windows. A fault is offered in turn to:

1. the `MW2_WATCH` write watchpoint (diagnostic builds, Linux only);
2. the GPU's write watch (`src/runtime/gpu/memory_watch.rs`);
3. on Windows, the first-touch commit of a reserved page.

What is left is a real fault. The report gives the guest address, what region
it is in (null page, function table slot, image, past the top of the space),
and a backtrace. The recompiled functions are ordinary `sub_XXXXXXXX` symbols
(exported on Linux, and only they: `build.rs`'s `--dynamic-list`), so the host
backtrace is the guest call stack; runtime frames print as `mw2-sp(+offset)`; on Windows frames are printed as `exe+offset` for `llvm-symbolizer`. A
`SIGTRAP` is a guest trap instruction, which IW4 uses for its asserts. A guest
divide never raises `SIGFPE`: it gives 0 where the host's would trap
([security.md](security.md)).
An indirect call to an address outside the code section is reported, and ends
the process, instead of reading past the function table
([security.md](security.md)), and so is one to an address inside it with no
recompiled function, instead of jumping to null.

**The write watch** tells the GPU side which pages of physical memory the
title has written. A page the GPU reads from is made read-only in both windows;
the first write faults once, marks the page written and makes it writable
again. It keeps a shadow copy of physical memory that draws read vertex data
from, and tells the texture cache when a texture's pages change
([rendering.md](rendering.md), [textures.md](textures.md)). Because the kernel
fails, rather than faults, a system call that writes into a read-only page,
nothing may have the host kernel write straight into guest memory: file reads
and received packets are copied in from a buffer of the runtime's own.

## Hooking guest functions

`title.toml` names every guest function and global the runtime hooks or reads,
once for each executable, since the campaign and the multiplayer are the same
engine built twice with every function somewhere else. XenonRecomp emits each
function as `__imp__sub_XXXXXXXX` with a weak alias `sub_XXXXXXXX`;
`guest_hook!(T_x, ...)` defines a strong `sub_` in its place, and
`T_x.original(ctx, memory)` calls the original.

Stores the recompiler marks as hardware-register writes (a store followed by
`eieio`) go through `ppc_mm_store_u32` from `config/mw2_hooks.rs`, which the
recompiled code is generated with. The store still lands in memory; stores into the XMA
window at `0x7FEA0000` are also passed to the decoder ([audio.md](audio.md)).

## Platform layer

`platform.*` holds what Linux and Windows spell differently: the timer
resolution (Windows is asked for 1 ms sleeps, since the title paces itself with
short sleeps), attaching a release build to the terminal it was started from,
thread ids, names and priorities, backtraces, and loading shared libraries. It
also supplies `roundevenf`, which the UCRT lacks. The other platform
differences are in the places that cannot go through it: guest memory, the
fault handler, sockets (`kernel/net.rs`, `online/`) and the Steam client's ABI.
