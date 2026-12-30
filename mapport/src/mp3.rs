// MP3 decoding, for the .mp3 sounds a PC map brings: a port of minimp3 (github.com/lieff/
// minimp3, by lieff, CC0), its scalar code for MPEG audio layer III, to safe Rust, in the C's
// order of float operations; where the C reads past a buffer, or trusts a valid stream to
// keep within one, this reads zeros or stops. Like minimp3_ex, it skips ID3 and APE tags and
// cuts the encoder's delay and padding an info frame (LAME's, FFmpeg's) gives.

// The C's constants as it writes them: f32 rounds them to the same values.
#![allow(clippy::excessive_precision)]

/// The audio of an MP3 file: 16-bit samples, interleaved, its rate and channel count.
pub struct Decoded {
    pub samples: Vec<i16>,
    pub rate: u32,
    pub channels: i32,
}

/// Decodes every frame of an MP3 file (past an ID3v2 tag), stopping at one whose rate or
/// channel count isn't the first one's; None when no frame decodes.
pub fn decode(data: &[u8]) -> Option<Decoded> {
    let mut dec = Decoder::new();
    let mut pcm = [0i16; MAX_SAMPLES_PER_FRAME];
    let data = &data[..data.len() - trailing_tags(data)];
    let mut at = id3v2_size(data).min(data.len());
    // An encoder's info frame (Xing or Info, as LAME and FFmpeg write) holds no sound but
    // the frame count, and the encoder's delay and padding, cut here as minimp3_ex does.
    let (mut skip, mut total) = (0usize, None);
    let mut free_format = 0;
    let (i, size) = find_frame(&data[at..], &mut free_format);
    if size != 0 && i + size <= data.len() - at {
        let frame = &data[at + i..at + i + size];
        if let Some(tag) = vbr_tag(frame) {
            if let Some((frames, delay, padding)) = tag {
                let ch = if is_mono(&hdr_at(frame, 0)) { 1 } else { 2 };
                skip = delay * ch;
                let mut n = frame_samples(&hdr_at(frame, 0)) as usize * ch * frames as usize;
                n = n.saturating_sub(skip);
                if padding > 0 {
                    n = n.saturating_sub(padding as usize * ch);
                }
                // (a count of 0, as an encoder that could not seek back leaves it, or one
                // the delay and padding use up, says nothing of the length)
                if n != 0 {
                    total = Some(n);
                }
            }
            at += i + size;
        }
    }
    let mut out: Option<Decoded> = None;
    while at < data.len() {
        let (samples, info) = dec.decode_frame(&data[at..], &mut pcm);
        if info.frame_bytes == 0 {
            break;
        }
        at += info.frame_bytes;
        if samples == 0 {
            continue;
        }
        let d = out.get_or_insert(Decoded { samples: Vec::new(), rate: info.hz, channels: info.channels as i32 });
        if d.rate != info.hz || d.channels != info.channels as i32 {
            break;
        }
        let got = &pcm[..samples * info.channels];
        let cut = skip.min(got.len());
        skip -= cut;
        d.samples.extend_from_slice(&got[cut..]);
    }
    if let (Some(d), Some(n)) = (out.as_mut(), total) {
        d.samples.truncate(n);
    }
    out
}

/// An info frame: None when `frame` isn't one, Some(None) when it is one without a frame
/// count, else its frame count, the encoder's delay and its padding, in samples.
#[allow(clippy::option_option)]
fn vbr_tag(frame: &[u8]) -> Option<Option<(u32, usize, i32)>> {
    if frame.len() < HDR_SIZE + 8 {
        return None;
    }
    let hdr = hdr_at(frame, 0);
    let body = &frame[HDR_SIZE..];
    let mut bs = Bits::new(body.len());
    if is_crc(&hdr) {
        bs.get(body, 16);
    }
    if read_side_info(body, &mut bs, &mut [GrInfo::default(); 4], &hdr) < 0 {
        return None;
    }
    let mut off = HDR_SIZE + bs.pos / 8;
    let left = |off: usize| frame.len().saturating_sub(off);
    if off > frame.len() || left(off) < 8 {
        return None;
    }
    if &frame[off..off + 4] != b"Xing" && &frame[off..off + 4] != b"Info" {
        return None;
    }
    let flags = frame[off + 7];
    if flags & 1 == 0 {
        return Some(None);
    }
    off += 8;
    if left(off) < 4 {
        return None;
    }
    let frames = u32::from_be_bytes([frame[off], frame[off + 1], frame[off + 2], frame[off + 3]]);
    off += 4;
    for (flag, len) in [(2, 4), (4, 100), (8, 4)] {
        if flags & flag != 0 {
            if left(off) < len {
                return None;
            }
            off += len;
        }
    }
    if left(off) < 1 {
        return None;
    }
    let (mut delay, mut padding) = (0usize, 0i32);
    if frame[off] != 0 {
        // an extension (LAME's, Lavc's): the delay and padding 21 bytes on
        if left(off) <= 35 {
            return None;
        }
        let t = &frame[off + 21..off + 24];
        delay = ((usize::from(t[0]) << 4) | (usize::from(t[1]) >> 4)) + 528 + 1;
        padding = (((i32::from(t[1]) & 0xF) << 8) | i32::from(t[2])) - (528 + 1);
    }
    Some(Some((frames, delay, padding)))
}

/// The length of the ID3v1 and APEv2 tags at the end, as minimp3_ex's mp3dec_skip_id3v1
/// reads them.
fn trailing_tags(b: &[u8]) -> usize {
    let mut n = b.len();
    if n >= 128 && &b[n - 128..n - 125] == b"TAG" {
        n -= 128;
    }
    if n >= 32 && &b[n - 32..n - 24] == b"APETAGEX" {
        let t = &b[n - 32..n];
        let size = u32::from_le_bytes([t[12], t[13], t[14], t[15]]) as usize;
        let flags = u32::from_le_bytes([t[20], t[21], t[22], t[23]]);
        n -= 32;
        if size >= 32 {
            let extra = (size - 32) + if flags & 0x8000_0000 != 0 { 32 } else { 0 };
            if n >= extra {
                n -= extra;
            }
        }
    }
    b.len() - n
}

/// The length of an ID3v2 tag at the start, as minimp3_ex's mp3dec_skip_id3v2 reads it.
fn id3v2_size(b: &[u8]) -> usize {
    if b.len() < 10 || &b[..3] != b"ID3" || b[5] & 15 != 0 || b[6..10].iter().any(|&x| x & 0x80 != 0) {
        return 0;
    }
    let size = (usize::from(b[6]) << 21) | (usize::from(b[7]) << 14) | (usize::from(b[8]) << 7) | usize::from(b[9]);
    size + 10 + if b[5] & 16 != 0 { 10 } else { 0 }
}

const MAX_SAMPLES_PER_FRAME: usize = 1152 * 2;
const HDR_SIZE: usize = 4;
const MAX_FREE_FORMAT_FRAME_SIZE: usize = 2304;
const MAX_FRAME_SYNC_MATCHES: usize = 10;
const MAX_L3_FRAME_PAYLOAD_BYTES: usize = MAX_FREE_FORMAT_FRAME_SIZE;
const MAX_BITRESERVOIR_BYTES: usize = 511;
const SHORT_BLOCK_TYPE: u8 = 2;
const STOP_BLOCK_TYPE: u8 = 3;
const BITS_DEQUANTIZER_OUT: i32 = -1;
const MAX_SCF: i32 = 255 + BITS_DEQUANTIZER_OUT * 4 - 210;
const MAX_SCFI: i32 = (MAX_SCF + 3) & !3;

// ---- frame headers --------------------------------------------------------------------------

type Hdr = [u8; 4];

/// The four bytes at `at` (zeros past the end).
fn hdr_at(b: &[u8], at: usize) -> Hdr {
    let mut h = [0u8; 4];
    for (k, x) in h.iter_mut().enumerate() {
        *x = at.checked_add(k).and_then(|i| b.get(i)).copied().unwrap_or(0);
    }
    h
}

fn is_mono(h: &Hdr) -> bool {
    h[3] & 0xC0 == 0xC0
}
fn is_ms_stereo(h: &Hdr) -> bool {
    h[3] & 0xE0 == 0x60
}
fn is_free_format(h: &Hdr) -> bool {
    h[2] & 0xF0 == 0
}
fn is_crc(h: &Hdr) -> bool {
    h[1] & 1 == 0
}
fn test_padding(h: &Hdr) -> bool {
    h[2] & 2 != 0
}
fn test_mpeg1(h: &Hdr) -> bool {
    h[1] & 8 != 0
}
fn test_not_mpeg25(h: &Hdr) -> bool {
    h[1] & 0x10 != 0
}
fn test_i_stereo(h: &Hdr) -> bool {
    h[3] & 0x10 != 0
}
fn test_ms_stereo(h: &Hdr) -> bool {
    h[3] & 0x20 != 0
}
fn get_layer(h: &Hdr) -> u8 {
    (h[1] >> 1) & 3
}
fn get_bitrate(h: &Hdr) -> u8 {
    h[2] >> 4
}
fn get_sample_rate(h: &Hdr) -> u8 {
    (h[2] >> 2) & 3
}
fn get_my_sample_rate(h: &Hdr) -> u8 {
    get_sample_rate(h) + (((h[1] >> 3) & 1) + ((h[1] >> 4) & 1)) * 3
}
fn is_frame_576(h: &Hdr) -> bool {
    h[1] & 14 == 2
}
fn is_layer_1(h: &Hdr) -> bool {
    h[1] & 6 == 6
}

fn hdr_valid(h: &Hdr) -> bool {
    h[0] == 0xff
        && (h[1] & 0xF0 == 0xf0 || h[1] & 0xFE == 0xe2)
        && get_layer(h) != 0
        && get_bitrate(h) != 15
        && get_sample_rate(h) != 3
}

fn hdr_compare(h1: &Hdr, h2: &Hdr) -> bool {
    hdr_valid(h2)
        && (h1[1] ^ h2[1]) & 0xFE == 0
        && (h1[2] ^ h2[2]) & 0x0C == 0
        && is_free_format(h1) == is_free_format(h2)
}

fn bitrate_kbps(h: &Hdr) -> u32 {
    let layer = usize::from(get_layer(h)).wrapping_sub(1);
    let rate = HALFRATE[usize::from(test_mpeg1(h))].get(layer).and_then(|r| r.get(usize::from(get_bitrate(h))));
    2 * u32::from(rate.copied().unwrap_or(0))
}

fn sample_rate_hz(h: &Hdr) -> u32 {
    const HZ: [u32; 3] = [44100, 48000, 32000];
    let hz = HZ.get(usize::from(get_sample_rate(h))).copied().unwrap_or(0);
    hz >> u32::from(!test_mpeg1(h)) >> u32::from(!test_not_mpeg25(h))
}

fn frame_samples(h: &Hdr) -> u32 {
    if is_layer_1(h) { 384 } else { 1152 >> u32::from(is_frame_576(h)) }
}

fn frame_bytes(h: &Hdr, free_format_size: usize) -> usize {
    let hz = sample_rate_hz(h);
    if hz == 0 {
        return free_format_size;
    }
    let mut bytes = (frame_samples(h) * bitrate_kbps(h) * 125 / hz) as usize;
    if is_layer_1(h) {
        bytes &= !3; // slot align
    }
    if bytes != 0 { bytes } else { free_format_size }
}

fn padding(h: &Hdr) -> usize {
    if test_padding(h) { if is_layer_1(h) { 4 } else { 1 } } else { 0 }
}

// ---- bits -----------------------------------------------------------------------------------

