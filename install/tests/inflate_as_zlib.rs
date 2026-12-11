//! src/inflate.rs against the system's zlib, called as the game and the launcher stand in
//! for it: gunzip as inflateInit2 with 16 + MAX_WBITS, one Z_FINISH call, the whole stream
//! and exactly `size` bytes out; unzlib as inflateInit, one Z_FINISH call, the whole stream
//! and at most `size` bytes out. Both must refuse the same streams and give the same bytes
//! for the rest.
//!
//! The streams: the XLAST of every title image in mw2/ and mw2/tu0/, and the zone of every
//! small unsigned fastfile in mw2/game/ and mw2/update/, where the game's files are there;
//! streams zlib makes here from varied data at every level, with every gzip header field,
//! every window, a preset dictionary and headers zlib refuses; and deflate streams built
//! by hand with dynamic tables good and bad (complete, one code, incomplete,
//! over-subscribed, none, too many symbols), fixed blocks with the codes only they have,
//! and blocks of type 3. Each is tried whole and in INFLATE_SEEDS damaged copies (200;
//! 2000 for the whole check, a few minutes optimised): bits flipped, cut short, run on,
//! asked for another size. A stream that differs is written to the target folder.
//!
//! Linux only, linked with the system's zlib (zlib1g-dev):
//!     cargo test -p mw2-install --test inflate_as_zlib -- --nocapture

#![cfg(target_os = "linux")]

use mw2_install::inflate;
use std::collections::{BTreeMap, BinaryHeap};
use std::cmp::Reverse;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};

// ---- zlib ----

const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_NO_FLUSH: c_int = 0;
const Z_FINISH: c_int = 4;
const Z_DEFLATED: c_int = 8;
const MAX_WBITS: c_int = 15;

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

#[link(name = "z")]
unsafe extern "C" {
    fn zlibVersion() -> *const c_char;
    fn inflateInit_(stream: *mut ZStream, version: *const c_char, size: c_int) -> c_int;
    fn inflateInit2_(stream: *mut ZStream, bits: c_int, version: *const c_char, size: c_int) -> c_int;
    fn inflate(stream: *mut ZStream, flush: c_int) -> c_int;
    fn inflateEnd(stream: *mut ZStream) -> c_int;
    fn deflateInit2_(
        stream: *mut ZStream,
        level: c_int,
        method: c_int,
        bits: c_int,
        memory: c_int,
        strategy: c_int,
        version: *const c_char,
        size: c_int,
    ) -> c_int;
    fn deflateSetDictionary(stream: *mut ZStream, dictionary: *const u8, length: c_uint) -> c_int;
    fn deflate(stream: *mut ZStream, flush: c_int) -> c_int;
    fn deflateEnd(stream: *mut ZStream) -> c_int;
    fn crc32(crc: c_ulong, data: *const u8, length: c_uint) -> c_ulong;
    fn adler32(adler: c_ulong, data: *const u8, length: c_uint) -> c_ulong;
}

const STREAM_SIZE: c_int = size_of::<ZStream>() as c_int;

fn crc(data: &[u8]) -> u32 {
    unsafe { crc32(0, data.as_ptr(), data.len() as c_uint) as u32 }
}

fn adler(data: &[u8]) -> u32 {
    unsafe { adler32(1, data.as_ptr(), data.len() as c_uint) as u32 }
}

/// zlib's deflate of `data`: `bits` as deflateInit2 takes it (negative for raw deflate),
/// with a preset dictionary if one is given.
fn compress(data: &[u8], level: i32, bits: i32, dictionary: Option<&[u8]>) -> Vec<u8> {
    let mut stream: ZStream = unsafe { zeroed() };
    let made = unsafe { deflateInit2_(&mut stream, level, Z_DEFLATED, bits, 8, 0, zlibVersion(), STREAM_SIZE) };
    assert_eq!(made, Z_OK, "deflateInit2");
    if let Some(dictionary) = dictionary {
        assert_eq!(unsafe { deflateSetDictionary(&mut stream, dictionary.as_ptr(), dictionary.len() as c_uint) }, Z_OK);
    }
    let mut out = vec![0u8; data.len() + data.len() / 8 + 1024];
    stream.next_in = data.as_ptr();
    stream.avail_in = data.len() as c_uint;
    stream.next_out = out.as_mut_ptr();
    stream.avail_out = out.len() as c_uint;
    let result = unsafe { deflate(&mut stream, Z_FINISH) };
    assert_eq!(result, Z_STREAM_END, "deflate");
    out.truncate(stream.total_out as usize);
    unsafe { deflateEnd(&mut stream) };
    out
}

