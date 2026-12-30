//! System power actions triggered from the in-game overlay.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Power {
    Sleep,
    Restart,
    ShutDown,
}

impl Power {
    pub fn supported() -> bool {
        cfg!(any(target_os = "linux", windows))
    }
}

#[cfg(target_os = "linux")]
pub fn run(what: Power) {
    let (sys_arg, login_arg) = match what {
        Power::Sleep => ("suspend", "suspend"),
        Power::Restart => ("reboot", "reboot"),
        Power::ShutDown => ("poweroff", "poweroff"),
    };
    let _ = std::thread::Builder::new()
        .name("power-action".into())
        .spawn(move || {
            let ok = std::process::Command::new("systemctl")
                .arg(sys_arg)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                let _ = std::process::Command::new("loginctl")
                    .arg(login_arg)
                    .spawn();
            }
        });
}

#[cfg(windows)]
pub fn run(what: Power) {
    match what {
        Power::Sleep => {
            #[link(name = "powrprof")]
            unsafe extern "system" {
                fn SetSuspendState(hibernate: u8, force: u8, wakeup_events_disabled: u8) -> u8;
            }
            // SAFETY: SetSuspendState takes three BOOLEAN flags with no pointer arguments.
            unsafe {
                let _ = SetSuspendState(0, 0, 0);
            }
        }
        Power::Restart => {
            let _ = std::process::Command::new("shutdown.exe")
                .args(["/r", "/t", "0"])
                .spawn();
        }
        Power::ShutDown => {
            let _ = std::process::Command::new("shutdown.exe")
                .args(["/s", "/t", "0"])
                .spawn();
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn run(_what: Power) {}
