// The MICROPHONE entry's side of voice chat: the recording devices SDL lists, by name,
// which is what MW2_VOICE_DEVICE keeps (SDL numbers them anew every run), and a meter
// of the chosen one's level, open only while the entry is chosen. The game opens the
// device of that name itself (src/runtime/kernel/voice.rs).
#![allow(unsafe_code)]

use sdl3_sys::everything as sdl;
use std::ffi::{CStr, c_int};
use std::time::Instant;

// What the meter records at: enough for a level.
const RATE: c_int = 16000;
// The quietest level the bar shows, in decibels below full scale; and how fast it falls
// back, in decibels a second, as a sound meter's does.
const FLOOR_DB: f32 = 60.0;
const FALL_DB: f32 = 30.0;

/// The names of the recording devices SDL lists now, sorted; empty without SDL's audio.
pub fn names() -> Vec<Vec<u8>> {
    let mut names = Vec::new();
    // SAFETY: SDL's calls; its list freed, the names copied.
    unsafe {
        if !sdl::SDL_InitSubSystem(sdl::SDL_INIT_AUDIO) {
            return names;
        }
        let mut count: c_int = 0;
        let ids = sdl::SDL_GetAudioRecordingDevices(&mut count);
        if !ids.is_null() {
            for &id in std::slice::from_raw_parts(ids, usize::try_from(count).unwrap_or(0)) {
                let name = sdl::SDL_GetAudioDeviceName(id);
                if !name.is_null() {
                    names.push(CStr::from_ptr(name).to_bytes().to_vec());
                }
            }
            sdl::SDL_free(ids.cast());
        }
        sdl::SDL_QuitSubSystem(sdl::SDL_INIT_AUDIO);
    }
    // SDL's order changes from one call to the next: by name, so that choosing goes round
    // them the same way every time.
    names.sort();
    names.dedup();
    names
}

/// A recording device opened for its level.
pub struct Meter {
    stream: *mut sdl::SDL_AudioStream,
    level: f32,
    since: Instant,
}

impl Meter {
    /// The device named `name`, or the default one; Err with SDL's reason when none opens.
    pub fn open(name: Option<&[u8]>) -> Result<Meter, Vec<u8>> {
        // SAFETY: SDL's calls; the list freed; a name compared while SDL holds it.
        unsafe {
            if !sdl::SDL_InitSubSystem(sdl::SDL_INIT_AUDIO) {
                return Err(error());
            }
            let mut device = sdl::SDL_AUDIO_DEVICE_DEFAULT_RECORDING;
            if let Some(name) = name {
                let mut count: c_int = 0;
                let ids = sdl::SDL_GetAudioRecordingDevices(&mut count);
                if !ids.is_null() {
                    let ids_slice = std::slice::from_raw_parts(ids, usize::try_from(count).unwrap_or(0));
                    if let Some(&id) = ids_slice.iter().find(|&&id| {
                        let each = sdl::SDL_GetAudioDeviceName(id);
                        !each.is_null() && CStr::from_ptr(each).to_bytes() == name
                    }) {
                        device = id;
                    }
                    sdl::SDL_free(ids.cast());
                }
            }
            let spec = sdl::SDL_AudioSpec { format: sdl::SDL_AUDIO_F32, channels: 1, freq: RATE };
            let stream = sdl::SDL_OpenAudioDeviceStream(device, &spec, None, std::ptr::null_mut());
            if stream.is_null() {
                let reason = error();
                sdl::SDL_QuitSubSystem(sdl::SDL_INIT_AUDIO);
                return Err(reason);
            }
            sdl::SDL_ResumeAudioStreamDevice(stream);
            Ok(Meter { stream, level: 0.0, since: Instant::now() })
        }
    }

    /// The level now, 0 to 1: the loudest sample recorded since the last call, on a
    /// scale of decibels, falling back slowly.
    pub fn level(&mut self) -> f32 {
        let mut samples = [0f32; 1024];
        let mut loudest = 0f32;
        loop {
            // SAFETY: the stream, open; the buffer, its size in bytes.
            let read = unsafe {
                sdl::SDL_GetAudioStreamData(self.stream, samples.as_mut_ptr().cast(), size_of_val(&samples) as c_int)
            };
            let read = usize::try_from(read).unwrap_or(0) / 4;
            if read == 0 {
                break;
            }
            loudest = samples[..read].iter().fold(loudest, |loudest, sample| loudest.max(sample.abs()));
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.since).as_secs_f32();
        self.since = now;
        let heard = if loudest > 0.0 { (1.0 + 20.0 * loudest.log10() / FLOOR_DB).clamp(0.0, 1.0) } else { 0.0 };
        self.level = heard.max(self.level - FALL_DB / FLOOR_DB * elapsed);
        self.level
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        // SAFETY: the stream open() opened, and the subsystem it initialised.
        unsafe {
            sdl::SDL_DestroyAudioStream(self.stream);
            sdl::SDL_QuitSubSystem(sdl::SDL_INIT_AUDIO);
        }
    }
}

fn error() -> Vec<u8> {
    let text = sdl::SDL_GetError();
    // SAFETY: SDL's message, NUL-terminated, or null.
    if text.is_null() { Vec::new() } else { unsafe { CStr::from_ptr(text) }.to_bytes().to_vec() }
}
