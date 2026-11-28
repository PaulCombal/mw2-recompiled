// The GPU's input, captured and replayed (diagnostics builds only):
//
//   MW2_CAPTURE_GPU=<dir>:<after presents>:<presents>  what the command processor
//       reads, from the swap packet <after presents> for <presents> more: a snapshot
//       of guest memory and of its own state, the ring, every page as the title had
//       written it when the GPU side read it, and what else the title did to the
//       consumer (image-pool moves, satisfied waits)
//   MW2_REPLAY_GPU=<dir>   feeds that back to the command processor with no title
//       running (src/runtime/gpu_replay.rs drives it; this file is its hook)
//
// A position is (batch, packet): the ring batch the consumer took, counted from the
// capture's start, and the packet in it, counted from 1 over every packet it
// executes, those in indirect buffers included; 0 is before the batch's first.
// docs/rendering.md (Checking) gives the files.
//
// The command processor, the arena, the texture cache, the memory watch and the image
// pool call the note_ functions at what they read and write; each is a flag's load
// unless a capture or a replay is on. The state is the consumer's, behind one lock that
// the replay driver's and the end of the run's calls take too.

use crate::env;
use crate::log::{c_string, log_info, log_warn};
use crate::runtime::crash;
use crate::runtime::gpu::command_processor::{self as cp, REGISTER_APERTURE};
use crate::runtime::gpu::registers::REGISTER_COUNT;
use crate::runtime::gpu::{arena, gpu, image_move, memory_watch};
use crate::runtime::guest_memory::{self, APERTURE_BASE, PHYSICAL_BASE, PHYSICAL_END, mw2_kernel_physical_top};
use crate::runtime::kernel;
use std::collections::{HashMap, VecDeque};
use std::ffi::CStr;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::thread::JoinHandle;

const FORMAT_VERSION: u32 = 2;
const PAGE: usize = 4096;
const PAGES: usize = 1 << 20; // the whole guest space
const BANK_FIRST: u32 = PHYSICAL_BASE >> 12; // the physical bank's pages
const BANK_PAGES: u32 = (PHYSICAL_END - PHYSICAL_BASE) >> 12;
const APERTURE_FIRST: u32 = REGISTER_APERTURE >> 12;
const APERTURE_LAST: u32 = (REGISTER_APERTURE + REGISTER_COUNT * 4 - 1) >> 12;
// What the capture holds for a page whose bytes the replay cannot know without being
// given them: no page hashes to it.
const UNKNOWN: u64 = 0;

// Set on the consumer; read inline where the GPU side reads and writes.
static CAPTURING: AtomicBool = AtomicBool::new(false); // from the snapshot to the end of the last batch
static REPLAYING: AtomicBool = AtomicBool::new(false); // MW2_REPLAY_GPU
static COUNTING: AtomicBool = AtomicBool::new(false); // either of them: positions are kept

