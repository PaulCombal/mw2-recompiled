// The Xbox button where Windows gives it to no pad interface: some installs (seen on
// Windows 10 LTSC without the Game Bar, an Xbox One pad on the system's own driver) report
// it neither through XInput nor through Windows.Gaming.Input, the two SDL reads, but type it
// as a key, virtual key 07, of which raw input shows the release alone. The game's window
// asks for the keyboard's raw input and hears that release; kernel/input.rs takes it as one
// press of the Guide button at the first controller, since the key does not say whose pad
// it was.

use crate::log::{log_info, log_warn};
use crate::runtime::windows::{
    DefWindowProcW, GetLastError, GetRawInputData, HID_USAGE_GENERIC_KEYBOARD, HID_USAGE_PAGE_GENERIC, Message,
    RAW_INPUT_KEYBOARD, RI_KEY_BREAK, RID_INPUT, RawInputDevice, RawInputHeader, RawInputKeyboard,
    RegisterRawInputDevices, WM_INPUT,
};
use sdl3_sys::everything as sdl;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const VK_XBOX_BUTTON: u16 = 0x07;

static RELEASED: AtomicBool = AtomicBool::new(false);

/// Whether the key was let go since the last call.
pub fn take() -> bool {
    RELEASED.swap(false, Relaxed)
}

/// Asks for the keyboard's raw input at `window`, while it is in front.
///
/// # Safety
/// `window` is a live SDL window, and this its thread.
pub unsafe fn listen(window: *mut sdl::SDL_Window) {
    // SAFETY: the caller's.
    let handle = unsafe {
        let properties = sdl::SDL_GetWindowProperties(window);
        sdl::SDL_GetPointerProperty(properties, sdl::SDL_PROP_WINDOW_WIN32_HWND_POINTER, std::ptr::null_mut())
    };
    if handle.is_null() {
        return;
    }
    // SAFETY: the hook is a function of the program's, with no data of its own.
    unsafe { sdl::SDL_SetWindowsMessageHook(Some(hook), std::ptr::null_mut()) };
    let device =
        RawInputDevice { page: HID_USAGE_PAGE_GENERIC, usage: HID_USAGE_GENERIC_KEYBOARD, flags: 0, window: handle };
    // SAFETY: one device, of its size.
    if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RawInputDevice>() as u32) } == 0 {
        // SAFETY: always callable.
        log_warn!("input: no raw keyboard input (%u): the Xbox button may not be heard", unsafe { GetLastError() });
    }
}

// Every message of the window thread's, before SDL has it. The keyboard's raw input is this
// file's alone and goes no further: SDL would take each key a second time.
unsafe extern "C" fn hook(_: *mut c_void, message: *mut sdl::MSG) -> bool {
    // SAFETY: SDL hands over the MSG it is about to dispatch.
    let message = unsafe { &*message.cast::<Message>() };
    if message.message != WM_INPUT {
        return true;
    }
    let mut input = RawInputKeyboard::default();
    let mut size = size_of::<RawInputKeyboard>() as u32;
    // SAFETY: the room given is the structure's. What does not fit it, a mouse's, is
    // refused and stays SDL's.
    let read = unsafe {
        GetRawInputData(
            message.long as *mut c_void,
            RID_INPUT,
            (&raw mut input).cast(),
            &mut size,
            size_of::<RawInputHeader>() as u32,
        )
    };
    if read == u32::MAX || input.header.kind != RAW_INPUT_KEYBOARD {
        return true;
    }
    if input.key == VK_XBOX_BUTTON && input.flags & RI_KEY_BREAK != 0 {
        static TOLD: AtomicBool = AtomicBool::new(false);
        if !TOLD.swap(true, Relaxed) {
            log_info!("input: Windows gives the Xbox button as a key");
        }
        RELEASED.store(true, Relaxed);
    }
    // SAFETY: the message as it came; the system frees its raw input here.
    unsafe { DefWindowProcW(message.window, message.message, message.word, message.long) };
    false
}
