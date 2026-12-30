//! Whether the push-to-talk key is held, in any app.
//!
//! This asks the system about that one key while a call is on. It doesn't
//! watch other keys, and the key still reaches whatever app is in front.

/// Every key that can be chosen, by the name saved in settings.
pub const KEYS: &[&str] = &[
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "F13",
    "F14",
    "F15",
    "F16",
    "F17",
    "F18",
    "F19",
    "F20",
    "Space",
    "Tab",
    "CapsLock",
    "Backquote",
    "LeftCtrl",
    "RightCtrl",
    "LeftShift",
    "RightShift",
    "LeftAlt",
    "RightAlt",
    "MouseMiddle",
    "Mouse4",
    "Mouse5",
];

/// Is this key a real choice?
pub fn known(key: &str) -> bool {
    KEYS.contains(&key)
}

/// Is the key down right now? Unknown keys never are.
pub fn is_down(key: &str) -> bool {
    platform::is_down(key)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn virtual_key(key: &str) -> Option<i32> {
    Some(match key {
        "Space" => 0x20,
        "Tab" => 0x09,
        "CapsLock" => 0x14,
        "Backquote" => 0xC0,
        "LeftCtrl" => 0xA2,
        "RightCtrl" => 0xA3,
        "LeftShift" => 0xA0,
        "RightShift" => 0xA1,
        "LeftAlt" => 0xA4,
        "RightAlt" => 0xA5,
        "MouseMiddle" => 0x04,
        "Mouse4" => 0x05,
        "Mouse5" => 0x06,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
            k.as_bytes()[0].to_ascii_uppercase() as i32
        }
        k => {
            let n: i32 = k.strip_prefix('F')?.parse().ok()?;
            if !(1..=20).contains(&n) {
                return None;
            }
            0x70 + n - 1
        }
    })
}

#[cfg(windows)]
mod platform {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    pub fn is_down(key: &str) -> bool {
        super::virtual_key(key)
            .is_some_and(|vk| unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0)
    }
}