/// A place in a buffer of bits (the buffer passed alongside): `pos` runs past `limit` when
/// a read asks for more than there is, which then gives 0.
#[derive(Clone, Copy, Default)]
struct Bits {
    pos: usize,
    limit: usize,
}

impl Bits {
    fn new(bytes: usize) -> Bits {
        Bits { pos: 0, limit: bytes * 8 }
    }

    fn get(&mut self, buf: &[u8], n: u32) -> u32 {
        let byte = |i: usize| u32::from(buf.get(i).copied().unwrap_or(0));
        let s = (self.pos & 7) as i32;
        let mut shl = n as i32 + s;
        let mut p = self.pos >> 3;
        self.pos += n as usize;
        if self.pos > self.limit {
            return 0;
        }
        let mut cache = 0u32;
        let mut next = byte(p) & (255 >> s);
        p += 1;
        loop {
            shl -= 8;
            if shl <= 0 {
                break;
            }
            cache |= next << shl;
            next = byte(p);
            p += 1;
        }
        cache | (next >> -shl)
    }
}

// ---- side information and scale factors -----------------------------------------------------

#[derive(Clone, Copy, Default)]
struct GrInfo {
    sfbtab: &'static [u8],
    part_23_length: u16,
    big_values: u16,
    scalefac_compress: u16,
    global_gain: u8,
    block_type: u8,
    mixed_block_flag: u8,
    n_long_sfb: u8,
    n_short_sfb: u8,
    table_select: [u8; 3],
    region_count: [u8; 3],
    subblock_gain: [u8; 3],
    preflag: u8,
    scalefac_scale: u8,
    count1_table: u8,
    scfsi: u8,
}

/// Reads a frame's side information into `gr` (a granule's channels after another's);
/// where its main data begins, back in the bit reservoir, or -1 for a frame that can't be.
fn read_side_info(buf: &[u8], bs: &mut Bits, gr: &mut [GrInfo; 4], hdr: &Hdr) -> i32 {
    let mut scfsi: u32 = 0;
    let mut part_23_sum: usize = 0;
    let mut gr_count = if is_mono(hdr) { 1 } else { 2 };
    let mut sr_idx = usize::from(get_my_sample_rate(hdr));
    sr_idx -= usize::from(sr_idx != 0);
    let sr_idx = sr_idx.min(7);
    let main_data_begin;
    if test_mpeg1(hdr) {
        gr_count *= 2;
        main_data_begin = bs.get(buf, 9) as i32;
        scfsi = bs.get(buf, 7 + gr_count);
    } else {
        main_data_begin = (bs.get(buf, 8 + gr_count) >> gr_count) as i32;
    }
    for g in gr.iter_mut().take(gr_count as usize) {
        if is_mono(hdr) {
            scfsi <<= 4;
        }
        g.part_23_length = bs.get(buf, 12) as u16;
        part_23_sum += usize::from(g.part_23_length);
        g.big_values = bs.get(buf, 9) as u16;
        if g.big_values > 288 {
            return -1;
        }
        g.global_gain = bs.get(buf, 8) as u8;
        g.scalefac_compress = bs.get(buf, if test_mpeg1(hdr) { 4 } else { 9 }) as u16;
        g.sfbtab = &SCF_LONG[sr_idx];
        g.n_long_sfb = 22;
        g.n_short_sfb = 0;
        let mut tables;
        if bs.get(buf, 1) != 0 {
            g.block_type = bs.get(buf, 2) as u8;
            if g.block_type == 0 {
                return -1;
            }
            g.mixed_block_flag = bs.get(buf, 1) as u8;
            g.region_count[0] = 7;
            g.region_count[1] = 255;
            if g.block_type == SHORT_BLOCK_TYPE {
                scfsi &= 0x0F0F;
                if g.mixed_block_flag == 0 {
                    g.region_count[0] = 8;
                    g.sfbtab = &SCF_SHORT[sr_idx];
                    g.n_long_sfb = 0;
                    g.n_short_sfb = 39;
                } else {
                    g.sfbtab = &SCF_MIXED[sr_idx];
                    g.n_long_sfb = if test_mpeg1(hdr) { 8 } else { 6 };
                    g.n_short_sfb = 30;
                }
            }
            tables = bs.get(buf, 10);
            tables <<= 5;
            g.subblock_gain[0] = bs.get(buf, 3) as u8;
            g.subblock_gain[1] = bs.get(buf, 3) as u8;
            g.subblock_gain[2] = bs.get(buf, 3) as u8;
        } else {
            g.block_type = 0;
            g.mixed_block_flag = 0;
            tables = bs.get(buf, 15);
            g.region_count[0] = bs.get(buf, 4) as u8;
            g.region_count[1] = bs.get(buf, 3) as u8;
            g.region_count[2] = 255;
        }
        g.table_select[0] = (tables >> 10) as u8;
        g.table_select[1] = ((tables >> 5) & 31) as u8;
        g.table_select[2] = (tables & 31) as u8;
        g.preflag = if test_mpeg1(hdr) { bs.get(buf, 1) as u8 } else { u8::from(g.scalefac_compress >= 500) };
        g.scalefac_scale = bs.get(buf, 1) as u8;
        g.count1_table = bs.get(buf, 1) as u8;
        g.scfsi = ((scfsi >> 12) & 15) as u8;
        scfsi <<= 4;
    }
    if part_23_sum + bs.pos > bs.limit + main_data_begin as usize * 8 {
        return -1;
    }
    main_data_begin
}

#[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
fn read_scalefactors(
    scf: &mut [u8; 40],
    ist_pos: &mut [u8; 39],
    scf_size: &[u8; 4],
    scf_count: &[u8],
    buf: &[u8],
    bs: &mut Bits,
    mut scfsi: i32,
) {
    let (mut s_at, mut i_at) = (0usize, 0usize);
    for i in 0..4 {
        let cnt = usize::from(scf_count.get(i).copied().unwrap_or(0));
        if cnt == 0 {
            break;
        }
        if s_at + cnt > scf.len() || i_at + cnt > ist_pos.len() {
            break;
        }
        if scfsi & 8 != 0 {
            scf[s_at..s_at + cnt].copy_from_slice(&ist_pos[i_at..i_at + cnt]);
        } else {
            let bits = scf_size[i];
            if bits == 0 {
                scf[s_at..s_at + cnt].fill(0);
                ist_pos[i_at..i_at + cnt].fill(0);
            } else {
                let max_scf = if scfsi < 0 { (1i32 << bits) - 1 } else { -1 };
                for k in 0..cnt {
                    let s = bs.get(buf, u32::from(bits)) as i32;
                    ist_pos[i_at + k] = if s == max_scf { 255 } else { s as u8 };
                    scf[s_at + k] = s as u8;
                }
            }
        }
        i_at += cnt;
        s_at += cnt;
        scfsi = scfsi.wrapping_mul(2);
    }
    for k in s_at..(s_at + 3).min(scf.len()) {
        scf[k] = 0;
    }
}

fn ldexp_q2(mut y: f32, mut exp_q2: i32) -> f32 {
    loop {
        let e = exp_q2.min(30 * 4);
        let shift = 1u32.checked_shl(30).and_then(|v| v.checked_shr((e >> 2) as u32)).unwrap_or(0);
        y *= EXPFRAC[(e & 3) as usize] * shift as f32;
        exp_q2 -= e;
        if exp_q2 <= 0 {
            break;
        }
    }
    y
}

fn decode_scalefactors(
    hdr: &Hdr,
    ist_pos: &mut [u8; 39],
    buf: &[u8],
    bs: &mut Bits,
    gr: &GrInfo,
    scf: &mut [f32; 40],
    ch: usize,
) {
    let row = usize::from(gr.n_short_sfb != 0) + usize::from(gr.n_long_sfb == 0);
    let mut partition = &SCF_PARTITIONS[row][..];
    let mut scf_size = [0u8; 4];
    let mut iscf = [0u8; 40];
    let scf_shift = i32::from(gr.scalefac_scale) + 1;
    let mut scfsi = i32::from(gr.scfsi);
    if test_mpeg1(hdr) {
        let part = SCFC_DECODE.get(usize::from(gr.scalefac_compress)).copied().unwrap_or(0);
        scf_size[0] = part >> 2;
        scf_size[1] = part >> 2;
        scf_size[2] = part & 3;
        scf_size[3] = part & 3;
    } else {
        let ist = usize::from(test_i_stereo(hdr) && ch != 0);
        let mut sfc = i32::from(gr.scalefac_compress >> ist);
        let mut k = ist * 3 * 4;
        while sfc >= 0 {
            let mut modprod = 1i32;
            for i in (0..4).rev() {
                let m = i32::from(MOD.get(k + i).copied().unwrap_or(1));
                scf_size[i] = (sfc / modprod % m) as u8;
                modprod *= m;
            }
            sfc -= modprod;
            k += 4;
        }
        partition = partition.get(k..).unwrap_or(&[]);
        scfsi = -16;
    }
    read_scalefactors(&mut iscf, ist_pos, &scf_size, partition, buf, bs, scfsi);
    let (n_long, n_short) = (usize::from(gr.n_long_sfb), usize::from(gr.n_short_sfb));
    if n_short != 0 {
        let sh = 3 - scf_shift;
        for i in (0..n_short).step_by(3) {
            for j in 0..3 {
                if let Some(x) = iscf.get_mut(n_long + i + j) {
                    *x = x.wrapping_add(gr.subblock_gain[j] << sh);
                }
            }
        }
    } else if gr.preflag != 0 {
        for (i, &p) in PREAMP.iter().enumerate() {
            iscf[11 + i] = iscf[11 + i].wrapping_add(p);
        }
    }
    let gain_exp = i32::from(gr.global_gain) + BITS_DEQUANTIZER_OUT * 4 - 210 - if is_ms_stereo(hdr) { 2 } else { 0 };
    let gain = ldexp_q2((1i32 << (MAX_SCFI / 4)) as f32, MAX_SCFI - gain_exp);
    for i in 0..(n_long + n_short).min(40) {
        scf[i] = ldexp_q2(gain, i32::from(iscf[i]) << scf_shift);
    }
}

// ---- Huffman decoding -------------------------------------------------------------------------

fn pow43(i: i32) -> f32 {
    usize::try_from(i).ok().and_then(|i| POW43.get(i)).copied().unwrap_or(0.0)
}

fn pow_43(mut x: i32) -> f32 {
    if x < 129 {
        return pow43(16 + x);
    }
    let mut mult = 256;
    if x < 1024 {
        mult = 16;
        x <<= 3;
    }
    let sign = (2 * x) & 64;
    let frac = ((x & 63) - sign) as f32 / ((x & !63) + sign) as f32;
    pow43(16 + ((x + sign) >> 6)) * (1.0 + frac * ((4.0 / 3.0) + frac * (2.0 / 9.0))) * mult as f32
}

/// The bit cache the Huffman decoder reads through: 32 bits ahead, bytes past the end
/// read as zero.
struct Cache<'a> {
    buf: &'a [u8],
    next: usize,
    end: usize,
    cache: u32,
    sh: i32,
}

impl Cache<'_> {
    fn peek(&self, n: u32) -> u32 {
        self.cache.checked_shr(32u32.wrapping_sub(n)).unwrap_or(0)
    }
    fn flush(&mut self, n: u32) {
        self.cache = self.cache.checked_shl(n).unwrap_or(0);
        self.sh += n as i32;
    }
    fn check(&mut self) {
        while self.sh >= 0 && self.next < self.end {
            let b = u32::from(self.buf.get(self.next).copied().unwrap_or(0));
            self.cache |= b.checked_shl(self.sh as u32).unwrap_or(0);
            self.next += 1;
            self.sh -= 8;
        }
    }
    fn pos(&self) -> i64 {
        self.next as i64 * 8 - 24 + i64::from(self.sh)
    }
    fn negative(&self) -> bool {
        (self.cache as i32) < 0
    }
}