/// zlib's raw inflate as Python's decompressobj(-15).decompress: what it gives, and whether
/// the stream ended, or Err where zlib finds it bad.
fn raw_inflate(raw: &[u8]) -> Result<(Vec<u8>, bool), ()> {
    let mut stream: ZStream = unsafe { zeroed() };
    assert_eq!(unsafe { inflateInit2_(&mut stream, -MAX_WBITS, zlibVersion(), STREAM_SIZE) }, Z_OK);
    stream.next_in = raw.as_ptr();
    stream.avail_in = raw.len() as c_uint;
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 1 << 16];
    let ended = loop {
        stream.next_out = chunk.as_mut_ptr();
        stream.avail_out = chunk.len() as c_uint;
        let result = unsafe { inflate(&mut stream, Z_NO_FLUSH) };
        let made = chunk.len() - stream.avail_out as usize;
        out.extend_from_slice(&chunk[..made]);
        match result {
            Z_STREAM_END => break Ok(true),
            Z_OK if stream.avail_in > 0 || made == chunk.len() => continue,
            Z_OK => break Ok(false),
            // Z_BUF_ERROR: no progress, the input used up before the end.
            -5 => break Ok(false),
            _ => break Err(()),
        }
    };
    unsafe { inflateEnd(&mut stream) };
    ended.map(|ended| (out, ended))
}

fn zlib_gunzip(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut plain = vec![0u8; size];
    let mut stream: ZStream = unsafe { zeroed() };
    if unsafe { inflateInit2_(&mut stream, 16 + MAX_WBITS, zlibVersion(), STREAM_SIZE) } != Z_OK {
        return None;
    }
    stream.next_in = packed.as_ptr();
    stream.avail_in = packed.len() as c_uint;
    stream.next_out = plain.as_mut_ptr();
    stream.avail_out = size as c_uint;
    let result = unsafe { inflate(&mut stream, Z_FINISH) };
    let whole = stream.total_out as usize == size;
    unsafe { inflateEnd(&mut stream) };
    (result == Z_STREAM_END && whole).then_some(plain)
}

fn zlib_unzlib(packed: &[u8], most: usize) -> Option<Vec<u8>> {
    let mut plain = vec![0u8; most];
    let mut stream: ZStream = unsafe { zeroed() };
    if unsafe { inflateInit_(&mut stream, zlibVersion(), STREAM_SIZE) } != Z_OK {
        return None;
    }
    stream.next_in = packed.as_ptr();
    stream.avail_in = packed.len() as c_uint;
    stream.next_out = plain.as_mut_ptr();
    stream.avail_out = most as c_uint;
    let result = unsafe { inflate(&mut stream, Z_FINISH) };
    let made = stream.total_out as usize;
    unsafe { inflateEnd(&mut stream) };
    plain.truncate(made);
    (result == Z_STREAM_END).then_some(plain)
}

// ---- a seeded generator ----

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn range(&mut self, low: usize, high: usize) -> usize {
        low + self.below(high - low)
    }
    fn bits(&mut self, count: u32) -> u32 {
        if count == 0 { 0 } else { (self.next() as u32) & ((1u64 << count) - 1) as u32 }
    }
    fn bytes(&mut self, count: usize) -> Vec<u8> {
        (0..count).map(|_| self.next() as u8).collect()
    }
    fn choice<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
    /// `count` different items of `items`.
    fn sample(&mut self, items: &[usize], count: usize) -> Vec<usize> {
        let mut pool = items.to_vec();
        (0..count.min(pool.len())).map(|_| pool.swap_remove(self.below(pool.len()))).collect()
    }
}

// ---- the streams ----

fn be32(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn files(folder: &str, extension: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(root().join(folder))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == extension) && path.is_file())
        .collect();
    found.sort();
    found
}