#[inline(always)]
pub fn capturing() -> bool {
    CAPTURING.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn replaying() -> bool {
    REPLAYING.load(Ordering::Relaxed)
}

#[inline(always)]
fn counting() -> bool {
    COUNTING.load(Ordering::Relaxed)
}

/// A page's hash: content-addressing the blobs and telling a page that changed. Four
/// lanes of xxHash64's round, which keeps up with memcpy.
fn page_hash(bytes: &[u8; PAGE]) -> u64 {
    const K1: u64 = 0x9E3779B185EBCA87;
    const K2: u64 = 0xC2B2AE3D27D4EB4F;
    const K3: u64 = 0x165667B19E3779F9;
    let mut lane = [K1.wrapping_add(K2), K2, 0, 0u64.wrapping_sub(K1)];
    for block in bytes.chunks_exact(32) {
        for (i, word) in block.chunks_exact(8).enumerate() {
            let word = u64::from_ne_bytes(word.try_into().unwrap());
            lane[i] = lane[i].wrapping_add(word.wrapping_mul(K2)).rotate_left(31).wrapping_mul(K1);
        }
    }
    let mut h = lane[0]
        .rotate_left(1)
        .wrapping_add(lane[1].rotate_left(7))
        .wrapping_add(lane[2].rotate_left(12))
        .wrapping_add(lane[3].rotate_left(18));
    for v in lane {
        h = (h ^ v.wrapping_mul(K2).rotate_left(31).wrapping_mul(K1)).wrapping_mul(K1).wrapping_add(K3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(K2);
    h ^= h >> 29;
    h = h.wrapping_mul(K3);
    h ^= h >> 32;
    if h == UNKNOWN { 1 } else { h }
}

// The second window of the physical bank is the same bytes as the first.
fn normalised(address: u32) -> u32 {
    if address >= APERTURE_BASE { address - (APERTURE_BASE - PHYSICAL_BASE) } else { address }
}

// The pages [first, last] of a range at a guest address.
fn page_range(address: u32, bytes: u64) -> std::ops::RangeInclusive<u32> {
    let last = (u64::from(address) + bytes - 1).min(0xFFFF_FFFF) as u32;
    (address >> 12)..=(last >> 12)
}

fn load_page(page: u32) -> Box<[u8; PAGE]> {
    let mut copy = Box::new([0u8; PAGE]);
    guest_memory::memory().load_bytes(page << 12, &mut copy[..]);
    copy
}

// ---- the capture's files, written by a thread of their own

#[derive(Clone, Copy)]
enum Output {
    Index,
    Ring,
    Blob,
    BlobIndex,
    State,
}
const FILE_NAMES: [&str; 5] = ["capture.idx", "ring.bin", "pages.blob", "pages.idx", "state.bin"];

#[derive(Default)]
struct Queue {
    items: VecDeque<(Output, Vec<u8>)>,
    queued: usize,
    closing: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    work: Condvar,
    room: Condvar,
    failed: AtomicBool,
}

struct Writer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn open(dir: &str) -> Option<Writer> {
        let _ = std::fs::create_dir_all(dir);
        let mut files = Vec::new();
        for name in FILE_NAMES {
            match File::create(Path::new(dir).join(name)) {
                Ok(file) => files.push(BufWriter::new(file)),
                Err(_) => {
                    log_warn!("capture: cannot write %s/%s", c_string(dir).as_c_str(), c_string(name).as_c_str());
                    return None;
                }
            }
        }
        let shared = Arc::new(Shared::default());
        let thread = {
            let shared = shared.clone();
            std::thread::spawn(move || Writer::run(&shared, files))
        };
        Some(Writer { shared, thread: Some(thread) })
    }

    // Waits while 256 MB are queued: the snapshot is most of physical memory.
    fn push(&self, output: Output, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let mut queue = self.shared.queue.lock().unwrap();
        while queue.queued >= 256 << 20 {
            queue = self.shared.room.wait(queue).unwrap();
        }
        queue.queued += bytes.len();
        queue.items.push_back((output, bytes));
        self.shared.work.notify_one();
    }

    fn close(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.shared.queue.lock().unwrap().closing = true;
            self.shared.work.notify_one();
            let _ = thread.join();
        }
    }

    fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    fn run(shared: &Shared, mut files: Vec<BufWriter<File>>) {
        crash::register_thread(c"gpu capture writer");
        let mut queue = shared.queue.lock().unwrap();
        loop {
            while !queue.closing && queue.items.is_empty() {
                queue = shared.work.wait(queue).unwrap();
            }
            let Some((output, bytes)) = queue.items.pop_front() else { break };
            drop(queue);
            if files[output as usize].write_all(&bytes).is_err() {
                shared.failed.store(true, Ordering::Relaxed);
            }
            queue = shared.queue.lock().unwrap();
            queue.queued -= bytes.len();
            shared.room.notify_all();
        }
        drop(queue);
        for file in &mut files {
            if file.flush().is_err() {
                shared.failed.store(true, Ordering::Relaxed);
            }
        }
    }
}

// ---- the capture, all of it the ring consumer's

const DIRTY: u8 = 1; // the consumer wrote it: looked at again at its next read
const OWN_PENDING: u8 = 2; // and the replay will hold what it holds now

#[derive(Default)]
struct Capture {
    read: bool,
    wanted: bool,
    started: bool,
    dir: String,
    after: u64,
    presents: u64,
    writer: Option<Writer>,

    // Per page of the guest space: the hash of what the replay will hold there, the
    // batch it was last looked at in (+1), the flags above; per page of the bank, the
    // watch's count of writes it has accounted for.
    held: Vec<u64>,
    examined: Vec<u32>,
    flags: Vec<u8>,
    writable: Vec<bool>,
    seen_loose: Vec<u32>,
    zero_hash: u64,
    ring_first: u32, // the ring's pages: its dwords are kept apart
    ring_last: u32,

    blobs: HashMap<u64, u32>,
    blob_buffer: Vec<u8>,
    blob_index: String,

    batch: u32,
    packet: u32,
    lines: String, // the batch's page and event lines
    page_lines: u32,
    event_lines: u32,
    ring_dwords: u32,

    aperture_at_start: Vec<u8>,
    aperture: HashMap<u32, u32>,
    arena_block: u32,

    total_ring: u64,
    total_versions: u64,
    total_own: u64,
    total_events: u64,
    pool: u64,
    waits: u64,
    wait_timeouts: u64,
    aperture_reads: u64,
    arena_blocks: u64,
    snapshot_pages: u64,
    touched: u64,
}

// strtoull's reading: leading blanks, then the digits there are.
fn leading_number(text: &str) -> u64 {
    let text = text.trim_start();
    let text = text.strip_prefix('+').unwrap_or(text);
    text.bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0u64, |value, digit| value.saturating_mul(10).saturating_add(u64::from(digit - b'0')))
}