fn tab(at: i64) -> i32 {
    usize::try_from(at).ok().and_then(|i| TABS.get(i)).map_or(0, |&v| i32::from(v))
}

/// The granule's 576 coefficients of one channel, from its Huffman-coded main data.
fn huffman(dst: &mut [f32], buf: &[u8], bs: &mut Bits, gr: &GrInfo, scf: &[f32; 40], limit: usize) {
    let lim = limit as i64;
    let mut one = 0.0f32;
    let mut ireg = 0usize;
    let mut big_val_cnt = i32::from(gr.big_values);
    let sfb = gr.sfbtab;
    let (mut sfb_at, mut scf_at, mut d) = (0usize, 0usize, 0usize);
    let next_sfb = |at: &mut usize| {
        let v = sfb.get(*at).copied().unwrap_or(0);
        *at += 1;
        i32::from(v)
    };
    let next_scf = |at: &mut usize| {
        let v = scf.get(*at).copied().unwrap_or(0.0);
        *at += 1;
        v
    };
    let start = bs.pos / 8;
    let mut c = Cache { buf, next: start, end: bs.limit / 8, cache: 0, sh: (bs.pos & 7) as i32 - 8 };
    for k in 0..4 {
        let b = if start + k < c.end { u32::from(buf.get(start + k).copied().unwrap_or(0)) } else { 0 };
        c.cache = (c.cache << 8) | b;
    }
    c.cache <<= bs.pos & 7;
    c.next += 4;

    'big: while big_val_cnt > 0 && c.pos() <= lim {
        let Some(&tab_num) = gr.table_select.get(ireg) else { break };
        let mut sfb_cnt = i32::from(gr.region_count[ireg]);
        ireg += 1;
        let codebook = i64::from(TABINDEX[usize::from(tab_num) & 31]);
        let linbits = u32::from(LINBITS[usize::from(tab_num) & 31]);
        loop {
            let np = next_sfb(&mut sfb_at) / 2;
            let mut pairs = big_val_cnt.min(np);
            one = next_scf(&mut scf_at);
            loop {
                if d + 2 > dst.len() {
                    break 'big;
                }
                let mut w = 5u32;
                let mut leaf = tab(codebook + i64::from(c.peek(w)));
                if c.pos() > lim {
                    break;
                }
                while leaf < 0 {
                    c.flush(w);
                    w = (leaf & 7) as u32;
                    leaf = tab(codebook + i64::from(c.peek(w)) - i64::from(leaf >> 3));
                }
                c.flush((leaf >> 8) as u32);
                for _ in 0..2 {
                    let mut lsb = leaf & 0x0F;
                    if linbits != 0 && lsb == 15 {
                        lsb += c.peek(linbits) as i32;
                        c.flush(linbits);
                        c.check();
                        dst[d] = one * pow_43(lsb) * if c.negative() { -1.0 } else { 1.0 };
                    } else {
                        dst[d] = pow43(16 + lsb - 16 * (c.cache >> 31) as i32) * one;
                    }
                    c.flush(u32::from(lsb != 0));
                    d += 1;
                    leaf >>= 4;
                }
                c.check();
                pairs -= 1;
                if pairs == 0 {
                    break;
                }
            }
            big_val_cnt -= np;
            if big_val_cnt <= 0 {
                break;
            }
            sfb_cnt -= 1;
            if sfb_cnt < 0 {
                break;
            }
        }
    }

    let mut np = 1 - big_val_cnt;
    loop {
        if d + 4 > dst.len() {
            break;
        }
        let codebook: &[u8] = if gr.count1_table != 0 { &TAB33 } else { &TAB32 };
        let at = |i: i64| usize::try_from(i).ok().and_then(|i| codebook.get(i)).map_or(0, |&v| i32::from(v));
        let mut leaf = at(i64::from(c.peek(4)));
        if leaf & 8 == 0 {
            let more = (c.cache << 4).checked_shr(32 - (leaf & 3) as u32).unwrap_or(0);
            leaf = at(i64::from(leaf >> 3) + i64::from(more));
        }
        c.flush((leaf & 7) as u32);
        if c.pos() > lim {
            break;
        }
        np -= 1;
        if np == 0 {
            np = next_sfb(&mut sfb_at) / 2;
            if np == 0 {
                break;
            }
            one = next_scf(&mut scf_at);
        }
        for s in 0..2 {
            if leaf & (128 >> s) != 0 {
                dst[d + s] = if c.negative() { -one } else { one };
                c.flush(1);
            }
        }
        np -= 1;
        if np == 0 {
            np = next_sfb(&mut sfb_at) / 2;
            if np == 0 {
                break;
            }
            one = next_scf(&mut scf_at);
        }
        for s in 2..4 {
            if leaf & (128 >> s) != 0 {
                dst[d + s] = if c.negative() { -one } else { one };
                c.flush(1);
            }
        }
        c.check();
        d += 4;
    }
    bs.pos = limit;
}

// ---- stereo ---------------------------------------------------------------------------------

/// Mid/side to left/right: `g` holds both channels, the right one 576 after the left.
fn midside_stereo(g: &mut [f32], left: usize, n: usize) {
    for i in 0..n {
        let (l, r) = (left + i, left + i + 576);
        if r >= g.len() {
            break;
        }
        let (a, b) = (g[l], g[r]);
        g[l] = a + b;
        g[r] = a - b;
    }
}

fn intensity_stereo_band(g: &mut [f32], left: usize, n: usize, kl: f32, kr: f32) {
    for i in 0..n {
        let (l, r) = (left + i, left + i + 576);
        if r >= g.len() {
            break;
        }
        g[r] = g[l] * kr;
        g[l] *= kl;
    }
}

fn stereo_top_band(g: &[f32], sfb: &[u8], nbands: usize, max_band: &mut [i32; 3]) {
    *max_band = [-1; 3];
    let mut right = 576;
    for i in 0..nbands {
        let width = usize::from(sfb.get(i).copied().unwrap_or(0));
        let mut k = 0;
        while k < width {
            let at = |j: usize| g.get(right + j).copied().unwrap_or(0.0);
            if at(k) != 0.0 || at(k + 1) != 0.0 {
                max_band[i % 3] = i as i32;
                break;
            }
            k += 2;
        }
        right += width;
    }
}

fn stereo_process(g: &mut [f32], ist_pos: &[u8; 39], sfb: &[u8], hdr: &Hdr, max_band: &[i32; 3], mpeg2_sh: u16) {
    let mpeg1 = test_mpeg1(hdr);
    let max_pos: u32 = if mpeg1 { 7 } else { 64 };
    let mut left = 0usize;
    let mut i = 0usize;
    while let Some(&width) = sfb.get(i).filter(|&&w| w != 0) {
        let width = usize::from(width);
        let ipos = u32::from(ist_pos.get(i).copied().unwrap_or(0));
        if i as i32 > max_band[i % 3] && ipos < max_pos {
            let s = if test_ms_stereo(hdr) { std::f32::consts::SQRT_2 } else { 1.0 };
            let (kl, kr) = if mpeg1 {
                (PAN[2 * ipos as usize], PAN[2 * ipos as usize + 1])
            } else {
                let kr = ldexp_q2(1.0, (((ipos + 1) >> 1) << mpeg2_sh) as i32);
                if ipos & 1 != 0 { (kr, 1.0) } else { (1.0, kr) }
            };
            intensity_stereo_band(g, left, width, kl * s, kr * s);
        } else if test_ms_stereo(hdr) {
            midside_stereo(g, left, width);
        }
        left += width;
        i += 1;
    }
}

#[allow(clippy::needless_range_loop)]
fn intensity_stereo(g: &mut [f32], ist_pos: &mut [u8; 39], gr: &GrInfo, gr_next: &GrInfo, hdr: &Hdr) {
    let mut max_band = [-1i32; 3];
    let n_sfb = usize::from(gr.n_long_sfb) + usize::from(gr.n_short_sfb);
    let max_blocks = if gr.n_short_sfb != 0 { 3 } else { 1 };
    stereo_top_band(g, gr.sfbtab, n_sfb, &mut max_band);
    if gr.n_long_sfb != 0 {
        let m = max_band[0].max(max_band[1]).max(max_band[2]);
        max_band = [m; 3];
    }
    for i in 0..max_blocks {
        let default_pos = if test_mpeg1(hdr) { 3 } else { 0 };
        let itop = (n_sfb + i).wrapping_sub(max_blocks);
        let prev = itop.wrapping_sub(max_blocks);
        let v = if max_band[i] as i64 >= prev as i64 { default_pos } else { ist_pos.get(prev).copied().unwrap_or(0) };
        if let Some(x) = ist_pos.get_mut(itop) {
            *x = v;
        }
    }
    stereo_process(g, ist_pos, gr.sfbtab, hdr, &max_band, gr_next.scalefac_compress & 1);
}

// ---- the inverse transform --------------------------------------------------------------------

fn reorder(g: &mut [f32], from: usize, scratch: &mut [f32], sfb: &[u8]) {
    let (mut src, mut dst, mut at) = (from, 0usize, 0usize);
    let get = |g: &[f32], i: usize| g.get(i).copied().unwrap_or(0.0);
    while let Some(&len) = sfb.get(at).filter(|&&l| l != 0) {
        let len = usize::from(len);
        for _ in 0..len {
            if dst + 3 > scratch.len() {
                break;
            }
            scratch[dst] = get(g, src);
            scratch[dst + 1] = get(g, src + len);
            scratch[dst + 2] = get(g, src + 2 * len);
            dst += 3;
            src += 1;
        }
        at += 3;
        src += 2 * len;
    }
    let n = dst.min(g.len().saturating_sub(from));
    g[from..from + n].copy_from_slice(&scratch[..n]);
}

fn antialias(g: &mut [f32], from: usize, nbands: i32) {
    let mut base = from;
    for _ in 0..nbands.max(0) {
        if base + 26 > g.len() {
            break;
        }
        for i in 0..8 {
            let u = g[base + 18 + i];
            let d = g[base + 17 - i];
            g[base + 18 + i] = u * AA[0][i] - d * AA[1][i];
            g[base + 17 - i] = u * AA[1][i] + d * AA[0][i];
        }
        base += 18;
    }
}

fn dct3_9(y: &mut [f32; 9]) {
    let (mut s0, mut s2, mut s4, mut s6, mut s8) = (y[0], y[2], y[4], y[6], y[8]);
    let mut t0 = s0 + s6 * 0.5;
    s0 -= s6;
    let mut t4 = (s4 + s2) * 0.93969262;
    let mut t2 = (s8 + s2) * 0.76604444;
    s6 = (s4 - s8) * 0.17364818;
    s4 += s8 - s2;

    s2 = s0 - s4 * 0.5;
    y[4] = s4 + s0;
    s8 = t0 - t2 + s6;
    s0 = t0 - t4 + t2;
    s4 = t0 + t4 - s6;

    let (mut s1, mut s3, mut s5, mut s7) = (y[1], y[3], y[5], y[7]);

    s3 *= 0.86602540;
    t0 = (s5 + s1) * 0.98480775;
    t4 = (s5 - s7) * 0.34202014;
    t2 = (s1 + s7) * 0.64278761;
    s1 = (s1 - s5 - s7) * 0.86602540;

    s5 = t0 - s3 - t2;
    s7 = t4 - s3 - t0;
    s3 = t4 + s3 - t2;

    y[0] = s4 - s7;
    y[1] = s2 + s1;
    y[2] = s0 - s3;
    y[3] = s8 + s5;
    y[5] = s8 - s5;
    y[6] = s0 + s3;
    y[7] = s2 - s1;
    y[8] = s4 + s7;
}

