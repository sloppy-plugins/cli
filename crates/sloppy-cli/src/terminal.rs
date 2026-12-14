//! The parent restores the terminal even when a plugin's native runtime crashes.
use std::process::{ExitCode, ExitStatus};

#[cfg(unix)]
pub struct Recovery(Option<libc::termios>);

#[cfg(unix)]
impl Recovery {
    pub fn capture() -> Self {
        use std::{io::IsTerminal, mem::MaybeUninit};
        let mut state = MaybeUninit::uninit();
        let state = if std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
            // SAFETY: state points to writable termios storage; stdin is a live terminal.
            && unsafe { libc::tcgetattr(libc::STDIN_FILENO, state.as_mut_ptr()) } == 0
        {
            // SAFETY: tcgetattr succeeded and initialized state.
            Some(unsafe { state.assume_init() })
        } else {
            None
        };
        Self(state)
    }

    pub fn restore(mut self, discard_input: bool) {
        self.reset(discard_input);
    }

    fn reset(&mut self, discard_input: bool) {
        use std::io::Write;
        let Some(state) = self.0.take() else { return };
        // Reset terminal-emulator modes separately from the kernel's termios state.
        // In particular, mouse reporting survives a native crash or SIGKILL.
        let mut output = std::io::stdout().lock();
        let _ = output.write_all(
            concat!(
                "\x1b[?1000l\x1b[?1001l\x1b[?1002l\x1b[?1003l",
                "\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l\x1b[?1007l",
                "\x1b[?2004l\x1b[?1004l\x1b[<u\x1b[=0u\x1b[>4;0m",
                "\x1b[?2026l\x1b[?1049l\x1b[0m\x1b[?25h"
            )
            .as_bytes(),
        );
        let _ = output.flush();
        // SAFETY: state came from tcgetattr on this inherited descriptor. A closed
        // or replaced descriptor merely makes these calls fail.
        unsafe {
            if discard_input {
                libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
            }
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &state);
        }
    }
}

#[cfg(unix)]
impl Drop for Recovery {
    fn drop(&mut self) {
        self.reset(true);
    }
}

#[cfg(not(unix))]
pub struct Recovery;

#[cfg(not(unix))]
impl Recovery {
    pub fn capture() -> Self {
        Self
    }
    pub fn restore(self, _discard_input: bool) {}
}

pub fn exit_code(status: ExitStatus, plugin: &str) -> ExitCode {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let name = match signal {
                libc::SIGSEGV => "SIGSEGV",
                libc::SIGBUS => "SIGBUS",
                libc::SIGABRT => "SIGABRT",
                libc::SIGKILL => "SIGKILL",
                libc::SIGTERM => "SIGTERM",
                libc::SIGINT => "SIGINT",
                _ => "signal",
            };
            eprintln!("sloppy: Plugin '{plugin}' terminated by {name} ({signal}).");
            return ExitCode::from((128 + signal).clamp(1, 255) as u8);
        }
    }
    #[cfg(not(unix))]
    let _ = plugin;
    ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8)
}
