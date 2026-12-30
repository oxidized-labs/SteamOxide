//! OS-level pointer and window-switching helpers for controller chords:
//! Guide + Right Stick moves the cursor, Guide + RB right-clicks, and
//! Guide + Start switches windows (Alt+Tab / Cmd+Tab).

/// Move the mouse cursor by `(dx, dy)` pixels relative to its current position.
#[cfg(target_os = "linux")]
pub fn move_by(dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let dx = dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    let dy = dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    if let Ok((conn, _)) = x11rb::connect(None) {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt;
        let _ = conn.warp_pointer(x11rb::NONE, x11rb::NONE, 0, 0, 0, 0, dx, dy);
        let _ = conn.flush();
    }
}

/// Click the right mouse button at the current cursor position.
#[cfg(target_os = "linux")]
pub fn right_click() {
    // shortcut: requires XTest or Wayland RemoteDesktop portal, deferred until needed.
}

/// Switch to the next window (`Alt+Tab`).
#[cfg(target_os = "linux")]
pub fn alt_tab() {
    // shortcut: requires XTest or Wayland RemoteDesktop portal, deferred until needed.
}

#[cfg(windows)]
pub fn move_by(dx: i32, dy: i32) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
    };
    if dx == 0 && dy == 0 {
        return;
    }
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: `input` is a valid stack-allocated INPUT struct with matching size.
    unsafe {
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(windows)]
pub fn right_click() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
        SendInput,
    };
    let inputs = [
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_RIGHTDOWN,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_RIGHTUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    // SAFETY: `inputs` is a valid slice of two INPUT structs with matching size.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(windows)]
pub fn alt_tab() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_MENU, VK_TAB,
    };
    let key = |vk: u16, flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [
        key(VK_MENU, 0),
        key(VK_TAB, 0),
        key(VK_TAB, KEYEVENTF_KEYUP),
        key(VK_MENU, KEYEVENTF_KEYUP),
    ];
    // SAFETY: `inputs` is a valid slice of four INPUT structs with matching size.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn move_by(_dx: i32, _dy: i32) {}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn right_click() {}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn alt_tab() {}