fn imdct36(g: &mut [f32], from: usize, overlap: &mut [f32], ov_from: usize, window: &[f32; 18], nbands: usize) {
    for j in 0..nbands {
        let (b, o) = (from + 18 * j, ov_from + 9 * j);
        if b + 18 > g.len() || o + 9 > overlap.len() {
            break;
        }
        let x = &mut g[b..b + 18];
        let (mut co, mut si) = ([0f32; 9], [0f32; 9]);
        co[0] = -x[0];
        si[0] = x[17];
        for i in 0..4 {
            si[8 - 2 * i] = x[4 * i + 1] - x[4 * i + 2];
            co[1 + 2 * i] = x[4 * i + 1] + x[4 * i + 2];
            si[7 - 2 * i] = x[4 * i + 4] - x[4 * i + 3];
            co[2 + 2 * i] = -(x[4 * i + 3] + x[4 * i + 4]);
        }
        dct3_9(&mut co);
        dct3_9(&mut si);
        si[1] = -si[1];
        si[3] = -si[3];
        si[5] = -si[5];
        si[7] = -si[7];
        let ov = &mut overlap[o..o + 9];
        for i in 0..9 {
            let ovl = ov[i];
            let sum = co[i] * TWID9[9 + i] + si[i] * TWID9[i];
            ov[i] = co[i] * TWID9[i] - si[i] * TWID9[9 + i];
            x[i] = ovl * window[i] - sum * window[9 + i];
            x[17 - i] = ovl * window[9 + i] + sum * window[i];
        }
    }
}

fn idct3(x0: f32, x1: f32, x2: f32) -> [f32; 3] {
    let m1 = x1 * 0.86602540;
    let a1 = x0 - x2 * 0.5;
    [a1 + m1, x0 + x2, a1 - m1]
}

fn imdct12(x: &[f32; 18], k: usize, ov: &mut [f32; 3]) -> [f32; 6] {
    let co = idct3(-x[k], x[k + 6] + x[k + 3], x[k + 12] + x[k + 9]);
    let mut si = idct3(x[k + 15], x[k + 12] - x[k + 9], x[k + 6] - x[k + 3]);
    si[1] = -si[1];
    let mut dst = [0f32; 6];
    for i in 0..3 {
        let ovl = ov[i];
        let sum = co[i] * TWID3[3 + i] + si[i] * TWID3[i];
        ov[i] = co[i] * TWID3[i] - si[i] * TWID3[3 + i];
        dst[i] = ovl * TWID3[2 - i] - sum * TWID3[5 - i];
        dst[5 - i] = ovl * TWID3[5 - i] + sum * TWID3[2 - i];
    }
    dst
}

fn imdct_short(g: &mut [f32], from: usize, overlap: &mut [f32], ov_from: usize, nbands: usize) {
    for j in 0..nbands {
        let (b, o) = (from + 18 * j, ov_from + 9 * j);
        if b + 18 > g.len() || o + 9 > overlap.len() {
            break;
        }
        let mut tmp = [0f32; 18];
        tmp.copy_from_slice(&g[b..b + 18]);
        g[b..b + 6].copy_from_slice(&overlap[o..o + 6]);
        let mut ov = [overlap[o + 6], overlap[o + 7], overlap[o + 8]];
        let r1 = imdct12(&tmp, 0, &mut ov);
        g[b + 6..b + 12].copy_from_slice(&r1);
        let r2 = imdct12(&tmp, 1, &mut ov);
        g[b + 12..b + 18].copy_from_slice(&r2);
        let r3 = imdct12(&tmp, 2, &mut ov);
        overlap[o..o + 6].copy_from_slice(&r3);
        overlap[o + 6..o + 9].copy_from_slice(&ov);
    }
}

fn change_sign(g: &mut [f32], from: usize) {
    for b in 0..16 {
        let base = from + 18 + 36 * b;
        for i in (1..18).step_by(2) {
            if let Some(x) = g.get_mut(base + i) {
                *x = -*x;
            }
        }
    }
}

fn imdct_gr(g: &mut [f32], from: usize, overlap: &mut [f32], block_type: u8, n_long_bands: usize) {
    let (mut at, mut ov) = (from, 0usize);
    if n_long_bands != 0 {
        imdct36(g, at, overlap, ov, &MDCT_WINDOW[0], n_long_bands);
        at += 18 * n_long_bands;
        ov += 9 * n_long_bands;
    }
    let rest = 32usize.saturating_sub(n_long_bands);
    if block_type == SHORT_BLOCK_TYPE {
        imdct_short(g, at, overlap, ov, rest);
    } else {
        imdct36(g, at, overlap, ov, &MDCT_WINDOW[usize::from(block_type == STOP_BLOCK_TYPE)], rest);
    }
}

// ---- synthesis --------------------------------------------------------------------------------

fn dct_ii(g: &mut [f32], from: usize, n: usize) {
    for k in 0..n {
        let mut t = [[0f32; 8]; 4];
        let y = from + k;
        if y + 31 * 18 >= g.len() {
            break;
        }
        for i in 0..8 {
            let x0 = g[y + i * 18];
            let x1 = g[y + (15 - i) * 18];
            let x2 = g[y + (16 + i) * 18];
            let x3 = g[y + (31 - i) * 18];
            let t0 = x0 + x3;
            let t1 = x1 + x2;
            let t2 = (x1 - x2) * SEC[3 * i];
            let t3 = (x0 - x3) * SEC[3 * i + 1];
            t[0][i] = t0 + t1;
            t[1][i] = (t0 - t1) * SEC[3 * i + 2];
            t[2][i] = t3 + t2;
            t[3][i] = (t3 - t2) * SEC[3 * i + 2];
        }
        for x in t.iter_mut() {
            let (mut x0, mut x1, mut x2, mut x3, mut x4, mut x5, mut x6, mut x7) =
                (x[0], x[1], x[2], x[3], x[4], x[5], x[6], x[7]);
            let mut xt = x0 - x7;
            x0 += x7;
            x7 = x1 - x6;
            x1 += x6;
            x6 = x2 - x5;
            x2 += x5;
            x5 = x3 - x4;
            x3 += x4;
            x4 = x0 - x3;
            x0 += x3;
            x3 = x1 - x2;
            x1 += x2;
            x[0] = x0 + x1;
            x[4] = (x0 - x1) * 0.70710677;
            x5 += x6;
            x6 = (x6 + x7) * 0.70710677;
            x7 += xt;
            x3 = (x3 + x4) * 0.70710677;
            x5 -= x7 * 0.198912367; // rotate by PI/8
            x7 += x5 * 0.382683432;
            x5 -= x7 * 0.198912367;
            x0 = xt - x6;
            xt += x6;
            x[1] = (xt + x7) * 0.50979561;
            x[2] = (x4 + x3) * 0.54119611;
            x[3] = (x0 - x5) * 0.60134488;
            x[5] = (x0 + x5) * 0.89997619;
            x[6] = (x4 - x3) * 1.30656302;
            x[7] = (xt - x7) * 2.56291556;
        }
        let mut y = y;
        for i in 0..7 {
            g[y] = t[0][i];
            g[y + 18] = t[2][i] + t[3][i] + t[3][i + 1];
            g[y + 36] = t[1][i] + t[1][i + 1];
            g[y + 54] = t[2][i + 1] + t[3][i] + t[3][i + 1];
            y += 4 * 18;
        }
        g[y] = t[0][7];
        g[y + 18] = t[2][7] + t[3][7];
        g[y + 36] = t[1][7];
        g[y + 54] = t[3][7];
    }
}

fn scale_pcm(sample: f32) -> i16 {
    if sample >= 32766.5 {
        return 32767;
    }
    if sample <= -32767.5 {
        return -32768;
    }
    let s = (sample + 0.5) as i16;
    s - i16::from(s < 0) // away from zero, to be compliant
}

fn synth_pair(pcm: &mut [i16], at: usize, nch: usize, lins: &[f32], z: usize) {
    let v = |k: usize| lins.get(z + k).copied().unwrap_or(0.0);
    let mut a = (v(14 * 64) - v(0)) * 29.0;
    a += (v(64) + v(13 * 64)) * 213.0;
    a += (v(12 * 64) - v(2 * 64)) * 459.0;
    a += (v(3 * 64) + v(11 * 64)) * 2037.0;
    a += (v(10 * 64) - v(4 * 64)) * 5153.0;
    a += (v(5 * 64) + v(9 * 64)) * 6574.0;
    a += (v(8 * 64) - v(6 * 64)) * 37489.0;
    a += v(7 * 64) * 75038.0;
    if let Some(p) = pcm.get_mut(at) {
        *p = scale_pcm(a);
    }
    let v = |k: usize| lins.get(z + 2 + k).copied().unwrap_or(0.0);
    a = v(14 * 64) * 104.0;
    a += v(12 * 64) * 1567.0;
    a += v(10 * 64) * 9727.0;
    a += v(8 * 64) * 64019.0;
    a += v(6 * 64) * -9975.0;
    a += v(4 * 64) * -45.0;
    a += v(2 * 64) * 146.0;
    a += v(0) * -5.0;
    if let Some(p) = pcm.get_mut(at + 16 * nch) {
        *p = scale_pcm(a);
    }
}

/// Two of a granule's 18 subband sample rows into 64 samples a channel: `xl` the left
/// channel's first in `g` (the right one 576 on), written at `dst` in `pcm`, with `lins`
/// (from `l`) the filter's history.
#[allow(clippy::too_many_arguments)]
fn synth(g: &[f32], xl: usize, pcm: &mut [i16], dst: usize, nch: usize, lins: &mut [f32], l: usize) {
    let xr = xl + 576 * (nch - 1);
    let dstl = dst;
    let dstr = dst + (nch - 1);
    let x = |i: usize| g.get(i).copied().unwrap_or(0.0);
    let z = (l + 15 * 64) as isize;
    let set = |lins: &mut [f32], i: isize, v: f32| {
        if let Some(p) = usize::try_from(z + i).ok().and_then(|i| lins.get_mut(i)) {
            *p = v;
        }
    };
    let get = |lins: &[f32], i: isize| usize::try_from(z + i).ok().and_then(|i| lins.get(i)).copied().unwrap_or(0.0);
    set(lins, 4 * 15, x(xl + 18 * 16));
    set(lins, 4 * 15 + 1, x(xr + 18 * 16));
    set(lins, 4 * 15 + 2, x(xl));
    set(lins, 4 * 15 + 3, x(xr));
    set(lins, 4 * 31, x(xl + 1 + 18 * 16));
    set(lins, 4 * 31 + 1, x(xr + 1 + 18 * 16));
    set(lins, 4 * 31 + 2, x(xl + 1));
    set(lins, 4 * 31 + 3, x(xr + 1));

    synth_pair(pcm, dstr, nch, lins, l + 4 * 15 + 1);
    synth_pair(pcm, dstr + 32 * nch, nch, lins, l + 4 * 15 + 64 + 1);
    synth_pair(pcm, dstl, nch, lins, l + 4 * 15);
    synth_pair(pcm, dstl + 32 * nch, nch, lins, l + 4 * 15 + 64);

    let mut w = 0usize;
    let put = |pcm: &mut [i16], at: usize, v: f32| {
        if let Some(p) = pcm.get_mut(at) {
            *p = scale_pcm(v);
        }
    };
    for i in (0..15isize).rev() {
        let iu = i as usize;
        set(lins, 4 * i, x(xl + 18 * (31 - iu)));
        set(lins, 4 * i + 1, x(xr + 18 * (31 - iu)));
        set(lins, 4 * i + 2, x(xl + 1 + 18 * (31 - iu)));
        set(lins, 4 * i + 3, x(xr + 1 + 18 * (31 - iu)));
        set(lins, 4 * (i + 16), x(xl + 1 + 18 * (1 + iu)));
        set(lins, 4 * (i + 16) + 1, x(xr + 1 + 18 * (1 + iu)));
        set(lins, 4 * (i - 16) + 2, x(xl + 18 * (1 + iu)));
        set(lins, 4 * (i - 16) + 3, x(xr + 18 * (1 + iu)));

        let (mut a, mut b) = ([0f32; 4], [0f32; 4]);
        // (S0(0) S2(1) S1(2) S2(3) S1(4) S2(5) S1(6) S2(7): the first sets, the others add)
        for k in 0..8isize {
            let (w0, w1) = (WIN.get(w).copied().unwrap_or(0.0), WIN.get(w + 1).copied().unwrap_or(0.0));
            w += 2;
            for j in 0..4isize {
                let vz = get(lins, 4 * i - k * 64 + j);
                let vy = get(lins, 4 * i - (15 - k) * 64 + j);
                let ju = j as usize;
                if k == 0 {
                    b[ju] = vz * w1 + vy * w0;
                    a[ju] = vz * w0 - vy * w1;
                } else if k % 2 == 0 {
                    b[ju] += vz * w1 + vy * w0;
                    a[ju] += vz * w0 - vy * w1;
                } else {
                    b[ju] += vz * w1 + vy * w0;
                    a[ju] += vy * w1 - vz * w0;
                }
            }
        }
        put(pcm, dstr + (15 - iu) * nch, a[1]);
        put(pcm, dstr + (17 + iu) * nch, b[1]);
        put(pcm, dstl + (15 - iu) * nch, a[0]);
        put(pcm, dstl + (17 + iu) * nch, b[0]);
        put(pcm, dstr + (47 - iu) * nch, a[3]);
        put(pcm, dstr + (49 + iu) * nch, b[3]);
        put(pcm, dstl + (47 - iu) * nch, a[2]);
        put(pcm, dstl + (49 + iu) * nch, b[2]);
    }
}