/// Each title image's XLAST, as src/runtime/presence.rs finds it in its XDBF.
fn xlasts(streams: &mut BTreeMap<Vec<u8>, usize>) -> usize {
    let mut count = 0;
    for path in files("mw2", "pe").into_iter().chain(files("mw2/tu0", "pe")) {
        let data = std::fs::read(&path).unwrap();
        let mut from = 0;
        while let Some(found) = find(&data[from..], b"XDBF") {
            let spa = &data[from + found..];
            from += found + 1;
            let (Some(entries_max), Some(entries), Some(free_max)) = (be32(spa, 8), be32(spa, 12), be32(spa, 16))
            else {
                continue;
            };
            let base = 24 + entries_max * 18 + free_max * 8;
            for i in 0..entries.min(4096) {
                let Some(entry) = spa.get(24 + i * 18..42 + i * 18) else { break };
                if entry[..2] != [0, 1] || &entry[6..10] != b"XSRC" {
                    continue;
                }
                let Some(section) = be32(entry, 10).and_then(|at| spa.get(base + at..)) else { continue };
                let Some(name) = be32(section, 12) else { continue };
                let (Some(size), Some(packed)) = (be32(section, 16 + name), be32(section, 20 + name)) else {
                    continue;
                };
                if let Some(stream) = section.get(24 + name..24 + name + packed) {
                    count += usize::from(streams.insert(stream.to_vec(), size).is_none());
                }
            }
        }
    }
    count
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|window| window == what)
}

/// The zone of each unsigned fastfile up to 2 MB, the one zlib stream after its header, as
/// the launcher's sound reader finds it (launcher/src/fastfile.rs).
fn zones(streams: &mut BTreeMap<Vec<u8>, usize>) -> usize {
    let mut count = 0;
    for path in files("mw2/game", "ff").into_iter().chain(files("mw2/update", "ff")) {
        if std::fs::metadata(&path).map_or(true, |m| m.len() > 2 << 20) {
            continue;
        }
        let data = std::fs::read(&path).unwrap();
        if data.len() < 0x27 || &data[..8] != b"IWffu100" || be32(&data, 0x19) != Some(0) {
            continue;
        }
        let stream = &data[0x25..];
        let size = (|| {
            let (method, flags) = (stream[0], stream[1]);
            if method & 0x0F != 8 || flags & 0x20 != 0 {
                return None;
            }
            match raw_inflate(&stream[2..]) {
                Ok((plain, true)) => Some(plain.len()),
                _ => None,
            }
        })();
        if let Some(size) = size {
            count += usize::from(streams.insert(stream.to_vec(), size).is_none());
        }
    }
    count
}

fn samples_of(random: &mut Random) -> Vec<Vec<u8>> {
    let mut samples = vec![
        Vec::new(),
        b"a".to_vec(),
        (0..=255u8).collect::<Vec<u8>>().repeat(40),
        b"<LocalizedString id=\"1\">text</LocalizedString>\n".repeat(300),
        random.bytes(5000),
        random.bytes(70000),
        vec![0; 100000],
        b"abcabcabd".repeat(9000)[..65537].to_vec(),
    ];
    // Text that repeats at long distances, for the far end of the window.
    let words: Vec<Vec<u8>> = (0..300).map(|_| { let n = random.range(3, 12); random.bytes(n) }).collect();
    samples.push((0..20000).flat_map(|_| words[random.below(words.len())].clone()).collect());
    samples
}

/// A gzip member by hand, so that every header field can be there.
fn member(data: &[u8], level: i32, flags: u8, random: &mut Random) -> Vec<u8> {
    let body = compress(data, level, -15, None);
    let mut header = vec![0x1f, 0x8b, 8, flags];
    header.extend(random.bytes(4));
    header.extend([random.next() as u8, random.next() as u8]);
    if flags & 0x04 != 0 {
        let extra = { let n = random.below(40); random.bytes(n) };
        header.extend((extra.len() as u16).to_le_bytes());
        header.extend(extra);
    }
    if flags & 0x08 != 0 {
        header.extend(format!("name-{}\0", random.below(1000)).bytes());
    }
    if flags & 0x10 != 0 {
        header.extend(b"a comment\0");
    }
    if flags & 0x02 != 0 {
        header.extend((crc(&header) as u16).to_le_bytes());
    }
    header.extend(body);
    header.extend(crc(data).to_le_bytes());
    header.extend((data.len() as u32).to_le_bytes());
    header
}

