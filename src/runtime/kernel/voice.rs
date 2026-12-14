// Voice chat: XAM's side of the title's voice engine.
//
// The multiplayer links the Xbox voice engine (XHV) into itself: it encodes, decodes,
// detects speech, sends 10-byte voice packets on the game's own socket, which the online
// service carries as it carries the rest, and plays remote voices in its own XAudio mix,
// which the runtime already renders. What it asks of XAM is the headset alone, through
// four calls, all but Create and Close from its voice thread every 10 ms:
//
// - XamVoiceCreate(user, 15, &handle) when a local player joins a voice session.
// - XamVoiceSubmitPacket(handle, direction, packet) hands XAM a packet: direction 1 a
//   buffer for 20 ms of the microphone, direction 0 a frame for the headset's earpiece.
//   XAM marks it pending (+0 = 0x103) and completes it later by writing +0, which the
//   title reads on the same thread, after its XamVoiceHeadsetPresent call of the tick.
// - XamVoiceHeadsetPresent(handle), the tick: the microphone's packets are completed
//   here, so that no host thread writes a packet the title is reading.
// - XamVoiceClose(handle): the title may free the packets right after; none is touched
//   again.
//
// A capture packet's buffer holds one 16 kHz 16-bit frame and goes back as +12 bytes of
// the title's own 4-bit ADPCM, 2 x (+12) samples, which the title decodes in place. The
// samples are encoded here with the title's codec (T_XHV_Codec, mode 0) from the state it
// starts its own from, so both ends are the same code; the decoder gives back four times
// what the encoder takes, so a sample goes in shifted right by two. The headset's
// earpiece is not used: the profile's voice output defaults to the speakers (profile.rs),
// where remote voices are in the game's mix, so its frames are completed unplayed.
//
// MW2_VOICE says what the microphone does: off (the default) opens none, and the title is
// given silence at a microphone's pace; open is the console's open microphone, which the
// title's speech detection turns into talk; push gives the title silence except while T
// is held in the game's window. The microphone is the first player's. The research
// behind this is diagnosis/online/voice.md.

// The campaign's table names no codec: its XamVoiceCreate fails, and the rest is unused.
#![cfg_attr(not(all(T_XHV_Codec, T_DATA_XhvCodecStart)), allow(dead_code, unused_imports))]

use super::memory::allocate_guest;
use super::misc::ERROR_SUCCESS;
use crate::env;
use crate::guest::{Memory, PPCContext, Register, kernel_import};
use crate::log::{log_info, log_warn};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

const STATUS_PENDING: u32 = 0x103;
const E_FAIL: u32 = 0x8000_4005;
const E_HANDLE: u32 = 0x8007_0006;

// A packet: status, buffer, payload bytes, and for a capture the device's word, which the
// title's speech detection reads (a value it raises its threshold for is not written).
const STATUS: u32 = 0;
const BUFFER: u32 = 8;
const SIZE: u32 = 12;
const DEVICE: u32 = 16;
const CAPTURE: u32 = 1;

const RATE: u64 = 16_000;
// A capture frame is 20 ms, 320 samples; anything past this is not a frame the title made.
const LARGEST_FRAME: usize = 2048;
// The microphone's backlog is cut to this, so a stall does not leave the voice late.
const MOST_BEHIND: usize = (RATE / 5) as usize;
// The codec's state: 54 bytes, given room.
const STATE_SIZE: u32 = 64;
const HANDLES: u32 = 0x7C00_0000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Open,
    Push,
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match env::text(c"MW2_VOICE").map(|text| text.to_bytes()) {
        None | Some(b"" | b"off") => Mode::Off,
        Some(b"open") => Mode::Open,
        Some(b"push") => Mode::Push,
        Some(_) => {
            log_warn!("voice: MW2_VOICE is none of off, open, push; the microphone stays off");
            Mode::Off
        }
    })
}

enum Source {
    /// silence, at a microphone's pace
    Silence,
    Microphone(sdl::Recording),
    /// MW2_VOICE_FILE's samples, looped, at a microphone's pace
    #[cfg(feature = "diagnostics")]
    File(Vec<i16>, usize),
}