#[allow(clippy::too_many_arguments)]
fn synth_granule(
    qmf_state: &mut [f32; 15 * 64],
    g: &mut [f32],
    nbands: usize,
    nch: usize,
    pcm: &mut [i16],
    at: usize,
    lins: &mut [f32],
) {
    for i in 0..nch {
        dct_ii(g, 576 * i, nbands);
    }
    lins[..15 * 64].copy_from_slice(qmf_state);
    lins[15 * 64..15 * 64 + 64 * nbands].fill(0.0);
    for i in (0..nbands).step_by(2) {
        synth(g, i, pcm, at + 32 * nch * i, nch, lins, i * 64);
    }
    if nch == 1 {
        for i in (0..15 * 64).step_by(2) {
            qmf_state[i] = lins[nbands * 64 + i];
        }
    } else {
        qmf_state.copy_from_slice(&lins[nbands * 64..nbands * 64 + 15 * 64]);
    }
}

// ---- frames -----------------------------------------------------------------------------------

#[derive(Default)]
struct FrameInfo {
    frame_bytes: usize,
    channels: usize,
    hz: u32,
}

/// What lasts from frame to frame (mp3dec_t), and the C's scratch space, kept too: a
/// value the C reads before writing in a frame is the last frame's there.
struct Decoder {
    mdct_overlap: [[f32; 9 * 32]; 2],
    qmf_state: [f32; 15 * 64],
    reserv: usize,
    free_format_bytes: usize,
    header: Hdr,
    reserv_buf: [u8; MAX_BITRESERVOIR_BYTES],
    maindata: Vec<u8>,
    bs: Bits,
    gr_info: [GrInfo; 4],
    grbuf: Vec<f32>,
    scf: [f32; 40],
    syn: Vec<f32>,
    ist_pos: [[u8; 39]; 2],
}

impl Decoder {
    fn new() -> Decoder {
        Decoder {
            mdct_overlap: [[0.0; 9 * 32]; 2],
            qmf_state: [0.0; 15 * 64],
            reserv: 0,
            free_format_bytes: 0,
            header: [0; 4],
            reserv_buf: [0; MAX_BITRESERVOIR_BYTES],
            maindata: vec![0; MAX_BITRESERVOIR_BYTES + MAX_L3_FRAME_PAYLOAD_BYTES],
            bs: Bits::default(),
            gr_info: [GrInfo::default(); 4],
            grbuf: vec![0.0; 2 * 576],
            scf: [0.0; 40],
            syn: vec![0.0; (18 + 15) * 2 * 32],
            ist_pos: [[0; 39]; 2],
        }
    }

    /// mp3dec_t's own state set to nothing, as a lost sync does.
    fn reset(&mut self) {
        self.mdct_overlap = [[0.0; 9 * 32]; 2];
        self.qmf_state = [0.0; 15 * 64];
        self.reserv = 0;
        self.free_format_bytes = 0;
        self.header = [0; 4];
        self.reserv_buf = [0; MAX_BITRESERVOIR_BYTES];
    }

    fn save_reservoir(&mut self) {
        let mut pos = self.bs.pos.div_ceil(8);
        let mut remains = (self.bs.limit / 8).saturating_sub(pos);
        if remains > MAX_BITRESERVOIR_BYTES {
            pos += remains - MAX_BITRESERVOIR_BYTES;
            remains = MAX_BITRESERVOIR_BYTES;
        }
        if remains > 0 {
            self.reserv_buf[..remains].copy_from_slice(&self.maindata[pos..pos + remains]);
        }
        self.reserv = remains;
    }

    fn restore_reservoir(&mut self, frame: &[u8], bs: &Bits, main_data_begin: usize) -> bool {
        let frame_bytes = (bs.limit - bs.pos) / 8;
        let bytes_have = self.reserv.min(main_data_begin);
        let from = self.reserv.saturating_sub(main_data_begin);
        self.maindata[..bytes_have].copy_from_slice(&self.reserv_buf[from..from + bytes_have]);
        let src = bs.pos / 8;
        let n = frame_bytes.min(frame.len().saturating_sub(src)).min(self.maindata.len() - bytes_have);
        self.maindata[bytes_have..bytes_have + n].copy_from_slice(&frame[src..src + n]);
        self.bs = Bits::new(bytes_have + n);
        self.reserv >= main_data_begin
    }

    fn l3_decode(&mut self, gr_at: usize, nch: usize) {
        let hdr = self.header;
        for ch in 0..nch {
            let gr = self.gr_info[gr_at + ch];
            let limit = self.bs.pos + usize::from(gr.part_23_length);
            decode_scalefactors(&hdr, &mut self.ist_pos[ch], &self.maindata, &mut self.bs, &gr, &mut self.scf, ch);
            let dst = &mut self.grbuf[576 * ch..576 * ch + 576];
            huffman(dst, &self.maindata, &mut self.bs, &gr, &self.scf, limit);
        }
        if test_i_stereo(&hdr) {
            let (gr, next) = (self.gr_info[gr_at], self.gr_info[(gr_at + 1).min(3)]);
            intensity_stereo(&mut self.grbuf, &mut self.ist_pos[1], &gr, &next, &hdr);
        } else if is_ms_stereo(&hdr) {
            midside_stereo(&mut self.grbuf, 0, 576);
        }
        for ch in 0..nch {
            let gr = self.gr_info[gr_at + ch];
            let mut aa_bands = 31;
            let n_long_bands =
                (if gr.mixed_block_flag != 0 { 2 } else { 0 }) << u32::from(get_my_sample_rate(&hdr) == 2);
            if gr.n_short_sfb != 0 {
                aa_bands = n_long_bands as i32 - 1;
                let sfb = gr.sfbtab.get(usize::from(gr.n_long_sfb)..).unwrap_or(&[]);
                reorder(&mut self.grbuf, 576 * ch + n_long_bands * 18, &mut self.syn, sfb);
            }
            antialias(&mut self.grbuf, 576 * ch, aa_bands);
            let (from, to) = (576 * ch, 576 * ch + 576);
            imdct_gr(&mut self.grbuf[from..to], 0, &mut self.mdct_overlap[ch], gr.block_type, n_long_bands);
            change_sign(&mut self.grbuf, 576 * ch);
        }
    }

    /// Decodes the frame at the start of `mp3` (past garbage, finding one) into `pcm`:
    /// the samples a channel it gave, and where it ended.
    fn decode_frame(&mut self, mp3: &[u8], pcm: &mut [i16; MAX_SAMPLES_PER_FRAME]) -> (usize, FrameInfo) {
        let mut info = FrameInfo::default();
        let mut i = 0usize;
        let mut frame_size = 0usize;
        self.ist_pos = [[0; 39]; 2];
        let first = hdr_at(mp3, 0);
        if mp3.len() > 4 && self.header[0] == 0xff && hdr_compare(&self.header, &first) {
            frame_size = frame_bytes(&first, self.free_format_bytes) + padding(&first);
            if frame_size != mp3.len()
                && (frame_size + HDR_SIZE > mp3.len() || !hdr_compare(&first, &hdr_at(mp3, frame_size)))
            {
                frame_size = 0;
            }
        }
        if frame_size == 0 {
            self.reset();
            let (at, size) = find_frame(mp3, &mut self.free_format_bytes);
            i = at;
            frame_size = size;
            if frame_size == 0 || i + frame_size > mp3.len() {
                info.frame_bytes = i;
                return (0, info);
            }
        }
        let hdr = hdr_at(mp3, i);
        self.header = hdr;
        info.frame_bytes = i + frame_size;
        info.channels = if is_mono(&hdr) { 1 } else { 2 };
        info.hz = sample_rate_hz(&hdr);
        if frame_size < HDR_SIZE {
            return (0, info);
        }
        let frame = &mp3[i + HDR_SIZE..i + frame_size];
        let mut bs = Bits::new(frame.len());
        if is_crc(&hdr) {
            bs.get(frame, 16);
        }
        if 4 - get_layer(&hdr) != 3 {
            return (0, info); // layers I and II aren't decoded
        }
        let main_data_begin = read_side_info(frame, &mut bs, &mut self.gr_info, &hdr);
        if main_data_begin < 0 || bs.pos > bs.limit {
            self.header[0] = 0;
            return (0, info);
        }
        let success = self.restore_reservoir(frame, &bs, main_data_begin as usize);
        if success {
            let granules = if test_mpeg1(&hdr) { 2 } else { 1 };
            for igr in 0..granules {
                self.grbuf.fill(0.0);
                self.l3_decode(igr * info.channels, info.channels);
                synth_granule(
                    &mut self.qmf_state,
                    &mut self.grbuf,
                    18,
                    info.channels,
                    pcm,
                    igr * 576 * info.channels,
                    &mut self.syn,
                );
            }
        }
        self.save_reservoir();
        let samples = if success { frame_samples(&self.header) as usize } else { 0 };
        (samples, info)
    }
}

fn hdr_is_null_or_tag(b: &[u8], at: usize) -> bool {
    let h = hdr_at(b, at);
    h == [0; 4] || (b.len() - at == 128 && &h[..3] == b"TAG")
}

/// Whether the headers following the one at `at` (frame after frame) match it.
fn match_frame(b: &[u8], at: usize, frame_bytes_given: usize) -> bool {
    let hdr = hdr_at(b, at);
    let bytes = b.len() - at;
    let mut i = 0usize;
    for nmatch in 0..MAX_FRAME_SYNC_MATCHES {
        let h = hdr_at(b, at + i);
        i += frame_bytes(&h, frame_bytes_given) + padding(&h);
        if i + HDR_SIZE > bytes {
            return nmatch > 0;
        }
        if hdr_is_null_or_tag(b, at + i) {
            return nmatch > 0;
        }
        if !hdr_compare(&hdr, &hdr_at(b, at + i)) {
            return false;
        }
    }
    true
}