impl Capture {
    fn writer(&self) -> &Writer {
        self.writer.as_ref().expect("the capture's writer")
    }

    fn read_switch(&mut self) {
        if self.read {
            return;
        }
        self.read = true;
        let Some(text) = env::text(c"MW2_CAPTURE_GPU") else { return };
        let all = text.to_string_lossy().into_owned();
        if all.is_empty() {
            return;
        }
        let second = all.rfind(':');
        let first = match second {
            Some(second) if second > 0 => all[..second].rfind(':'),
            _ => None,
        };
        let (Some(first), Some(second)) = (first, second) else {
            log_warn!("capture: MW2_CAPTURE_GPU=%s is not <dir>:<after presents>:<presents>", text);
            return;
        };
        self.dir = all[..first].to_string();
        self.after = leading_number(&all[first + 1..]);
        self.presents = leading_number(&all[second + 1..]);
        self.wanted = !self.dir.is_empty() && self.presents > 0;
        if self.wanted {
            log_info!(
                "capture: the GPU's input from swap packet %llu for %llu more into %s",
                self.after,
                self.presents,
                c_string(self.dir.as_str()).as_c_str()
            );
        }
    }

    fn blob(&mut self, bytes: &[u8; PAGE], hash: u64) -> u32 {
        let next = self.blobs.len() as u32;
        let id = *self.blobs.entry(hash).or_insert(next);
        if id == next {
            self.blob_buffer.extend_from_slice(bytes);
            self.blob_index += &format!("{id} {hash:016x}\n");
            if self.blob_buffer.len() >= 4 << 20 {
                self.flush_blobs();
            }
        }
        id
    }

    fn flush_blobs(&mut self) {
        let (buffer, index) = (std::mem::take(&mut self.blob_buffer), std::mem::take(&mut self.blob_index));
        self.writer().push(Output::Blob, buffer);
        self.writer().push(Output::BlobIndex, index.into_bytes());
    }

    fn version(&mut self, page: u32, bytes: &[u8; PAGE], hash: u64, own: bool) {
        let blob = self.blob(bytes, hash);
        self.lines += &format!("{} {page:05x} {blob}{}\n", self.packet, if own { " own" } else { "" });
        self.page_lines += 1;
        self.total_versions += 1;
        self.total_own += u64::from(own);
    }

    fn event(&mut self, text: String) {
        self.lines += &text;
        self.event_lines += 1;
        self.total_events += 1;
    }

    fn in_ring(&self, page: u32) -> bool {
        page >= self.ring_first && page <= self.ring_last
    }