fn gzip_made(streams: &mut BTreeMap<Vec<u8>, usize>) {
    let mut random = Random(6);
    for (i, data) in samples_of(&mut random).iter().enumerate() {
        for level in 0..10 {
            let flags = [0, 0x08, 0x02 | 0x04 | 0x08 | 0x10, 0x01][(i + level) % 4];
            streams.insert(member(data, level as i32, flags, &mut random), data.len());
        }
        // As gzip writes one: no name, no time, the best compression.
        let mut plain = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 0xff];
        plain.extend(compress(data, 9, -15, None));
        plain.extend(crc(data).to_le_bytes());
        plain.extend((data.len() as u32).to_le_bytes());
        streams.insert(plain, data.len());
    }
}

struct BitWriter {
    bits: Vec<u8>,
}

impl BitWriter {
    /// Least significant bit first.
    fn put(&mut self, value: u32, count: u32) {
        self.bits.extend((0..count).map(|i| ((value >> i) & 1) as u8));
    }
    /// Huffman codes go most significant bit first.
    fn code(&mut self, (code, length): (u32, u32)) {
        self.bits.extend((0..length).map(|i| ((code >> (length - 1 - i)) & 1) as u8));
    }
    fn align(&mut self) {
        let pad = (8 - self.bits.len() % 8) % 8;
        self.bits.extend(std::iter::repeat_n(0, pad));
    }
    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.bits.len().div_ceil(8)];
        for (i, bit) in self.bits.iter().enumerate() {
            out[i / 8] |= bit << (i % 8);
        }
        out
    }
}