/// The first frame in `b`: where it starts and its length with its padding (0 when none).
fn find_frame(b: &[u8], free_format_bytes: &mut usize) -> (usize, usize) {
    let n = b.len();
    for i in 0..n.saturating_sub(HDR_SIZE) {
        let h = hdr_at(b, i);
        if !hdr_valid(&h) {
            continue;
        }
        let mut fb = frame_bytes(&h, *free_format_bytes);
        let mut frame_and_padding = fb + padding(&h);
        let mut k = HDR_SIZE;
        while fb == 0 && k < MAX_FREE_FORMAT_FRAME_SIZE && i + 2 * k < n - HDR_SIZE {
            if hdr_compare(&h, &hdr_at(b, i + k)) {
                let f = k - padding(&h);
                let nextfb = f + padding(&hdr_at(b, i + k));
                if !(i + k + nextfb + HDR_SIZE > n || !hdr_compare(&h, &hdr_at(b, i + k + nextfb))) {
                    frame_and_padding = k;
                    fb = f;
                    *free_format_bytes = f;
                }
            }
            k += 1;
        }
        if (fb != 0 && i + frame_and_padding <= n && match_frame(b, i, fb)) || (i == 0 && frame_and_padding == n) {
            return (i, frame_and_padding);
        }
        *free_format_bytes = 0;
    }
    (n, 0)
}

// ---- tables (minimp3's) ---------------------------------------------------------------------