    // A page the GPU side reads: stored when the replay would hold anything else there,
    // or when the title wrote it since, even with the bytes it held -- the replay's
    // write is then seen by the watch as the title's was.
    fn examine(&mut self, page: u32) {
        let stamp = self.batch + 1;
        let bank = page.wrapping_sub(BANK_FIRST) < BANK_PAGES;
        let loosened = if bank { loosened(page) } else { 0 };
        let written = bank && loosened != self.seen_loose[(page - BANK_FIRST) as usize];
        let at = page as usize;
        if self.examined[at] == stamp && self.flags[at] & DIRTY == 0 && !written {
            return;
        }
        if self.in_ring(page) {
            return;
        }
        self.examined[at] = stamp;
        if bank {
            self.seen_loose[(page - BANK_FIRST) as usize] = loosened;
        }
        let copy = load_page(page);
        let hash = page_hash(&copy);
        let flags = self.flags[at];
        self.flags[at] = 0;
        if hash == self.held[at] && !written {
            if flags & OWN_PENDING != 0 {
                self.version(page, &copy, hash, true);
            }
            return;
        }
        self.touched += u64::from(hash == self.held[at]);
        self.held[at] = hash;
        self.version(page, &copy, hash, false);
    }

    fn start(&mut self) {
        let Some(writer) = Writer::open(&self.dir) else {
            self.wanted = false;
            return;
        };
        self.writer = Some(writer);
        self.zero_hash = page_hash(&[0; PAGE]);
        self.held = vec![self.zero_hash; PAGES];
        self.examined = vec![0; PAGES];
        self.flags = vec![0; PAGES];
        self.seen_loose = (0..BANK_PAGES).map(memory_watch::loosened).collect();

        let (ring_base, ring_dwords, write_back) = gpu::ring_layout();
        self.ring_first = ring_base >> 12;
        self.ring_last = (ring_base + ring_dwords * 4 - 1) >> 12;
        let top = mw2_kernel_physical_top.load(Ordering::Acquire);

        let mut header = format!("mw2 gpu capture {FORMAT_VERSION}\nafter {} presents {}\n", self.after, self.presents);
        header += &format!(
            "ring {:08x} {ring_dwords}\nwriteback {:08x}\ntop {top:08x}\n",
            kernel::to_physical(ring_base),
            if write_back != 0 { kernel::to_physical(write_back) } else { 0 }
        );

        // Every page of physical memory in use that is not zero, and the aperture's.
        let mut pages = String::new();
        for page in (BANK_FIRST..top >> 12).chain(APERTURE_FIRST..=APERTURE_LAST) {
            let copy = load_page(page);
            let hash = page_hash(&copy);
            if (APERTURE_FIRST..=APERTURE_LAST).contains(&page) {
                self.aperture_at_start.extend_from_slice(&copy[..]);
            }
            if hash == self.zero_hash {
                continue;
            }
            self.held[page as usize] = hash;
            pages += &format!("{page:05x} {}\n", self.blob(&copy, hash));
            self.snapshot_pages += 1;
        }
        header += &format!("snapshot {}\n", self.snapshot_pages);
        header += &pages;
        self.writer().push(Output::Index, header.into_bytes());
        self.writer().push(Output::State, cp::save());
        self.arena_block = arena::save().block;

        self.started = true;
        CAPTURING.store(true, Ordering::Relaxed);
        COUNTING.store(true, Ordering::Relaxed);
        self.batch = 0;
        self.packet = 0;
        log_info!(
            "capture: started at swap packet %llu: %llu pages in the snapshot, physical memory to %08X",
            cp::swaps_parsed(),
            self.snapshot_pages,
            top
        );
    }

    fn finish(&mut self, why: &CStr) {
        self.writer().push(Output::Index, format!("end {}\n", self.batch).into_bytes());
        self.flush_blobs();
        let mut writer = self.writer.take().expect("the capture's writer");
        writer.close();
        CAPTURING.store(false, Ordering::Relaxed);
        COUNTING.store(false, Ordering::Relaxed);
        self.wanted = false;
        // More numbers than a log line takes: formatted here.
        let line = format!(
            "{} ({}): {} batches, {} ring dwords, {} page versions ({} the consumer's own, {} rewritten unchanged), {} \
             distinct pages ({} MB), {} events: {} image-pool moves, {} waits ({} timed out), {} aperture reads, {} arena \
             blocks{}",
            self.dir,
            why.to_string_lossy(),
            self.batch,
            self.total_ring,
            self.total_versions,
            self.total_own,
            self.touched,
            self.blobs.len(),
            (self.blobs.len() * PAGE) >> 20,
            self.total_events,
            self.pool,
            self.waits,
            self.wait_timeouts,
            self.aperture_reads,
            self.arena_blocks,
            if writer.failed() { "; WRITING FAILED" } else { "" }
        );
        log_info!("capture: %s", c_string(line).as_c_str());
        self.held = Vec::new();
        self.examined = Vec::new();
        self.flags = Vec::new();
        self.seen_loose = Vec::new();
        self.blobs = HashMap::new();
    }
}