#[cfg(target_vendor = "apple")]
mod platform {
    const COMBINED_SESSION: i32 = 0;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    }

    fn key_code(key: &str) -> Option<u16> {
        Some(match key {
            "A" => 0,
            "S" => 1,
            "D" => 2,
            "F" => 3,
            "H" => 4,
            "G" => 5,
            "Z" => 6,
            "X" => 7,
            "C" => 8,
            "V" => 9,
            "B" => 11,
            "Q" => 12,
            "W" => 13,
            "E" => 14,
            "R" => 15,
            "Y" => 16,
            "T" => 17,
            "1" => 18,
            "2" => 19,
            "3" => 20,
            "4" => 21,
            "6" => 22,
            "5" => 23,
            "9" => 25,
            "7" => 26,
            "8" => 28,
            "0" => 29,
            "O" => 31,
            "U" => 32,
            "I" => 34,
            "P" => 35,
            "L" => 37,
            "J" => 38,
            "K" => 40,
            "N" => 45,
            "M" => 46,
            "Tab" => 48,
            "Space" => 49,
            "Backquote" => 50,
            "LeftShift" => 56,
            "CapsLock" => 57,
            "LeftAlt" => 58,
            "LeftCtrl" => 59,
            "RightShift" => 60,
            "RightAlt" => 61,
            "RightCtrl" => 62,
            "F17" => 64,
            "F18" => 79,
            "F19" => 80,
            "F20" => 90,
            "F5" => 96,
            "F6" => 97,
            "F7" => 98,
            "F3" => 99,
            "F8" => 100,
            "F9" => 101,
            "F11" => 103,
            "F13" => 105,
            "F16" => 106,
            "F14" => 107,
            "F10" => 109,
            "F12" => 111,
            "F15" => 113,
            "F4" => 118,
            "F2" => 120,
            "F1" => 122,
            _ => return None,
        })
    }

    pub fn is_down(key: &str) -> bool {
        let button = match key {
            "MouseMiddle" => Some(2),
            "Mouse4" => Some(3),
            "Mouse5" => Some(4),
            _ => None,
        };
        unsafe {
            match button {
                Some(b) => CGEventSourceButtonState(COMBINED_SESSION, b),
                None => key_code(key).is_some_and(|k| CGEventSourceKeyState(COMBINED_SESSION, k)),
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{CString, c_char, c_int, c_uint, c_ulong, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::ptr::null;
    use std::sync::Mutex;

    const EV_KEY: usize = 0x01;
    const KEY_MAX: usize = 0x2ff;
    const KEY_BITS_LEN: usize = (KEY_MAX + 8) / 8;

    // `_IOR('E', 0x20, len)` and `_IOR('E', 0x18, len)` for Linux evdev.
    const IOC_READ: c_ulong = 2;
    const IOC_NRSHIFT: c_ulong = 0;
    const IOC_TYPESHIFT: c_ulong = 8;
    const IOC_SIZESHIFT: c_ulong = 16;
    const IOC_DIRSHIFT: c_ulong = 30;

    const fn ewioc_bit(nr: c_ulong, len: usize) -> c_ulong {
        (IOC_READ << IOC_DIRSHIFT)
            | ((b'E' as c_ulong) << IOC_TYPESHIFT)
            | (nr << IOC_NRSHIFT)
            | ((len as c_ulong) << IOC_SIZESHIFT)
    }

    const EVIOCGBIT_EV: c_ulong = ewioc_bit(0x20, 4);
    const EVIOCGBIT_KEY: c_ulong = ewioc_bit(0x20 + EV_KEY as c_ulong, KEY_BITS_LEN);
    const EVIOCGKEY: c_ulong = ewioc_bit(0x18, KEY_BITS_LEN);

    const BUTTON2_MASK: c_uint = 1 << 9;
    const RESCAN_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(2);

    pub(super) fn evdev_code(key: &str) -> Option<usize> {
        Some(match key {
            "A" => 30,
            "B" => 48,
            "C" => 46,
            "D" => 32,
            "E" => 18,
            "F" => 33,
            "G" => 34,
            "H" => 35,
            "I" => 23,
            "J" => 36,
            "K" => 37,
            "L" => 38,
            "M" => 50,
            "N" => 49,
            "O" => 24,
            "P" => 25,
            "Q" => 16,
            "R" => 19,
            "S" => 31,
            "T" => 20,
            "U" => 22,
            "V" => 47,
            "W" => 17,
            "X" => 45,
            "Y" => 21,
            "Z" => 44,
            "1" => 2,
            "2" => 3,
            "3" => 4,
            "4" => 5,
            "5" => 6,
            "6" => 7,
            "7" => 8,
            "8" => 9,
            "9" => 10,
            "0" => 11,
            "Tab" => 15,
            "Backquote" => 41,
            "LeftCtrl" => 29,
            "LeftShift" => 42,
            "RightShift" => 54,
            "LeftAlt" => 56,
            "Space" => 57,
            "CapsLock" => 58,
            "F1" => 59,
            "F2" => 60,
            "F3" => 61,
            "F4" => 62,
            "F5" => 63,
            "F6" => 64,
            "F7" => 65,
            "F8" => 66,
            "F9" => 67,
            "F10" => 68,
            "F11" => 87,
            "F12" => 88,
            "RightCtrl" => 97,
            "RightAlt" => 100,
            "F13" => 183,
            "F14" => 184,
            "F15" => 185,
            "F16" => 186,
            "F17" => 187,
            "F18" => 188,
            "F19" => 189,
            "F20" => 190,
            "MouseMiddle" => 0x112,
            "Mouse4" => 0x113,
            "Mouse5" => 0x114,
            _ => return None,
        })
    }

    pub(super) fn x11_keysym(key: &str) -> Option<c_ulong> {
        Some(match key {
            "Space" => 0x0020,
            "Tab" => 0xff09,
            "CapsLock" => 0xffe5,
            "Backquote" => 0x0060,
            "LeftCtrl" => 0xffe3,
            "RightCtrl" => 0xffe4,
            "LeftShift" => 0xffe1,
            "RightShift" => 0xffe2,
            "LeftAlt" => 0xffe9,
            "RightAlt" => 0xffea,
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => {
                k.as_bytes()[0].to_ascii_lowercase() as c_ulong
            }
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() => k.as_bytes()[0] as c_ulong,
            k => {
                let n: c_ulong = k.strip_prefix('F')?.parse().ok()?;
                if !(1..=20).contains(&n) {
                    return None;
                }
                0xffbe + n - 1
            }
        })
    }

    struct EvdevFd(c_int);

    impl Drop for EvdevFd {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an owned file descriptor opened in `open_evdev`.
            unsafe { libc::close(self.0) };
        }
    }

    struct X11 {
        lib: *mut c_void,
        display: *mut c_void,
        root: c_ulong,
        x_close_display: unsafe extern "C" fn(*mut c_void) -> c_int,
        x_keysym_to_keycode: unsafe extern "C" fn(*mut c_void, c_ulong) -> u8,
        x_query_keymap: unsafe extern "C" fn(*mut c_void, *mut c_char) -> c_int,
        x_query_pointer: unsafe extern "C" fn(
            *mut c_void,
            c_ulong,
            *mut c_ulong,
            *mut c_ulong,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_int,
            *mut c_uint,
        ) -> c_int,
    }

    // SAFETY: `X11` is only accessed while holding the global `BACKEND` mutex, and
    // it owns a dedicated `Display` connection not shared with any other code.
    unsafe impl Send for X11 {}

    impl Drop for X11 {
        fn drop(&mut self) {
            // SAFETY: `display` and `lib` are valid owned handles initialized in `open_x11`.
            unsafe {
                (self.x_close_display)(self.display);
                libc::dlclose(self.lib);
            }
        }
    }

    struct EvdevDevice {
        fd: EvdevFd,
        keys: [u8; KEY_BITS_LEN],
    }

    struct State {
        initialized: bool,
        evdev: Vec<EvdevDevice>,
        x11: Option<X11>,
        last_scan: Option<std::time::Instant>,
        needs_rescan: bool,
    }

    static BACKEND: Mutex<State> = Mutex::new(State {
        initialized: false,
        evdev: Vec::new(),
        x11: None,
        last_scan: None,
        needs_rescan: false,
    });

    fn open_evdev() -> Vec<EvdevDevice> {
        let mut devices = Vec::new();
        let Ok(entries) = std::fs::read_dir("/dev/input") else {
            return devices;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.as_bytes().starts_with(b"event") {
                continue;
            }
            let Ok(path) = CString::new(entry.path().as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: `path` is a valid NUL-terminated string.
            let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
            if fd < 0 {
                continue;
            }
            let wrapped = EvdevFd(fd);
            let mut ev_bits = [0u8; 4];
            // SAFETY: `fd` is a valid evdev fd and `ev_bits` is 4 bytes matching `EVIOCGBIT_EV`.
            let rc = unsafe { libc::ioctl(wrapped.0, EVIOCGBIT_EV as _, ev_bits.as_mut_ptr()) };
            if rc < 0 || (ev_bits[0] & (1 << EV_KEY)) == 0 {
                continue;
            }
            let mut keys = [0u8; KEY_BITS_LEN];
            // SAFETY: `fd` is a valid evdev fd and `keys` matches `EVIOCGBIT_KEY`.
            let krc = unsafe { libc::ioctl(wrapped.0, EVIOCGBIT_KEY as _, keys.as_mut_ptr()) };
            if krc >= 0 {
                devices.push(EvdevDevice { fd: wrapped, keys });
            }
        }
        devices
    }

    fn load_sym<T>(lib: *mut c_void, name: &str) -> Option<T> {
        let c_name = CString::new(name).ok()?;
        // SAFETY: `lib` is a valid handle returned by `dlopen` and `c_name` is NUL-terminated.
        let sym = unsafe { libc::dlsym(lib, c_name.as_ptr()) };
        if sym.is_null() {
            return None;
        }
        // SAFETY: Caller specifies the exact C ABI function pointer signature for `name`.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&sym) })
    }

    fn open_x11() -> Option<X11> {
        std::env::var_os("DISPLAY")?;
        let lib_name = CString::new("libX11.so.6").ok()?;
        // SAFETY: `lib_name` is NUL-terminated and loaded lazily with `RTLD_LAZY`.
        let lib = unsafe { libc::dlopen(lib_name.as_ptr(), libc::RTLD_LAZY) };
        if lib.is_null() {
            return None;
        }
        let close_lib = || {
            // SAFETY: `lib` is valid and not yet wrapped in `X11`.
            unsafe { libc::dlclose(lib) };
        };
        type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
        type DefaultRootWindow = unsafe extern "C" fn(*mut c_void) -> c_ulong;

        let Some(x_open_display) = load_sym::<OpenDisplay>(lib, "XOpenDisplay") else {
            close_lib();
            return None;
        };
        let Some(x_default_root_window) = load_sym::<DefaultRootWindow>(lib, "XDefaultRootWindow")
        else {
            close_lib();
            return None;
        };
        let Some(x_close_display) = load_sym(lib, "XCloseDisplay") else {
            close_lib();
            return None;
        };
        let Some(x_keysym_to_keycode) = load_sym(lib, "XKeysymToKeycode") else {
            close_lib();
            return None;
        };
        let Some(x_query_keymap) = load_sym(lib, "XQueryKeymap") else {
            close_lib();
            return None;
        };
        let Some(x_query_pointer) = load_sym(lib, "XQueryPointer") else {
            close_lib();
            return None;
        };
        // SAFETY: `null()` opens the display named by `$DISPLAY`.
        let display = unsafe { x_open_display(null()) };
        if display.is_null() {
            close_lib();
            return None;
        }
        // SAFETY: `display` is valid and non-null.
        let root = unsafe { x_default_root_window(display) };
        Some(X11 {
            lib,
            display,
            root,
            x_close_display,
            x_keysym_to_keycode,
            x_query_keymap,
            x_query_pointer,
        })
    }

    fn supports(keys: &[u8; KEY_BITS_LEN], code: usize) -> bool {
        code < KEY_MAX && (keys[code / 8] & (1 << (code % 8))) != 0
    }

    fn init_state(s: &mut State) {
        s.initialized = true;
        s.evdev = open_evdev();
        s.last_scan = Some(std::time::Instant::now());
        s.needs_rescan = false;
        s.x11 = open_x11();
        if s.evdev.is_empty() && s.x11.is_none() {
            tracing::info!(
                "voice: global push-to-talk unavailable (no readable /dev/input/event* and no X11 display)"
            );
        }
    }

    pub fn is_down(key: &str) -> bool {
        let Ok(mut s) = BACKEND.lock() else {
            return false;
        };
        if !s.initialized {
            init_state(&mut s);
        } else if s.needs_rescan && s.last_scan.is_none_or(|t| t.elapsed() >= RESCAN_COOLDOWN) {
            s.evdev = open_evdev();
            s.last_scan = Some(std::time::Instant::now());
            s.needs_rescan = false;
        }
        if let Some(code) = evdev_code(key)
            && code < KEY_MAX
        {
            let mut bits = [0u8; KEY_BITS_LEN];
            let mut had_supporting = false;
            let mut failed = false;
            for dev in &s.evdev {
                if !supports(&dev.keys, code) {
                    continue;
                }
                had_supporting = true;
                // SAFETY: `dev.fd.0` is an open evdev descriptor and `bits` matches `EVIOCGKEY`.
                let rc = unsafe { libc::ioctl(dev.fd.0, EVIOCGKEY as _, bits.as_mut_ptr()) };
                if rc < 0 {
                    failed = true;
                    continue;
                }
                if (bits[code / 8] & (1 << (code % 8))) != 0 {
                    return true;
                }
            }
            if failed {
                s.needs_rescan = true;
            }
            if had_supporting && !failed {
                return false;
            }
        }
        if let Some(x11) = &s.x11 {
            if key == "MouseMiddle" {
                let (mut root_ret, mut child_ret) = (0, 0);
                let (mut rx, mut ry, mut wx, mut wy) = (0, 0, 0, 0);
                let mut mask = 0;
                // SAFETY: `display` and `root` are valid, and all output pointers reference locals.
                let ok = unsafe {
                    (x11.x_query_pointer)(
                        x11.display,
                        x11.root,
                        &mut root_ret,
                        &mut child_ret,
                        &mut rx,
                        &mut ry,
                        &mut wx,
                        &mut wy,
                        &mut mask,
                    )
                };
                return ok != 0 && (mask & BUTTON2_MASK) != 0;
            }
            let Some(sym) = x11_keysym(key) else {
                return false;
            };
            // SAFETY: `display` is valid and non-null.
            let code = unsafe { (x11.x_keysym_to_keycode)(x11.display, sym) } as usize;
            if code == 0 || code >= 256 {
                return false;
            }
            let mut keys = [0 as c_char; 32];
            // SAFETY: `display` is valid and `keys` is the 32-byte buffer required by `XQueryKeymap`.
            unsafe { (x11.x_query_keymap)(x11.display, keys.as_mut_ptr()) };
            return ((keys[code / 8] as u8) & (1 << (code % 8))) != 0;
        }
        false
    }
}

#[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
mod platform {
    pub fn is_down(_key: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_a_code() {
        for k in KEYS {
            assert!(virtual_key(k).is_some(), "{k}");
        }
        assert_eq!(virtual_key("A"), Some(0x41));
        assert_eq!(virtual_key("7"), Some(0x37));
        assert_eq!(virtual_key("F1"), Some(0x70));
        assert_eq!(virtual_key("F20"), Some(0x83));
        assert_eq!(virtual_key("F21"), None);
        assert_eq!(virtual_key("Nope"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn every_key_has_linux_mappings() {
        for k in KEYS {
            assert!(platform::evdev_code(k).is_some(), "missing evdev for {k}");
            if !k.starts_with("Mouse") {
                assert!(platform::x11_keysym(k).is_some(), "missing keysym for {k}");
            }
        }
        assert_eq!(platform::evdev_code("Nope"), None);
        assert_eq!(platform::x11_keysym("Nope"), None);
    }

    #[test]
    fn an_unknown_key_is_never_held() {
        assert!(!known("Nope"));
        assert!(!is_down("Nope"));
    }
}