/// The canonical code of each symbol with a length: (code, length).
fn canonical(lengths: &[u32]) -> BTreeMap<usize, (u32, u32)> {
    let mut count = [0u32; 16];
    for &l in lengths {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let (mut code, mut next_code) = (0u32, [0u32; 16]);
    for bits in 1..16 {
        code = (code + count[bits - 1]) << 1;
        next_code[bits] = code;
    }
    let mut codes = BTreeMap::new();
    for (symbol, &l) in lengths.iter().enumerate() {
        if l != 0 {
            codes.insert(symbol, (next_code[l as usize], l));
            next_code[l as usize] += 1;
        }
    }
    codes
}

/// A complete code over n symbols, at most `limit` bits: halve random weights until it fits.
fn huffman_lengths(random: &mut Random, n: usize, limit: u32) -> Vec<u32> {
    if n == 1 {
        return vec![1];
    }
    let mut weights: Vec<u64> = (0..n).map(|_| random.range(1, 1000) as u64).collect();
    loop {
        let mut groups: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
        let mut heap: BinaryHeap<Reverse<(u64, usize, usize)>> =
            weights.iter().enumerate().map(|(i, &w)| Reverse((w, i, i))).collect();
        let mut depth = vec![0u32; n];
        while heap.len() > 1 {
            let Reverse((wa, ia, ga)) = heap.pop().unwrap();
            let Reverse((wb, ib, gb)) = heap.pop().unwrap();
            let mut joined = std::mem::take(&mut groups[ga]);
            joined.append(&mut groups[gb]);
            for &s in &joined {
                depth[s] += 1;
            }
            groups[ga] = joined;
            heap.push(Reverse((wa + wb, ia.min(ib), ga)));
        }
        if depth.iter().all(|&d| d <= limit) {
            return depth;
        }
        weights.iter_mut().for_each(|w| *w = (*w / 2).max(1));
    }
}

/// Lengths for `count` symbols: complete, one code of one bit, incomplete, over-subscribed,
/// or none.
fn lengths_set(random: &mut Random, count: usize, used: &[usize]) -> Vec<u32> {
    let kind = random.choice(&["complete", "complete", "complete", "complete", "complete", "one", "incomplete", "over", "none"]);
    let mut lengths = vec![0u32; count];
    if kind == "none" {
        return lengths;
    }
    if kind == "one" {
        lengths[random.choice(used)] = 1;
        return lengths;
    }
    let all: Vec<usize> = (0..count).collect();
    let extra = random.range(1, 40);
    let mut symbols: Vec<usize> = used.iter().copied().chain(random.sample(&all, extra.min(count))).collect();
    symbols.sort();
    symbols.dedup();
    for (&symbol, l) in symbols.iter().zip(huffman_lengths(random, symbols.len(), 15)) {
        lengths[symbol] = l;
    }
    if kind == "incomplete" {
        let longest = *symbols.iter().max_by_key(|&&s| (lengths[s], Reverse(s))).unwrap();
        lengths[longest] = if symbols.len() > 2 { 0 } else { 2 };
    }
    if kind == "over" {
        lengths[random.choice(&symbols)] = 1;
    }
    lengths
}

const LENGTH_BASE: [usize; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u32; 31] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0, 0, 0];
const DISTANCE_BASE: [usize; 32] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577, 1 << 16, 1 << 16,
];
const DISTANCE_EXTRA: [u32; 32] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 0, 0];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// A raw deflate stream of dynamic blocks with tables good and bad, then literals, matches
/// near and far, and the end; or now and then a fixed block or one of type 3. Returns the
/// stream and what it was written to say, where that is known: the bytes a decoder that took
/// every table and block given would give, whose trailer shows up one taking what zlib refuses.
fn crafted_deflate(random: &mut Random) -> (Vec<u8>, Option<Vec<u8>>) {
    let mut w = BitWriter { bits: Vec::new() };
    let mut meant = Vec::new();
    let mut known = true;
    let blocks = random.range(1, 3);
    for block in 0..blocks {
        w.put(u32::from(block == blocks - 1), 1);
        if random.below(20) == 0 {
            // Type 3, followed now and then by what would read as a stored block.
            w.put(3, 2);
            if random.below(2) == 1 {
                w.align();
                let length = random.below(20) as u32;
                w.put(length, 16);
                w.put(!length & 0xFFFF, 16);
                for _ in 0..length {
                    let byte = random.below(256) as u8;
                    w.put(byte.into(), 8);
                    meant.push(byte);
                }
            } else {
                w.put(random.next() as u32, 32);
                known = false;
            }
            continue;
        }
        if random.below(6) == 0 {
            // A fixed block, with now and then the codes only it has and zlib refuses:
            // lengths 286 and 287, distances 30 and 31.
            w.put(1, 2);
            let fixed_lengths: Vec<u32> =
                [vec![8; 144], vec![9; 112], vec![7; 24], vec![8; 8]].concat();
            let fixed = canonical(&fixed_lengths);
            let mut written = 0;
            for _ in 0..random.below(30) {
                if written > 0 && random.below(4) == 0 {
                    let symbols: &[usize] = if random.below(4) == 0 { &[257, 258, 265, 286, 287] } else { &[257, 258, 265] };
                    w.code(fixed[&random.choice(symbols)]);
                    w.put(0, 1); // a little of the extra bits, or none
                    let distance = if random.below(4) == 0 { random.choice(&[0u32, 1, 30, 31]) } else { 0 };
                    w.code((distance, 5));
                    known = false;
                    written += 3;
                } else {
                    let byte = random.below(256);
                    w.code(fixed[&byte]);
                    meant.push(byte as u8);
                    written += 1;
                }
            }
            w.code(fixed[&256]);
            continue;
        }
        w.put(2, 2);
        // Now and then a table too long for zlib.
        let table_size = |random: &mut Random| {
            if random.below(20) == 0 { random.range(30, 32) } else if random.below(2) == 0 { random.below(30) } else { 29 }
        };
        let hlit = table_size(random);
        let hdist = table_size(random);
        let (nlit, ndist) = (257 + hlit, 1 + hdist);
        let literal_pool: Vec<usize> = (0..256).collect();
        let mut used = vec![256];
        used.extend(random.sample(&literal_pool, 5));
        if hlit > 0 {
            used.push(257 + random.below(hlit.min(29)));
        }
        let lit = lengths_set(random, nlit, &used);
        let first = random.below(ndist);
        let dist = lengths_set(random, ndist, &[first]);
        let all_lengths: Vec<u32> = lit.iter().chain(&dist).copied().collect();
        let mut used: Vec<usize> = all_lengths.iter().map(|&l| l as usize).chain([16, 17, 18]).collect();
        used.sort();
        used.dedup();
        let mut cl = [0u32; 19];
        for (&symbol, l) in used.iter().zip(huffman_lengths(random, used.len(), 7)) {
            cl[symbol] = l;
        }
        // Now and then a code-length code zlib refuses: one code of one bit,
        // over-subscribed, incomplete, or none at all.
        match random.below(12) {
            0 => {
                cl = [0; 19];
                cl[random.choice(&used)] = 1;
            }
            1 => cl[random.choice(&used)] = 1,
            2 if used.len() > 2 => {
                let longest = *used.iter().max_by_key(|&&s| (cl[s], Reverse(s))).unwrap();
                cl[longest] = 0;
            }
            3 => cl = [0; 19],
            _ => {}
        }
        let hclen = ((0..19).filter(|&i| cl[ORDER[i]] != 0).max().map_or(0, |i| i + 1)).max(4);
        w.put(hlit as u32, 5);
        w.put(hdist as u32, 5);
        w.put(hclen as u32 - 4, 4);
        for &symbol in &ORDER[..hclen] {
            w.put(cl[symbol], 3);
        }
        let clc = canonical(&cl);
        if clc.is_empty() {
            known = false;
            continue;
        }
        // Now and then a repeat of the length before the first, or one past the end.
        if random.below(15) == 0 && clc.contains_key(&16) {
            w.code(clc[&16]);
            w.put(0, 2);
        }
        let mut i = 0;
        while i < all_lengths.len() {
            let l = all_lengths[i];
            let mut run = 1;
            while i + run < all_lengths.len() && all_lengths[i + run] == l && run < 138 {
                run += 1;
            }
            if l == 0 && run >= 11 && clc.contains_key(&18) {
                w.code(clc[&18]);
                w.put(run as u32 - 11, 7);
                i += run;
            } else if l == 0 && run >= 3 && clc.contains_key(&17) {
                w.code(clc[&17]);
                w.put(run.min(10) as u32 - 3, 3);
                i += run.min(10);
            } else if i > 0 && all_lengths[i - 1] == l && run >= 3 && clc.contains_key(&16) {
                w.code(clc[&16]);
                w.put(run.min(6) as u32 - 3, 2);
                i += run.min(6);
            } else {
                w.code(clc.get(&(l as usize)).copied().unwrap_or_else(|| *clc.values().next().unwrap()));
                i += 1;
            }
        }
        if random.below(15) == 0 && clc.contains_key(&18) {
            w.code(clc[&18]);
            w.put(127, 7);
        }
        let (litc, distc) = (canonical(&lit), canonical(&dist));
        let literals: Vec<usize> = litc.keys().copied().filter(|&s| s < 256).collect();
        let matches: Vec<usize> = litc.keys().copied().filter(|&s| s > 256).collect();
        let distances: Vec<usize> = distc.keys().copied().collect();
        let mut written = 0;
        for _ in 0..random.below(60) {
            if !matches.is_empty() && !distc.is_empty() && written > 0 && random.below(3) == 0 {
                let s = random.choice(&matches);
                w.code(litc[&s]);
                let extra = LENGTH_EXTRA[(s - 257).min(30)];
                let extra_value = random.bits(extra);
                w.put(extra_value, extra);
                let length = (s - 257 < 29).then(|| LENGTH_BASE[s - 257] + extra_value as usize);
                // Mostly a distance within what is written, now and then one too far.
                let near: Vec<usize> = distances.iter().copied().filter(|&d| DISTANCE_BASE[d.min(31)] <= written).collect();
                let d = if !near.is_empty() && random.below(6) != 0 { random.choice(&near) } else { random.choice(&distances) };
                w.code(distc[&d]);
                let dextra = DISTANCE_EXTRA[d.min(31)];
                let dextra_value = if near.contains(&d) { 0 } else { random.bits(dextra) };
                w.put(dextra_value, dextra);
                let distance = DISTANCE_BASE[d.min(31)] + dextra_value as usize;
                match length {
                    Some(length) if d < 30 && distance <= meant.len() => {
                        for _ in 0..length {
                            meant.push(meant[meant.len() - distance]);
                        }
                    }
                    _ => known = false,
                }
                written += 3;
            } else if !literals.is_empty() {
                let byte = random.choice(&literals);
                w.code(litc[&byte]);
                meant.push(byte as u8);
                written += 1;
            }
        }
        if let Some(&end) = litc.get(&256) {
            w.code(end);
        } else {
            known = false;
        }
    }
    (w.bytes(), known.then_some(meant))
}