struct Voice {
    /// the encoder's state, in guest memory
    state: u32,
    /// capture packets given and not yet completed, oldest first
    capture: VecDeque<u32>,
    source: Source,
    /// a paced source's samples handed out since `since`
    since: Instant,
    paced: u64,
}

struct Voices {
    by_handle: BTreeMap<u32, Voice>,
    made: u32,
}

static VOICES: Mutex<Voices> = Mutex::new(Voices { by_handle: BTreeMap::new(), made: 0 });

fn voices() -> MutexGuard<'static, Voices> {
    VOICES.lock().unwrap_or_else(PoisonError::into_inner)
}

// Whether `user` records: the first player, when MW2_VOICE asks for it.
fn records(user: u32) -> bool {
    mode() != Mode::Off && user == 0
}

// The first player's microphone taken from a voice of theirs not yet closed, if any.
fn taken_source(voices: &mut Voices) -> Option<Source> {
    let voice = voices.by_handle.values_mut().find(|voice| !matches!(voice.source, Source::Silence))?;
    Some(std::mem::replace(&mut voice.source, Source::Silence))
}

// The first player's microphone, opened. SDL's calls may wait on the system's audio
// service, so the voices' lock is not held across them: the voice thread's tick would
// wait as long.
fn opened_source() -> Source {
    #[cfg(feature = "diagnostics")]
    if let Some(path) = env::text(c"MW2_VOICE_FILE") {
        // Raw 16 kHz mono 16-bit little-endian samples.
        match std::fs::read(path.to_string_lossy().as_ref()) {
            Ok(bytes) if bytes.len() >= 2 => {
                log_info!("voice: MW2_VOICE_FILE stands in for the microphone");
                let samples = bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
                return Source::File(samples, 0);
            }
            _ => log_warn!("voice: MW2_VOICE_FILE cannot be read"),
        }
    }
    // MW2_VOICE_DEVICE: a recording device by its name, as the launcher's MICROPHONE
    // writes it; the default one when unset or when none has that name now.
    let named = env::text(c"MW2_VOICE_DEVICE").filter(|name| !name.is_empty());
    match sdl::Recording::open(RATE as i32, named) {
        Ok((recording, found)) => {
            match (named, found) {
                (Some(name), true) => log_info!("voice: microphone %s", name),
                (Some(name), false) => log_warn!("voice: no microphone named %s, the default one instead", name),
                _ => {}
            }
            if mode() == Mode::Push {
                log_info!("voice: microphone open; the player talks while T is held");
            } else {
                log_info!("voice: microphone open");
            }
            Source::Microphone(recording)
        }
        Err(error) => {
            log_warn!("voice: no microphone (%s)", error.as_c_str());
            Source::Silence
        }
    }
}

// (userIndex, packets, handleOut) -> HRESULT
kernel_import!(XamVoiceCreate, |ctx, memory| {
    let out = ctx.r5.as_u32();
    let handle = create(memory, ctx.r3.as_u32());
    if out != 0 {
        memory.store_u32(out, handle.unwrap_or(0));
    }
    ctx.r3.u64 = u64::from(if handle.is_some() { ERROR_SUCCESS } else { E_FAIL });
});

#[cfg(all(T_XHV_Codec, T_DATA_XhvCodecStart))]
fn create(memory: Memory, user: u32) -> Option<u32> {
    let state = allocate_guest(STATE_SIZE, 16);
    if state == 0 {
        return None;
    }
    memory.store_bytes(state, &memory.bytes(crate::title::T_DATA_XhvCodecStart, 54));
    let taken = if records(user) { taken_source(&mut voices()) } else { None };
    let source = match taken {
        Some(source) => source,
        None if records(user) => opened_source(),
        None => Source::Silence,
    };
    let mut voices = voices();
    voices.made = voices.made.wrapping_add(1);
    let handle = HANDLES | (voices.made & 0xFFFF);
    let voice = Voice { state, capture: VecDeque::new(), source, since: Instant::now(), paced: 0 };
    voices.by_handle.insert(handle, voice);
    Some(handle)
}

// The campaign has a voice engine and no voice session: no codec is named for it.
#[cfg(not(all(T_XHV_Codec, T_DATA_XhvCodecStart)))]
fn create(_memory: Memory, _user: u32) -> Option<u32> {
    None
}