// How often the watch has seen the title write a page of the bank, and whether that is
// more often than the capture has accounted for.
fn loosened(page: u32) -> u32 {
    if page.wrapping_sub(BANK_FIRST) < BANK_PAGES { memory_watch::loosened(page - BANK_FIRST) } else { 0 }
}

// ---- the replay

/// A page to write before the packet, or with `own`, one the consumer writes itself, to
/// be found as captured at its next read.
pub struct ReplayPage {
    pub packet: u32,
    pub page: u32, // guest address >> 12
    pub own: bool,
    pub bytes: &'static [u8; PAGE],
}

pub const POOL: u32 = 1; // a: destination, b: source, c: size, d: stream constant, e: frame
pub const WAIT: u32 = 2; // a: memory, b: address, c: value, d: polls, e: timed out
pub const APERTURE: u32 = 3; // a: register, b: value
pub const ARENA: u32 = 4; // a: block (physical)

/// What else the title did to the consumer, at a packet: its fields by kind.
#[derive(Clone, Copy, Default)]
pub struct ReplayEvent {
    pub kind: u32,
    pub packet: u32,
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub d: u32,
    pub e: u64,
}

/// A batch's journal, in packet order.
pub struct ReplayBatch {
    pub pages: Vec<ReplayPage>,
    pub events: Vec<ReplayEvent>,
}

/// WAIT_REG_MEM as the capture saw it go.
#[derive(Clone, Copy, Default)]
pub struct Wait {
    pub value: u32,
    pub polls: u32,
    pub timed_out: bool,
}

#[derive(Default)]
struct Replay {
    batch: Option<&'static ReplayBatch>,
    page: usize,
    event: usize,
    packet: u32,
    batches: u64,
    // The packet's `own` pages, in journal order. The capture writes one at the first
    // read of a page after the consumer wrote it (in this packet or before), so the
    // replay checks one at the first read of its page since the replay's consumer wrote
    // it (`wrote`, as the capture's OWN_PENDING), or once the packet is done. A read
    // before the write (an image-pool move whose source and destination share a page) is
    // not that read.
    own: Vec<(u32, &'static [u8; PAGE])>,
    wrote: Vec<bool>, // per page: the replay's consumer wrote it since its last read
    waits: VecDeque<ReplayEvent>,
    divergences: u64,
    written: u64,
    verified: u64,
    unread: u64,
    queued: u64,
    wait_events: u64,
    timed_out: u64,
    aperture_writes: u64,
    arena_blocks: u64,
    wait_timeouts: u64, // the driver's, at the end
    finished: bool,
}

impl Replay {
    fn diverged(&mut self, what: &CStr) {
        if self.divergences < 16 {
            log_warn!("replay: divergence at batch %llu packet %u: %s", self.batches, self.packet, what);
        }
        self.divergences += 1;
    }

    fn verify(&mut self, page: u32, bytes: &[u8; PAGE]) {
        if page_hash(&load_page(page)) == page_hash(bytes) {
            self.verified += 1;
            return;
        }
        let what = format!("page {page:05x}, which the consumer wrote, holds other bytes than in the capture");
        self.diverged(&c_string(what));
        guest_memory::memory().store_bytes(page << 12, bytes);
    }

    // The packet is done: its `own` pages not read are checked as it left them.
    fn verify_unread(&mut self) {
        for (page, bytes) in std::mem::take(&mut self.own) {
            self.unread += 1;
            self.verify(page, bytes);
        }
    }

    fn unmet_waits(&mut self) {
        for _ in 0..self.waits.len() {
            self.diverged(c"a WAIT_REG_MEM the replay did not meet");
        }
        self.waits.clear();
    }