fn gzip_crafted(streams: &mut BTreeMap<Vec<u8>, usize>) -> usize {
    let mut random = Random(7);
    let before = streams.len();
    for _ in 0..600 {
        let (raw, meant) = crafted_deflate(&mut random);
        let (trailer, size) = match raw_inflate(&raw) {
            Ok((data, ended)) => {
                let trailer = if ended {
                    [crc(&data).to_le_bytes(), (data.len() as u32).to_le_bytes()].concat()
                } else {
                    random.bytes(8)
                };
                (trailer, data.len())
            }
            Err(()) => match meant {
                // What a decoder that took it would give, so that one stands out.
                Some(meant) if random.below(2) == 1 => {
                    ([crc(&meant).to_le_bytes(), (meant.len() as u32).to_le_bytes()].concat(), meant.len())
                }
                _ => (random.bytes(8), random.below(2000)),
            },
        };
        let flags = random.choice(&[0u8, 0x04, 0x04 | 0x02, 0x02, 0x08, 0x10 | 0x04]);
        let mut stream = vec![0x1f, 0x8b, 8, flags, 0, 0, 0, 0, 0, 0];
        if flags & 0x04 != 0 {
            let extra = { let n = random.below(8); random.bytes(n) };
            stream.extend((extra.len() as u16).to_le_bytes());
            stream.extend(extra);
        }
        if flags & 0x08 != 0 {
            stream.extend(b"n\0");
        }
        if flags & 0x10 != 0 {
            stream.extend(b"c\0");
        }
        if flags & 0x02 != 0 {
            stream.extend((crc(&stream) as u16).to_le_bytes());
        }
        stream.extend(raw);
        stream.extend(trailer);
        // Anything after the trailer, which both leave alone.
        let after = random.below(3);
        stream.extend(random.bytes(after));
        streams.insert(stream, size);
    }
    streams.len() - before
}