#[rustfmt::skip]
const SCF_LONG: [[u8; 23]; 8] = [
    [6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54, 0],
    [12, 12, 12, 12, 12, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 76, 90, 2, 2, 2, 2, 2, 0],
    [6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54, 0],
    [6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 18, 22, 26, 32, 38, 46, 54, 62, 70, 76, 36, 0],
    [6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54, 0],
    [4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 10, 12, 16, 20, 24, 28, 34, 42, 50, 54, 76, 158, 0],
    [4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 10, 12, 16, 18, 22, 28, 34, 40, 46, 54, 54, 192, 0],
    [4, 4, 4, 4, 4, 4, 6, 6, 8, 10, 12, 16, 20, 24, 30, 38, 46, 56, 68, 84, 102, 26, 0],
];
#[rustfmt::skip]
const SCF_SHORT: [[u8; 40]; 8] = [
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 24, 24, 24, 30, 30, 30, 40, 40, 40, 18, 18, 18, 0],
    [8, 8, 8, 8, 8, 8, 8, 8, 8, 12, 12, 12, 16, 16, 16, 20, 20, 20, 24, 24, 24, 28, 28, 28, 36, 36, 36, 2, 2, 2, 2, 2, 2, 2, 2, 2, 26, 26, 26, 0],
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 6, 6, 6, 8, 8, 8, 10, 10, 10, 14, 14, 14, 18, 18, 18, 26, 26, 26, 32, 32, 32, 42, 42, 42, 18, 18, 18, 0],
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 24, 24, 24, 32, 32, 32, 44, 44, 44, 12, 12, 12, 0],
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 24, 24, 24, 30, 30, 30, 40, 40, 40, 18, 18, 18, 0],
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 22, 22, 22, 30, 30, 30, 56, 56, 56, 0],
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 6, 6, 6, 10, 10, 10, 12, 12, 12, 14, 14, 14, 16, 16, 16, 20, 20, 20, 26, 26, 26, 66, 66, 66, 0],
    [4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 8, 8, 12, 12, 12, 16, 16, 16, 20, 20, 20, 26, 26, 26, 34, 34, 34, 42, 42, 42, 12, 12, 12, 0],
];
#[rustfmt::skip]
const SCF_MIXED: [[u8; 40]; 8] = [
    [6, 6, 6, 6, 6, 6, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 24, 24, 24, 30, 30, 30, 40, 40, 40, 18, 18, 18, 0, 0, 0, 0],
    [12, 12, 12, 4, 4, 4, 8, 8, 8, 12, 12, 12, 16, 16, 16, 20, 20, 20, 24, 24, 24, 28, 28, 28, 36, 36, 36, 2, 2, 2, 2, 2, 2, 2, 2, 2, 26, 26, 26, 0],
    [6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 8, 8, 8, 10, 10, 10, 14, 14, 14, 18, 18, 18, 26, 26, 26, 32, 32, 32, 42, 42, 42, 18, 18, 18, 0, 0, 0, 0],
    [6, 6, 6, 6, 6, 6, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 24, 24, 24, 32, 32, 32, 44, 44, 44, 12, 12, 12, 0, 0, 0, 0],
    [6, 6, 6, 6, 6, 6, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 24, 24, 24, 30, 30, 30, 40, 40, 40, 18, 18, 18, 0, 0, 0, 0],
    [4, 4, 4, 4, 4, 4, 6, 6, 4, 4, 4, 6, 6, 6, 8, 8, 8, 10, 10, 10, 12, 12, 12, 14, 14, 14, 18, 18, 18, 22, 22, 22, 30, 30, 30, 56, 56, 56, 0, 0],
    [4, 4, 4, 4, 4, 4, 6, 6, 4, 4, 4, 6, 6, 6, 6, 6, 6, 10, 10, 10, 12, 12, 12, 14, 14, 14, 16, 16, 16, 20, 20, 20, 26, 26, 26, 66, 66, 66, 0, 0],
    [4, 4, 4, 4, 4, 4, 6, 6, 4, 4, 4, 6, 6, 6, 8, 8, 8, 12, 12, 12, 16, 16, 16, 20, 20, 20, 26, 26, 26, 34, 34, 34, 42, 42, 42, 12, 12, 12, 0, 0],
];
#[rustfmt::skip]
const SCF_PARTITIONS: [[u8; 28]; 3] = [
    [6, 5, 5, 5, 6, 5, 5, 5, 6, 5, 7, 3, 11, 10, 0, 0, 7, 7, 7, 0, 6, 6, 6, 3, 8, 8, 5, 0],
    [8, 9, 6, 12, 6, 9, 9, 9, 6, 9, 12, 6, 15, 18, 0, 0, 6, 15, 12, 0, 6, 12, 9, 6, 6, 18, 9, 0],
    [9, 9, 6, 12, 9, 9, 9, 9, 9, 9, 12, 6, 18, 18, 0, 0, 12, 12, 12, 0, 12, 9, 9, 6, 15, 12, 9, 0],
];
#[rustfmt::skip]
const SCFC_DECODE: [u8; 16] = [0, 1, 2, 3, 12, 5, 6, 7, 9, 10, 11, 13, 14, 15, 18, 19];
#[rustfmt::skip]
const MOD: [u8; 24] = [5, 5, 4, 4, 5, 5, 4, 1, 4, 3, 1, 1, 5, 6, 6, 1, 4, 4, 4, 1, 4, 3, 1, 1];
#[rustfmt::skip]
const PREAMP: [u8; 10] = [1, 1, 1, 1, 2, 2, 3, 3, 3, 2];
#[rustfmt::skip]
const EXPFRAC: [f32; 4] = [9.31322575e-10, 7.83145814e-10, 6.58544508e-10, 5.53767716e-10];
#[rustfmt::skip]
const POW43: [f32; 145] = [0.0, -1.0, -2.519842, -4.326749, -6.349604, -8.549880, -10.902724, -13.390518, -16.000000, -18.720754, -21.544347, -24.463781, -27.473142, -30.567351, -33.741992, -36.993181, 0.0, 1.0, 2.519842, 4.326749, 6.349604, 8.549880, 10.902724, 13.390518, 16.000000, 18.720754, 21.544347, 24.463781, 27.473142, 30.567351, 33.741992, 36.993181, 40.317474, 43.711787, 47.173345, 50.699631, 54.288352, 57.937408, 61.644865, 65.408941, 69.227979, 73.100443, 77.024898, 81.000000, 85.024491, 89.097188, 93.216975, 97.382800, 101.593667, 105.848633, 110.146801, 114.487321, 118.869381, 123.292209, 127.755065, 132.257246, 136.798076, 141.376907, 145.993119, 150.646117, 155.335327, 160.060199, 164.820202, 169.614826, 174.443577, 179.305980, 184.201575, 189.129918, 194.090580, 199.083145, 204.107210, 209.162385, 214.248292, 219.364564, 224.510845, 229.686789, 234.892058, 240.126328, 245.389280, 250.680604, 256.000000, 261.347174, 266.721841, 272.123723, 277.552547, 283.008049, 288.489971, 293.998060, 299.532071, 305.091761, 310.676898, 316.287249, 321.922592, 327.582707, 333.267377, 338.976394, 344.709550, 350.466646, 356.247482, 362.051866, 367.879608, 373.730522, 379.604427, 385.501143, 391.420496, 397.362314, 403.326427, 409.312672, 415.320884, 421.350905, 427.402579, 433.475750, 439.570269, 445.685987, 451.822757, 457.980436, 464.158883, 470.357960, 476.577530, 482.817459, 489.077615, 495.357868, 501.658090, 507.978156, 514.317941, 520.677324, 527.056184, 533.454404, 539.871867, 546.308458, 552.764065, 559.238575, 565.731879, 572.243870, 578.774440, 585.323483, 591.890898, 598.476581, 605.080431, 611.702349, 618.342238, 625.000000, 631.675540, 638.368763, 645.079578];
#[rustfmt::skip]
const TABS: [i16; 2164] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 785, 785, 785, 785, 784, 784, 784, 784, 513, 513, 513, 513, 513, 513, 513, 513, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, -255, 1313, 1298, 1282, 785, 785, 785, 785, 784, 784, 784, 784, 769, 769, 769, 769, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 290, 288, -255, 1313, 1298, 1282, 769, 769, 769, 769, 529, 529, 529, 529, 529, 529, 529, 529, 528, 528, 528, 528, 528, 528, 528, 528, 512, 512, 512, 512, 512, 512, 512, 512, 290, 288, -253, -318, -351, -367, 785, 785, 785, 785, 784, 784, 784, 784, 769, 769, 769, 769, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 819, 818, 547, 547, 275, 275, 275, 275, 561, 560, 515, 546, 289, 274, 288, 258, -254, -287, 1329, 1299, 1314, 1312, 1057, 1057, 1042, 1042, 1026, 1026, 784, 784, 784, 784, 529, 529, 529, 529, 529, 529, 529, 529, 769, 769, 769, 769, 768, 768, 768, 768, 563, 560, 306, 306, 291, 259, -252, -413, -477, -542, 1298, -575, 1041, 1041, 784, 784, 784, 784, 769, 769, 769, 769, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, -383, -399, 1107, 1092, 1106, 1061, 849, 849, 789, 789, 1104, 1091, 773, 773, 1076, 1075, 341, 340, 325, 309, 834, 804, 577, 577, 532, 532, 516, 516, 832, 818, 803, 816, 561, 561, 531, 531, 515, 546, 289, 289, 288, 258, -252, -429, -493, -559, 1057, 1057, 1042, 1042, 529, 529, 529, 529, 529, 529, 529, 529, 784, 784, 784, 784, 769, 769, 769, 769, 512, 512, 512, 512, 512, 512, 512, 512, -382, 1077, -415, 1106, 1061, 1104, 849, 849, 789, 789, 1091, 1076, 1029, 1075, 834, 834, 597, 581, 340, 340, 339, 324, 804, 833, 532, 532, 832, 772, 818, 803, 817, 787, 816, 771, 290, 290, 290, 290, 288, 258, -253, -349, -414, -447, -463, 1329, 1299, -479, 1314, 1312, 1057, 1057, 1042, 1042, 1026, 1026, 785, 785, 785, 785, 784, 784, 784, 784, 769, 769, 769, 769, 768, 768, 768, 768, -319, 851, 821, -335, 836, 850, 805, 849, 341, 340, 325, 336, 533, 533, 579, 579, 564, 564, 773, 832, 578, 548, 563, 516, 321, 276, 306, 291, 304, 259, -251, -572, -733, -830, -863, -879, 1041, 1041, 784, 784, 784, 784, 769, 769, 769, 769, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, -511, -527, -543, 1396, 1351, 1381, 1366, 1395, 1335, 1380, -559, 1334, 1138, 1138, 1063, 1063, 1350, 1392, 1031, 1031, 1062, 1062, 1364, 1363, 1120, 1120, 1333, 1348, 881, 881, 881, 881, 375, 374, 359, 373, 343, 358, 341, 325, 791, 791, 1123, 1122, -703, 1105, 1045, -719, 865, 865, 790, 790, 774, 774, 1104, 1029, 338, 293, 323, 308, -799, -815, 833, 788, 772, 818, 803, 816, 322, 292, 307, 320, 561, 531, 515, 546, 289, 274, 288, 258, -251, -525, -605, -685, -765, -831, -846, 1298, 1057, 1057, 1312, 1282, 785, 785, 785, 785, 784, 784, 784, 784, 769, 769, 769, 769, 512, 512, 512, 512, 512, 512, 512, 512, 1399, 1398, 1383, 1367, 1382, 1396, 1351, -511, 1381, 1366, 1139, 1139, 1079, 1079, 1124, 1124, 1364, 1349, 1363, 1333, 882, 882, 882, 882, 807, 807, 807, 807, 1094, 1094, 1136, 1136, 373, 341, 535, 535, 881, 775, 867, 822, 774, -591, 324, 338, -671, 849, 550, 550, 866, 864, 609, 609, 293, 336, 534, 534, 789, 835, 773, -751, 834, 804, 308, 307, 833, 788, 832, 772, 562, 562, 547, 547, 305, 275, 560, 515, 290, 290, -252, -397, -477, -557, -622, -653, -719, -735, -750, 1329, 1299, 1314, 1057, 1057, 1042, 1042, 1312, 1282, 1024, 1024, 785, 785, 785, 785, 784, 784, 784, 784, 769, 769, 769, 769, -383, 1127, 1141, 1111, 1126, 1140, 1095, 1110, 869, 869, 883, 883, 1079, 1109, 882, 882, 375, 374, 807, 868, 838, 881, 791, -463, 867, 822, 368, 263, 852, 837, 836, -543, 610, 610, 550, 550, 352, 336, 534, 534, 865, 774, 851, 821, 850, 805, 593, 533, 579, 564, 773, 832, 578, 578, 548, 548, 577, 577, 307, 276, 306, 291, 516, 560, 259, 259, -250, -2107, -2507, -2764, -2909, -2974, -3007, -3023, 1041, 1041, 1040, 1040, 769, 769, 769, 769, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, -767, -1052, -1213, -1277, -1358, -1405, -1469, -1535, -1550, -1582, -1614, -1647, -1662, -1694, -1726, -1759, -1774, -1807, -1822, -1854, -1886, 1565, -1919, -1935, -1951, -1967, 1731, 1730, 1580, 1717, -1983, 1729, 1564, -1999, 1548, -2015, -2031, 1715, 1595, -2047, 1714, -2063, 1610, -2079, 1609, -2095, 1323, 1323, 1457, 1457, 1307, 1307, 1712, 1547, 1641, 1700, 1699, 1594, 1685, 1625, 1442, 1442, 1322, 1322, -780, -973, -910, 1279, 1278, 1277, 1262, 1276, 1261, 1275, 1215, 1260, 1229, -959, 974, 974, 989, 989, -943, 735, 478, 478, 495, 463, 506, 414, -1039, 1003, 958, 1017, 927, 942, 987, 957, 431, 476, 1272, 1167, 1228, -1183, 1256, -1199, 895, 895, 941, 941, 1242, 1227, 1212, 1135, 1014, 1014, 490, 489, 503, 487, 910, 1013, 985, 925, 863, 894, 970, 955, 1012, 847, -1343, 831, 755, 755, 984, 909, 428, 366, 754, 559, -1391, 752, 486, 457, 924, 997, 698, 698, 983, 893, 740, 740, 908, 877, 739, 739, 667, 667, 953, 938, 497, 287, 271, 271, 683, 606, 590, 712, 726, 574, 302, 302, 738, 736, 481, 286, 526, 725, 605, 711, 636, 724, 696, 651, 589, 681, 666, 710, 364, 467, 573, 695, 466, 466, 301, 465, 379, 379, 709, 604, 665, 679, 316, 316, 634, 633, 436, 436, 464, 269, 424, 394, 452, 332, 438, 363, 347, 408, 393, 448, 331, 422, 362, 407, 392, 421, 346, 406, 391, 376, 375, 359, 1441, 1306, -2367, 1290, -2383, 1337, -2399, -2415, 1426, 1321, -2431, 1411, 1336, -2447, -2463, -2479, 1169, 1169, 1049, 1049, 1424, 1289, 1412, 1352, 1319, -2495, 1154, 1154, 1064, 1064, 1153, 1153, 416, 390, 360, 404, 403, 389, 344, 374, 373, 343, 358, 372, 327, 357, 342, 311, 356, 326, 1395, 1394, 1137, 1137, 1047, 1047, 1365, 1392, 1287, 1379, 1334, 1364, 1349, 1378, 1318, 1363, 792, 792, 792, 792, 1152, 1152, 1032, 1032, 1121, 1121, 1046, 1046, 1120, 1120, 1030, 1030, -2895, 1106, 1061, 1104, 849, 849, 789, 789, 1091, 1076, 1029, 1090, 1060, 1075, 833, 833, 309, 324, 532, 532, 832, 772, 818, 803, 561, 561, 531, 560, 515, 546, 289, 274, 288, 258, -250, -1179, -1579, -1836, -1996, -2124, -2253, -2333, -2413, -2477, -2542, -2574, -2607, -2622, -2655, 1314, 1313, 1298, 1312, 1282, 785, 785, 785, 785, 1040, 1040, 1025, 1025, 768, 768, 768, 768, -766, -798, -830, -862, -895, -911, -927, -943, -959, -975, -991, -1007, -1023, -1039, -1055, -1070, 1724, 1647, -1103, -1119, 1631, 1767, 1662, 1738, 1708, 1723, -1135, 1780, 1615, 1779, 1599, 1677, 1646, 1778, 1583, -1151, 1777, 1567, 1737, 1692, 1765, 1722, 1707, 1630, 1751, 1661, 1764, 1614, 1736, 1676, 1763, 1750, 1645, 1598, 1721, 1691, 1762, 1706, 1582, 1761, 1566, -1167, 1749, 1629, 767, 766, 751, 765, 494, 494, 735, 764, 719, 749, 734, 763, 447, 447, 748, 718, 477, 506, 431, 491, 446, 476, 461, 505, 415, 430, 475, 445, 504, 399, 460, 489, 414, 503, 383, 474, 429, 459, 502, 502, 746, 752, 488, 398, 501, 473, 413, 472, 486, 271, 480, 270, -1439, -1455, 1357, -1471, -1487, -1503, 1341, 1325, -1519, 1489, 1463, 1403, 1309, -1535, 1372, 1448, 1418, 1476, 1356, 1462, 1387, -1551, 1475, 1340, 1447, 1402, 1386, -1567, 1068, 1068, 1474, 1461, 455, 380, 468, 440, 395, 425, 410, 454, 364, 467, 466, 464, 453, 269, 409, 448, 268, 432, 1371, 1473, 1432, 1417, 1308, 1460, 1355, 1446, 1459, 1431, 1083, 1083, 1401, 1416, 1458, 1445, 1067, 1067, 1370, 1457, 1051, 1051, 1291, 1430, 1385, 1444, 1354, 1415, 1400, 1443, 1082, 1082, 1173, 1113, 1186, 1066, 1185, 1050, -1967, 1158, 1128, 1172, 1097, 1171, 1081, -1983, 1157, 1112, 416, 266, 375, 400, 1170, 1142, 1127, 1065, 793, 793, 1169, 1033, 1156, 1096, 1141, 1111, 1155, 1080, 1126, 1140, 898, 898, 808, 808, 897, 897, 792, 792, 1095, 1152, 1032, 1125, 1110, 1139, 1079, 1124, 882, 807, 838, 881, 853, 791, -2319, 867, 368, 263, 822, 852, 837, 866, 806, 865, -2399, 851, 352, 262, 534, 534, 821, 836, 594, 594, 549, 549, 593, 593, 533, 533, 848, 773, 579, 579, 564, 578, 548, 563, 276, 276, 577, 576, 306, 291, 516, 560, 305, 305, 275, 259, -251, -892, -2058, -2620, -2828, -2957, -3023, -3039, 1041, 1041, 1040, 1040, 769, 769, 769, 769, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, 256, -511, -527, -543, -559, 1530, -575, -591, 1528, 1527, 1407, 1526, 1391, 1023, 1023, 1023, 1023, 1525, 1375, 1268, 1268, 1103, 1103, 1087, 1087, 1039, 1039, 1523, -604, 815, 815, 815, 815, 510, 495, 509, 479, 508, 463, 507, 447, 431, 505, 415, 399, -734, -782, 1262, -815, 1259, 1244, -831, 1258, 1228, -847, -863, 1196, -879, 1253, 987, 987, 748, -767, 493, 493, 462, 477, 414, 414, 686, 669, 478, 446, 461, 445, 474, 429, 487, 458, 412, 471, 1266, 1264, 1009, 1009, 799, 799, -1019, -1276, -1452, -1581, -1677, -1757, -1821, -1886, -1933, -1997, 1257, 1257, 1483, 1468, 1512, 1422, 1497, 1406, 1467, 1496, 1421, 1510, 1134, 1134, 1225, 1225, 1466, 1451, 1374, 1405, 1252, 1252, 1358, 1480, 1164, 1164, 1251, 1251, 1238, 1238, 1389, 1465, -1407, 1054, 1101, -1423, 1207, -1439, 830, 830, 1248, 1038, 1237, 1117, 1223, 1148, 1236, 1208, 411, 426, 395, 410, 379, 269, 1193, 1222, 1132, 1235, 1221, 1116, 976, 976, 1192, 1162, 1177, 1220, 1131, 1191, 963, 963, -1647, 961, 780, -1663, 558, 558, 994, 993, 437, 408, 393, 407, 829, 978, 813, 797, 947, -1743, 721, 721, 377, 392, 844, 950, 828, 890, 706, 706, 812, 859, 796, 960, 948, 843, 934, 874, 571, 571, -1919, 690, 555, 689, 421, 346, 539, 539, 944, 779, 918, 873, 932, 842, 903, 888, 570, 570, 931, 917, 674, 674, -2575, 1562, -2591, 1609, -2607, 1654, 1322, 1322, 1441, 1441, 1696, 1546, 1683, 1593, 1669, 1624, 1426, 1426, 1321, 1321, 1639, 1680, 1425, 1425, 1305, 1305, 1545, 1668, 1608, 1623, 1667, 1592, 1638, 1666, 1320, 1320, 1652, 1607, 1409, 1409, 1304, 1304, 1288, 1288, 1664, 1637, 1395, 1395, 1335, 1335, 1622, 1636, 1394, 1394, 1319, 1319, 1606, 1621, 1392, 1392, 1137, 1137, 1137, 1137, 345, 390, 360, 375, 404, 373, 1047, -2751, -2767, -2783, 1062, 1121, 1046, -2799, 1077, -2815, 1106, 1061, 789, 789, 1105, 1104, 263, 355, 310, 340, 325, 354, 352, 262, 339, 324, 1091, 1076, 1029, 1090, 1060, 1075, 833, 833, 788, 788, 1088, 1028, 818, 818, 803, 803, 561, 561, 531, 531, 816, 771, 546, 546, 289, 274, 288, 258, -253, -317, -381, -446, -478, -509, 1279, 1279, -811, -1179, -1451, -1756, -1900, -2028, -2189, -2253, -2333, -2414, -2445, -2511, -2526, 1313, 1298, -2559, 1041, 1041, 1040, 1040, 1025, 1025, 1024, 1024, 1022, 1007, 1021, 991, 1020, 975, 1019, 959, 687, 687, 1018, 1017, 671, 671, 655, 655, 1016, 1015, 639, 639, 758, 758, 623, 623, 757, 607, 756, 591, 755, 575, 754, 559, 543, 543, 1009, 783, -575, -621, -685, -749, 496, -590, 750, 749, 734, 748, 974, 989, 1003, 958, 988, 973, 1002, 942, 987, 957, 972, 1001, 926, 986, 941, 971, 956, 1000, 910, 985, 925, 999, 894, 970, -1071, -1087, -1102, 1390, -1135, 1436, 1509, 1451, 1374, -1151, 1405, 1358, 1480, 1420, -1167, 1507, 1494, 1389, 1342, 1465, 1435, 1450, 1326, 1505, 1310, 1493, 1373, 1479, 1404, 1492, 1464, 1419, 428, 443, 472, 397, 736, 526, 464, 464, 486, 457, 442, 471, 484, 482, 1357, 1449, 1434, 1478, 1388, 1491, 1341, 1490, 1325, 1489, 1463, 1403, 1309, 1477, 1372, 1448, 1418, 1433, 1476, 1356, 1462, 1387, -1439, 1475, 1340, 1447, 1402, 1474, 1324, 1461, 1371, 1473, 269, 448, 1432, 1417, 1308, 1460, -1711, 1459, -1727, 1441, 1099, 1099, 1446, 1386, 1431, 1401, -1743, 1289, 1083, 1083, 1160, 1160, 1458, 1445, 1067, 1067, 1370, 1457, 1307, 1430, 1129, 1129, 1098, 1098, 268, 432, 267, 416, 266, 400, -1887, 1144, 1187, 1082, 1173, 1113, 1186, 1066, 1050, 1158, 1128, 1143, 1172, 1097, 1171, 1081, 420, 391, 1157, 1112, 1170, 1142, 1127, 1065, 1169, 1049, 1156, 1096, 1141, 1111, 1155, 1080, 1126, 1154, 1064, 1153, 1140, 1095, 1048, -2159, 1125, 1110, 1137, -2175, 823, 823, 1139, 1138, 807, 807, 384, 264, 368, 263, 868, 838, 853, 791, 867, 822, 852, 837, 866, 806, 865, 790, -2319, 851, 821, 836, 352, 262, 850, 805, 849, -2399, 533, 533, 835, 820, 336, 261, 578, 548, 563, 577, 532, 532, 832, 772, 562, 562, 547, 547, 305, 275, 560, 515, 290, 290, 288, 258];
#[rustfmt::skip]
const TAB32: [u8; 28] = [130, 162, 193, 209, 44, 28, 76, 140, 9, 9, 9, 9, 9, 9, 9, 9, 190, 254, 222, 238, 126, 94, 157, 157, 109, 61, 173, 205];
#[rustfmt::skip]
const TAB33: [u8; 16] = [252, 236, 220, 204, 188, 172, 156, 140, 124, 108, 92, 76, 60, 44, 28, 12];
#[rustfmt::skip]
const TABINDEX: [i16; 32] = [0, 32, 64, 98, 0, 132, 180, 218, 292, 364, 426, 538, 648, 746, 0, 1126, 1460, 1460, 1460, 1460, 1460, 1460, 1460, 1460, 1842, 1842, 1842, 1842, 1842, 1842, 1842, 1842];
#[rustfmt::skip]
const LINBITS: [u8; 32] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 6, 8, 10, 13, 4, 5, 6, 7, 8, 9, 11, 13];
#[rustfmt::skip]
const PAN: [f32; 14] = [0.0, 1.0, 0.21132487, 0.78867513, 0.36602540, 0.63397460, 0.5, 0.5, 0.63397460, 0.36602540, 0.78867513, 0.21132487, 1.0, 0.0];
#[rustfmt::skip]
const AA: [[f32; 8]; 2] = [
    [0.85749293, 0.88174200, 0.94962865, 0.98331459, 0.99551782, 0.99916056, 0.99989920, 0.99999316],
    [0.51449576, 0.47173197, 0.31337745, 0.18191320, 0.09457419, 0.04096558, 0.01419856, 0.00369997],
];
#[rustfmt::skip]
const TWID9: [f32; 18] = [0.73727734, 0.79335334, 0.84339145, 0.88701083, 0.92387953, 0.95371695, 0.97629601, 0.99144486, 0.99904822, 0.67559021, 0.60876143, 0.53729961, 0.46174861, 0.38268343, 0.30070580, 0.21643961, 0.13052619, 0.04361938];
#[rustfmt::skip]
const TWID3: [f32; 6] = [0.79335334, 0.92387953, 0.99144486, 0.60876143, 0.38268343, 0.13052619];
#[rustfmt::skip]
const MDCT_WINDOW: [[f32; 18]; 2] = [
    [0.99904822, 0.99144486, 0.97629601, 0.95371695, 0.92387953, 0.88701083, 0.84339145, 0.79335334, 0.73727734, 0.04361938, 0.13052619, 0.21643961, 0.30070580, 0.38268343, 0.46174861, 0.53729961, 0.60876143, 0.67559021],
    [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.99144486, 0.92387953, 0.79335334, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.13052619, 0.38268343, 0.60876143],
];
#[rustfmt::skip]
const SEC: [f32; 24] = [10.19000816, 0.50060302, 0.50241929, 3.40760851, 0.50547093, 0.52249861, 2.05778098, 0.51544732, 0.56694406, 1.48416460, 0.53104258, 0.64682180, 1.16943991, 0.55310392, 0.78815460, 0.97256821, 0.58293498, 1.06067765, 0.83934963, 0.62250412, 1.72244716, 0.74453628, 0.67480832, 5.10114861];
#[rustfmt::skip]
const WIN: [f32; 240] = [-1.0, 26.0, -31.0, 208.0, 218.0, 401.0, -519.0, 2063.0, 2000.0, 4788.0, -5517.0, 7134.0, 5959.0, 35640.0, -39336.0, 74992.0, -1.0, 24.0, -35.0, 202.0, 222.0, 347.0, -581.0, 2080.0, 1952.0, 4425.0, -5879.0, 7640.0, 5288.0, 33791.0, -41176.0, 74856.0, -1.0, 21.0, -38.0, 196.0, 225.0, 294.0, -645.0, 2087.0, 1893.0, 4063.0, -6237.0, 8092.0, 4561.0, 31947.0, -43006.0, 74630.0, -1.0, 19.0, -41.0, 190.0, 227.0, 244.0, -711.0, 2085.0, 1822.0, 3705.0, -6589.0, 8492.0, 3776.0, 30112.0, -44821.0, 74313.0, -1.0, 17.0, -45.0, 183.0, 228.0, 197.0, -779.0, 2075.0, 1739.0, 3351.0, -6935.0, 8840.0, 2935.0, 28289.0, -46617.0, 73908.0, -1.0, 16.0, -49.0, 176.0, 228.0, 153.0, -848.0, 2057.0, 1644.0, 3004.0, -7271.0, 9139.0, 2037.0, 26482.0, -48390.0, 73415.0, -2.0, 14.0, -53.0, 169.0, 227.0, 111.0, -919.0, 2032.0, 1535.0, 2663.0, -7597.0, 9389.0, 1082.0, 24694.0, -50137.0, 72835.0, -2.0, 13.0, -58.0, 161.0, 224.0, 72.0, -991.0, 2001.0, 1414.0, 2330.0, -7910.0, 9592.0, 70.0, 22929.0, -51853.0, 72169.0, -2.0, 11.0, -63.0, 154.0, 221.0, 36.0, -1064.0, 1962.0, 1280.0, 2006.0, -8209.0, 9750.0, -998.0, 21189.0, -53534.0, 71420.0, -2.0, 10.0, -68.0, 147.0, 215.0, 2.0, -1137.0, 1919.0, 1131.0, 1692.0, -8491.0, 9863.0, -2122.0, 19478.0, -55178.0, 70590.0, -3.0, 9.0, -73.0, 139.0, 208.0, -29.0, -1210.0, 1870.0, 970.0, 1388.0, -8755.0, 9935.0, -3300.0, 17799.0, -56778.0, 69679.0, -3.0, 8.0, -79.0, 132.0, 200.0, -57.0, -1283.0, 1817.0, 794.0, 1095.0, -8998.0, 9966.0, -4533.0, 16155.0, -58333.0, 68692.0, -4.0, 7.0, -85.0, 125.0, 189.0, -83.0, -1356.0, 1759.0, 605.0, 814.0, -9219.0, 9959.0, -5818.0, 14548.0, -59838.0, 67629.0, -4.0, 7.0, -91.0, 117.0, 177.0, -106.0, -1428.0, 1698.0, 402.0, 545.0, -9416.0, 9916.0, -7154.0, 12980.0, -61289.0, 66494.0, -5.0, 6.0, -97.0, 111.0, 163.0, -127.0, -1498.0, 1634.0, 185.0, 288.0, -9585.0, 9838.0, -8540.0, 11455.0, -62684.0, 65290.0];
#[rustfmt::skip]
const HALFRATE: [[[u8; 15]; 3]; 2] = [
    [[0, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80], [0, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80], [0, 16, 24, 28, 32, 40, 48, 56, 64, 72, 80, 88, 96, 112, 128]],
    [[0, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160], [0, 16, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192], [0, 16, 32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224]],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        let mut v = b"ID3\x03\x00\x00\x00\x00\x02\x01".to_vec();
        assert_eq!(id3v2_size(&v), 256 + 1 + 10);
        v[6] = 0x80; // not a size: no tag
        assert_eq!(id3v2_size(&v), 0);
        let mut b = vec![0u8; 300];
        b[300 - 128..300 - 125].copy_from_slice(b"TAG");
        assert_eq!(trailing_tags(&b), 128);
        assert_eq!(trailing_tags(b"TAG"), 0);
    }

    #[test]
    fn nothing_decodes_from_nothing() {
        assert!(decode(&[]).is_none());
        assert!(decode(&[0xFF, 0xFB]).is_none());
        assert!(decode(b"ID3\x03\x00\x00\x7f\x7f\x7f\x7f").is_none());
        assert!(decode(&[0u8; 5000]).is_none());
    }

    /// Frames that start like MPEG audio but hold noise end without a panic, whatever
    /// their headers say.
    #[test]
    fn noise_after_frame_headers() {
        let mut x = 0x9E3779B97F4A7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..300 {
            let mut b = Vec::new();
            let header = [0xFF, 0xE0 | (next() as u8 & 31), next() as u8, next() as u8];
            for _ in 0..(next() % 40) {
                b.extend_from_slice(&header);
                for _ in 0..(next() % 1500) {
                    b.push(next() as u8);
                }
            }
            if let Some(d) = decode(&b) {
                assert!(d.channels == 1 || d.channels == 2);
                assert_eq!(d.samples.len() % d.channels as usize, 0);
            }
        }
    }
}