    // The journal's entries for packet `packet`: pages written, pages to verify, events
    // made. Packet 0's pages the driver writes itself, before the ring.
    fn apply(&mut self, packet: u32) {
        // Not read again in the packet the capture read them in (the replay's watch and
        // texture cache began with nothing): checked as the packet left them.
        self.verify_unread();
        self.unmet_waits();
        let Some(batch) = self.batch else { return };
        while let Some(entry) = batch.pages.get(self.page).filter(|entry| entry.packet <= packet) {
            self.page += 1;
            if entry.own {
                if packet == 0 {
                    self.verify(entry.page, entry.bytes);
                } else {
                    self.own.push((entry.page, entry.bytes));
                }
                continue;
            }
            if entry.packet == 0 {
                continue;
            }
            // A plain store: the watch takes the fault the title's write took.
            guest_memory::memory().store_bytes(entry.page << 12, entry.bytes);
            self.written += 1;
        }
        while let Some(&e) = batch.events.get(self.event).filter(|e| e.packet <= packet) {
            self.event += 1;
            match e.kind {
                POOL => {
                    image_move::queue_for_replay(e.a, e.b, e.c, e.d, e.e);
                    self.queued += 1;
                }
                WAIT => self.waits.push_back(e),
                APERTURE => {
                    guest_memory::memory().store_u32(REGISTER_APERTURE.wrapping_add(e.a.wrapping_mul(4)), e.b);
                    self.aperture_writes += 1;
                }
                ARENA => {
                    arena::set_block(e.a);
                    self.arena_blocks += 1;
                }
                _ => self.diverged(c"an event of a kind this build does not know"),
            }
        }
    }
}

#[derive(Default)]
struct State {
    capture: Capture,
    replay: Replay,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
// The next batch's journal, handed over by the replay driver before its ring dwords.
static HANDED: Mutex<Option<&'static ReplayBatch>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap()
}

// A read of guest memory on the GPU side.
fn read(s: &mut State, address: u32, bytes: u64) {
    let range = page_range(normalised(address), bytes);
    if replaying() {
        let r = &mut s.replay;
        if r.wrote.is_empty() {
            return;
        }
        for page in range {
            if !std::mem::take(&mut r.wrote[page as usize]) {
                continue;
            }
            if let Some(at) = r.own.iter().position(|&(own, _)| own == page) {
                let (page, bytes) = r.own.remove(at);
                r.verify(page, bytes);
            }
        }
        return;
    }
    for page in range {
        s.capture.examine(page);
    }
}

// A write the consumer makes itself: before it (`done` false) and after.
fn write(s: &mut State, address: u32, bytes: u32, done: bool) {
    if bytes == 0 {
        return;
    }
    let range = page_range(normalised(address), u64::from(bytes));
    let first = *range.start();
    if replaying() {
        // The replay made the write: the next read of each page checks its `own` entry.
        if done {
            let r = &mut s.replay;
            if r.wrote.is_empty() {
                r.wrote = vec![false; PAGES];
            }
            for page in range {
                r.wrote[page as usize] = true;
            }
        }
        return;
    }
    let c = &mut s.capture;
    if !done {
        c.writable = vec![false; range.clone().count()];
    }
    for page in range {
        if c.in_ring(page) {
            continue;
        }
        let at = page as usize;
        let bank = page.wrapping_sub(BANK_FIRST) < BANK_PAGES;
        if !done {
            // The replay's write lands on what it holds; whether that is what the
            // title's memory held just before is the question.
            let written = bank && loosened(page) != c.seen_loose[(page - BANK_FIRST) as usize];
            c.writable[(page - first) as usize] = !written && page_hash(&load_page(page)) == c.held[at];
            continue;
        }
        if c.writable.get((page - first) as usize) == Some(&true) {
            c.held[at] = page_hash(&load_page(page));
            c.flags[at] = DIRTY | OWN_PENDING;
        } else {
            c.held[at] = UNKNOWN;
            c.flags[at] = DIRTY;
        }
        // The fault the consumer's own write took is the replay's too.
        if bank {
            c.seen_loose[(page - BANK_FIRST) as usize] = loosened(page);
        }
    }
}

/// Before each packet the consumer executes (command_processor.rs).
#[inline(always)]
pub fn packet() {
    if counting() {
        packet_slow();
    }
}

#[inline(never)]
fn packet_slow() {
    let mut s = state();
    if replaying() {
        s.replay.packet += 1;
        let packet = s.replay.packet;
        s.replay.apply(packet);
        return;
    }
    s.capture.packet += 1;
}

/// A read of guest memory on the GPU side, at a guest address (the second window of the
/// physical bank taken as the first).
#[inline(always)]
pub fn note_read(address: u32, bytes: u64) {
    if counting() && bytes != 0 {
        read(&mut state(), address, bytes);
    }
}

/// The dword a memory WAIT_REG_MEM polls, before its first poll. The title may have
/// written it since the batch first read its page, on a page the memory watch does not
/// guard: the capture looks at the page again, whatever it saw before.
#[inline(always)]
pub fn note_polled(address: u32) {
    if counting() {
        let mut s = state();
        if !replaying() {
            let page = normalised(address) >> 12;
            if !s.capture.in_ring(page) {
                s.capture.flags[page as usize] |= DIRTY;
            }
        }
        read(&mut s, address, 4);
    }
}

/// A write the consumer makes itself, bracketed: note_write before it, note_written
/// after. The replay makes the same write, so what it leaves is checked, not stored: in
/// the replay, note_written says their next read checks them.
#[inline(always)]
pub fn note_write(address: u32, bytes: u32) {
    if capturing() {
        write(&mut state(), address, bytes, false);
    }
}

#[inline(always)]
pub fn note_written(address: u32, bytes: u32) {
    if capturing() || replaying() {
        write(&mut state(), address, bytes, true);
    }
}

/// The ring consumer, before each batch (gpu.rs): starts the capture at the batch
/// boundary MW2_CAPTURE_GPU names.
pub fn batch_begin(base: u32, read_index: u32, mask: u32, dwords: u32) {
    let mut s = state();
    if replaying() {
        let r = &mut s.replay;
        r.batch = HANDED.lock().unwrap().take();
        if r.batch.is_none() {
            r.diverged(c"a batch the replay did not hand over");
        }
        r.page = 0;
        r.event = 0;
        r.packet = 0;
        r.apply(0);
        return;
    }
    let c = &mut s.capture;
    c.read_switch();
    if c.wanted && !c.started && cp::swaps_parsed() >= c.after {
        c.start();
    }
    if !capturing() {
        return;
    }
    let memory = guest_memory::memory();
    let mut ring = vec![0u8; dwords as usize * 4];
    for (i, dword) in ring.chunks_exact_mut(4).enumerate() {
        memory.load_bytes(base.wrapping_add((read_index.wrapping_add(i as u32) & mask) * 4), dword);
    }
    c.writer().push(Output::Ring, ring);
    c.ring_dwords = dwords;
    c.total_ring += u64::from(dwords);
    c.packet = 0;
}

/// The ring consumer, after each batch: ends the capture after its last.
pub fn batch_end() {
    let mut s = state();
    if replaying() {
        let r = &mut s.replay;
        r.verify_unread();
        r.unmet_waits();
        // Entries for packets the replay never reached.
        if let Some(batch) = r.batch {
            for _ in r.page + r.event..batch.pages.len() + batch.events.len() {
                r.diverged(c"an entry of the journal past the batch's last packet");
            }
        }
        r.batch = None;
        r.batches += 1;
        return;
    }
    if !capturing() {
        return;
    }
    let c = &mut s.capture;
    let mut lines =
        format!("batch {} ring {} pages {} events {}\n", c.batch, c.ring_dwords, c.page_lines, c.event_lines);
    lines += &std::mem::take(&mut c.lines);
    c.writer().push(Output::Index, lines.into_bytes());
    c.page_lines = 0;
    c.event_lines = 0;
    c.batch += 1;
    c.packet = 0;
    if cp::swaps_parsed() >= c.after + c.presents {
        c.finish(c"done");
    }
}

/// The run ends: a capture still going is closed where it is.
pub fn shutdown() {
    if capturing() {
        state().capture.finish(c"the run ended first");
    }
}

/// A register read from the aperture because the stream never wrote it.
pub fn aperture_read(index: u32, value: u32) {
    let mut s = state();
    let c = &mut s.capture;
    let held = c.aperture.get(&index).copied().unwrap_or_else(|| {
        let offset = REGISTER_APERTURE.wrapping_add(index.wrapping_mul(4)).wrapping_sub(APERTURE_FIRST << 12) as usize;
        c.aperture_at_start.get(offset..offset + 4).map_or(0, |word| u32::from_be_bytes(word.try_into().unwrap()))
    });
    if held == value {
        return;
    }
    c.aperture.insert(index, value);
    let text = format!("aperture {} {index:x} {value:08x}\n", c.packet);
    c.event(text);
    c.aperture_reads += 1;
}

/// The arena's progress block, as gpu/arena.rs's arena_progress finds it.
pub fn arena_block_seen(block: u32) {
    if !capturing() {
        return;
    }
    let mut s = state();
    let c = &mut s.capture;
    if block == c.arena_block {
        return;
    }
    c.arena_block = block;
    let text = format!("arena {} {block:08x}\n", c.packet);
    c.event(text);
    c.arena_blocks += 1;
}

/// WAIT_REG_MEM, as it went: `value` is the dword the last poll read, as the guest holds
/// it, or the register.
pub fn wait_done(memory: bool, address: u32, value: u32, polls: u32, timed_out: bool) {
    let mut s = state();
    let c = &mut s.capture;
    let text =
        format!("wait {} {} {address:08x} {value:08x} {polls} {}\n", c.packet, u8::from(memory), u8::from(timed_out));
    c.event(text);
    c.waits += 1;
    c.wait_timeouts += u64::from(timed_out);
    // The title's write that satisfied it: the replay writes that dword alone.
    if memory && polls > 1 {
        let va = kernel::from_physical(address & !3);
        if va != 0 {
            let page = (normalised(va) >> 12) as usize;
            c.held[page] = UNKNOWN;
            c.flags[page] = DIRTY;
        }
    }
}

/// The replay's journal entry for the WAIT_REG_MEM at this packet.
pub fn replay_wait() -> Option<Wait> {
    let mut s = state();
    let r = &mut s.replay;
    let e = r.waits.pop_front()?;
    let wait = Wait { value: e.c, polls: e.d.max(1), timed_out: e.e != 0 };
    r.wait_events += 1;
    r.timed_out += u64::from(wait.timed_out);
    Some(wait)
}

/// The image pool's queue, at the moment the consumer looks at it.
pub fn pool_seen(destination: u32, source: u32, size: u32, stream_constant: u32, frame: u64) {
    let mut s = state();
    let c = &mut s.capture;
    let text = format!("pool {} {destination:08x} {source:08x} {size:x} {stream_constant:08x} {frame}\n", c.packet);
    c.event(text);
    c.pool += 1;
}

/// The replay found the consumer doing something the capture did not have it do.
pub fn diverged(what: &CStr) {
    state().replay.diverged(what);
}

pub fn report() {
    if !replaying() {
        return;
    }
    let s = state();
    let r = &s.replay;
    log_info!("replay: %llu divergences, %llu wait timeouts", r.divergences, r.wait_timeouts);
    log_info!(
        "replay: %llu batches, %llu pages written, %llu pages the consumer wrote found as captured (%llu of them checked \
         after the packet that read them in the capture), %llu image-pool moves queued, %llu waits (%llu timed out as in \
         the capture), %llu aperture registers, %llu arena blocks%s",
        r.batches,
        r.written,
        r.verified,
        r.unread,
        r.queued,
        r.wait_events,
        r.timed_out,
        r.aperture_writes,
        r.arena_blocks,
        if r.finished { c"" } else { c"; the replay did not finish" }
    );
}

// ---- the replay driver's calls (gpu_replay.rs)

/// From here on the command processor counts positions and takes the journal.
pub fn replay_begin() {
    REPLAYING.store(true, Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    log_info!("replay: the command processor takes its input from the capture");
}

/// The command processor and the arena's progress, from the capture's state.bin.
pub fn replay_restore(state: &[u8]) -> bool {
    cp::restore_for_replay(state)
}

/// The batch's journal, for the consumer to take at the batch's start: before the
/// batch's ring dwords and write pointer, with the consumer caught up.
pub fn replay_hand(batch: &'static ReplayBatch) {
    *HANDED.lock().unwrap() = Some(batch);
}

/// How far the consumer has read the ring.
pub fn replay_consumer_read() -> u32 {
    gpu::ring_position().0
}

/// The last batch is done: the driver's timeouts, for the report.
pub fn replay_finished(wait_timeouts: u64) {
    let mut s = state();
    s.replay.wait_timeouts = wait_timeouts;
    s.replay.finished = true;
}