/// The zlib header for a window of 2^bits bytes and a level, its check made to fit.
fn zlib_header(bits: u32, level: u32, dictionary: bool) -> [u8; 2] {
    let cmf = 8 | (bits - 8) << 4;
    let mut flg = level.min(3) << 6 | if dictionary { 0x20 } else { 0 };
    let rest = (cmf << 8 | flg) % 31;
    if rest != 0 {
        flg |= 31 - rest;
    }
    [cmf as u8, flg as u8]
}

/// What is asked of a stream: its size, or at times a byte less or more.
fn asked(random: &mut Random, size: usize) -> usize {
    (size as isize + random.choice(&[0isize, 0, 0, 0, -1, 1, 1000])).max(0) as usize
}

fn zlib_made(streams: &mut BTreeMap<Vec<u8>, usize>) {
    let mut random = Random(8);
    for data in samples_of(&mut random) {
        for level in 0..10 {
            for bits in [9, 12, 15] {
                let mut stream = compress(&data, level, bits, None);
                let after = random.choice(&[0, 0, 3]);
                stream.extend(random.bytes(after));
                let size = asked(&mut random, data.len());
                streams.insert(stream, size);
            }
        }
        // A preset dictionary, which zlib asks for; a window over 32 KB; another method; a
        // check that does not fit; the dictionary's flag alone.
        streams.insert(compress(&data, 6, 15, Some(b"<LocalizedString")), data.len());
        let body = compress(&data, 6, 15, None)[2..].to_vec();
        for header in [[0x88, ((31 - 0x8800 % 31) % 31) as u8], [0x77, 0x9C], zlib_header(15, 2, true), [0x78, 0x9D]] {
            streams.insert([&header[..], &body].concat(), data.len());
        }
    }
    let mut random = Random(9);
    for _ in 0..600 {
        let (raw, meant) = crafted_deflate(&mut random);
        let (trailer, size) = match raw_inflate(&raw) {
            Ok((data, ended)) => {
                let trailer = if ended { adler(&data).to_be_bytes().to_vec() } else { random.bytes(4) };
                (trailer, asked(&mut random, data.len()))
            }
            Err(()) => match meant {
                Some(meant) if random.below(2) == 1 => (adler(&meant).to_be_bytes().to_vec(), meant.len()),
                _ => (random.bytes(4), random.below(2000)),
            },
        };
        let bits = random.choice(&[8, 10, 15]);
        let level = random.below(4) as u32;
        let mut stream = zlib_header(bits, level, false).to_vec();
        stream.extend(raw);
        stream.extend(trailer);
        let after = random.below(3);
        stream.extend(random.bytes(after));
        streams.insert(stream, size);
    }
}