// (handle)
kernel_import!(XamVoiceClose, |ctx, _memory| {
    // Taken out under the lock and dropped past it: closing a microphone calls SDL.
    let closed = voices().by_handle.remove(&ctx.r3.as_u32());
    if let Some(voice) = closed {
        super::free_guest(voice.state);
    }
    ctx.r3.u64 = u64::from(ERROR_SUCCESS);
});

// (handle, direction, packet) -> HRESULT
kernel_import!(XamVoiceSubmitPacket, |ctx, memory| {
    let (handle, direction, packet) = (ctx.r3.as_u32(), ctx.r4.as_u32(), ctx.r5.as_u32());
    let mut voices = voices();
    let Some(voice) = voices.by_handle.get_mut(&handle) else {
        ctx.r3.u64 = u64::from(E_HANDLE);
        return;
    };
    if direction == CAPTURE {
        memory.store_u32(packet + STATUS, STATUS_PENDING);
        voice.capture.push_back(packet);
    } else {
        // The earpiece's frame: played, as far as the title can tell.
        memory.store_u32(packet + STATUS, ERROR_SUCCESS);
    }
    ctx.r3.u64 = u64::from(ERROR_SUCCESS);
});

// (handle) -> BOOL. The voice thread's tick.
kernel_import!(XamVoiceHeadsetPresent, |ctx, memory| {
    let mut voices = voices();
    let present = match voices.by_handle.get_mut(&ctx.r3.as_u32()) {
        Some(voice) => {
            complete_capture(ctx, memory, voice);
            // A headset while anything records, MW2_VOICE_FILE's stand-in too.
            !matches!(voice.source, Source::Silence)
        }
        None => false,
    };
    ctx.r3.u64 = u64::from(present);
});

// Completes the capture packets there are samples for.
fn complete_capture(ctx: &PPCContext, memory: Memory, voice: &mut Voice) {
    if let Source::Microphone(recording) = &voice.source {
        let behind = recording.available();
        if behind > MOST_BEHIND {
            recording.skip(behind - MOST_BEHIND / 2);
        }
    }
    let mut pcm = Vec::new();
    while let Some(&packet) = voice.capture.front() {
        let samples = 2 * memory.u32_at(packet + SIZE) as usize;
        if samples > LARGEST_FRAME {
            memory.store_u32(packet + STATUS, E_FAIL);
            voice.capture.pop_front();
            continue;
        }
        pcm.clear();
        pcm.resize(samples, 0i16);
        if !take(voice, &mut pcm) {
            break;
        }
        if mode() == Mode::Push && !super::input::talk_key_held() {
            pcm.fill(0);
        }
        let buffer = memory.u32_at(packet + BUFFER);
        let shifted: Vec<u8> = pcm.iter().flat_map(|sample| (sample >> 2).to_be_bytes()).collect();
        memory.store_bytes(buffer, &shifted);
        encode(ctx, memory, buffer, samples as u32, voice.state);
        memory.store_u32(packet + DEVICE, 0);
        memory.store_u32(packet + STATUS, ERROR_SUCCESS);
        voice.capture.pop_front();
    }
}

// The next `pcm.len()` samples of the voice's source, or false while it has not that many.
fn take(voice: &mut Voice, pcm: &mut [i16]) -> bool {
    if let Source::Microphone(recording) = &voice.source {
        if recording.available() < pcm.len() {
            return false;
        }
        recording.read(pcm);
        return true;
    }
    let wanted = pcm.len() as u64;
    let due = (voice.since.elapsed().as_secs_f64() * RATE as f64) as u64;
    // After a stall, the pace starts over rather than catching up in a burst.
    if due > voice.paced + RATE / 5 {
        voice.paced = due.saturating_sub(wanted);
    }
    if due < voice.paced + wanted {
        return false;
    }
    voice.paced += wanted;
    #[cfg(feature = "diagnostics")]
    if let Source::File(samples, at) = &mut voice.source {
        for sample in pcm.iter_mut() {
            *sample = samples[*at];
            *at = (*at + 1) % samples.len();
        }
    }
    true
}

// The title's encoder, in place: 16-bit big-endian samples in, 4-bit codes out. It is
// called with the voices' lock held, which a guest call may not be (src/hooks/mod.rs) for
// fear of a longjmp past the guard; the codec calls nothing but the register-save helper
// and makes no indirect call, so none can come from it. The lock keeps XamVoiceClose from
// freeing the state or letting the title free the packet while it runs.
#[cfg(T_XHV_Codec)]
fn encode(ctx: &PPCContext, memory: Memory, buffer: u32, samples: u32, state: u32) {
    let codec = crate::title::T_XHV_Codec;
    super::run_guest_with(ctx, &[0, buffer, buffer, samples, state], |ctx| codec.call(ctx, memory));
}

#[cfg(not(T_XHV_Codec))]
fn encode(_ctx: &PPCContext, _memory: Memory, _buffer: u32, _samples: u32, _state: u32) {}

// The microphone, through SDL's recording stream, which converts whatever the device
// gives to 16-bit mono at the asked rate.
#[allow(unsafe_code)]
mod sdl {
    use sdl3_sys::everything as sdl;
    use std::ffi::{CStr, CString, c_int};

    pub struct Recording(*mut sdl::SDL_AudioStream);
    // SDL's stream calls may come from any thread.
    unsafe impl Send for Recording {}

    fn error() -> CString {
        let text = sdl::SDL_GetError();
        if text.is_null() { CString::default() } else { unsafe { CStr::from_ptr(text) }.to_owned() }
    }

    impl Recording {
        /// The recording device named `name`, or the default one: with whether the named
        /// one was found.
        pub fn open(rate: i32, name: Option<&CStr>) -> Result<(Self, bool), CString> {
            if !unsafe { sdl::SDL_InitSubSystem(sdl::SDL_INIT_AUDIO) } {
                return Err(error());
            }
            let device = name.and_then(named_device);
            let spec = sdl::SDL_AudioSpec { format: sdl::SDL_AUDIO_S16, channels: 1, freq: rate as c_int };
            let stream = unsafe {
                sdl::SDL_OpenAudioDeviceStream(
                    device.unwrap_or(sdl::SDL_AUDIO_DEVICE_DEFAULT_RECORDING),
                    &spec,
                    None,
                    std::ptr::null_mut(),
                )
            };
            if stream.is_null() {
                let error = error();
                unsafe { sdl::SDL_QuitSubSystem(sdl::SDL_INIT_AUDIO) };
                return Err(error);
            }
            unsafe { sdl::SDL_ResumeAudioStreamDevice(stream) };
            Ok((Self(stream), device.is_some()))
        }

        /// Samples recorded and not yet read.
        pub fn available(&self) -> usize {
            usize::try_from(unsafe { sdl::SDL_GetAudioStreamAvailable(self.0) }).unwrap_or(0) / 2
        }

        pub fn read(&self, out: &mut [i16]) {
            let bytes = std::mem::size_of_val(out) as c_int;
            let read = unsafe { sdl::SDL_GetAudioStreamData(self.0, out.as_mut_ptr().cast(), bytes) };
            let read = (usize::try_from(read).unwrap_or(0) / 2).min(out.len());
            out[read..].fill(0);
        }

        pub fn skip(&self, samples: usize) {
            let mut scratch = vec![0i16; samples];
            self.read(&mut scratch);
        }
    }

    // The recording device SDL lists by that name now.
    fn named_device(name: &CStr) -> Option<sdl::SDL_AudioDeviceID> {
        let mut count: c_int = 0;
        let ids = unsafe { sdl::SDL_GetAudioRecordingDevices(&mut count) };
        if ids.is_null() {
            return None;
        }
        let ids_slice = unsafe { std::slice::from_raw_parts(ids, usize::try_from(count).unwrap_or(0)) };
        let found = ids_slice.iter().copied().find(|&id| {
            let each = unsafe { sdl::SDL_GetAudioDeviceName(id) };
            !each.is_null() && unsafe { CStr::from_ptr(each) } == name
        });
        unsafe { sdl::SDL_free(ids.cast()) };
        found
    }

    impl Drop for Recording {
        fn drop(&mut self) {
            unsafe {
                sdl::SDL_DestroyAudioStream(self.0);
                sdl::SDL_QuitSubSystem(sdl::SDL_INIT_AUDIO);
            }
        }
    }
}