// ---- the comparison ----

/// A damaged copy: bits flipped where it matters most, cut short, run on, or asked for a
/// different size.
fn damage(random: &mut Random, packed: &[u8], size: usize) -> (Vec<u8>, usize) {
    let mut bytes = packed.to_vec();
    let mut size = size;
    for _ in 0..1 + random.below(3) {
        match random.below(8) {
            0..=2 if !bytes.is_empty() => {
                // anywhere, but mostly in the first block's header and tables
                let at =
                    if random.below(2) == 0 { random.below(bytes.len().min(64)) } else { random.below(bytes.len()) };
                bytes[at] ^= 1 << random.below(8);
            }
            3 if !bytes.is_empty() => {
                let at = random.below(bytes.len());
                bytes[at] = random.next() as u8;
            }
            4 => bytes.truncate(random.below(bytes.len() + 1)),
            5 => {
                let n = random.below(16);
                bytes.extend(random.bytes(n));
            }
            6 => size = size.wrapping_add(random.below(3)).wrapping_sub(1).min(1 << 24),
            _ if bytes.len() > 18 => {
                // the trailer, or the header's flags (gzip's fourth byte, zlib's first two)
                let at = if random.below(2) == 0 { bytes.len() - 1 - random.below(8) } else { random.below(4) };
                bytes[at] ^= 1 << random.below(8);
            }
            _ => {}
        }
    }
    (bytes, size)
}

fn seeds() -> u64 {
    std::env::var("INFLATE_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(200)
}

fn compare(mode: &str, streams: &BTreeMap<Vec<u8>, usize>, ours: fn(&[u8], usize) -> Option<Vec<u8>>, theirs: fn(&[u8], usize) -> Option<Vec<u8>>) {
    let seeds = seeds();
    let (mut cases, mut taken) = (0u64, 0u64);
    let mut check = |packed: &[u8], size: usize, what: &str| {
        let (a, b) = (ours(packed, size), theirs(packed, size));
        if a != b {
            let path = std::env::temp_dir().join(format!("inflate_as_zlib-{mode}.different"));
            let mut file = (size as u32).to_le_bytes().to_vec();
            file.extend((packed.len() as u32).to_le_bytes());
            file.extend(packed);
            std::fs::write(&path, file).unwrap();
            let say = |o: &Option<Vec<u8>>| o.as_ref().map_or("refuses".to_string(), |o| format!("gives {} bytes", o.len()));
            panic!(
                "{mode} {what}: {} bytes asked for {size}: inflate.rs {}, zlib {}; written to {}",
                packed.len(),
                say(&a),
                say(&b),
                path.display()
            );
        }
        cases += 1;
        taken += u64::from(a.is_some());
    };
    for (index, (packed, &size)) in streams.iter().enumerate() {
        check(packed, size, &format!("stream {index}"));
        for seed in 0..seeds {
            let mut random = Random(seed.wrapping_mul(1_000_003).wrapping_add(index as u64));
            let (bytes, asked) = damage(&mut random, packed, size);
            check(&bytes, asked, &format!("stream {index} seed {seed}"));
        }
    }
    println!("{mode}: all the same: {} streams, {cases} cases, {taken} taken", streams.len());
}

#[test]
fn gunzip_as_zlib() {
    let mut streams = BTreeMap::new();
    let found = xlasts(&mut streams);
    if found == 0 {
        println!("no XLAST: the game's images are not in mw2/; made streams only");
    }
    gzip_made(&mut streams);
    let crafted = gzip_crafted(&mut streams);
    println!("{found} XLASTs, {crafted} crafted, {} streams in all, {} seeds", streams.len(), seeds());
    compare("gzip", &streams, inflate::gunzip, zlib_gunzip);
}

#[test]
fn unzlib_as_zlib() {
    let mut streams = BTreeMap::new();
    let found = zones(&mut streams);
    if found == 0 {
        println!("no fastfile zone: the game's files are not in mw2/game/; made streams only");
    }
    zlib_made(&mut streams);
    println!("{found} fastfile zones, {} zlib streams in all, {} seeds", streams.len(), seeds());
    compare("zlib", &streams, inflate::unzlib, zlib_unzlib);
}
