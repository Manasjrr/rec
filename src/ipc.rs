//! Messages entre l'interface et l'agent, via la fenêtre cachée de ce dernier.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("rec_agent_window");
pub const WM_CMD: u32 = WM_APP + 2;

pub const RELOAD: usize = 1;
pub const SAVE: usize = 2;
pub const QUIT: usize = 3;
pub const TOGGLE_PAUSE: usize = 4;
pub const STATUS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Status {
    pub recording: bool,
    pub paused: bool,
    pub hotkey_ok: bool,
    pub buffered_s: u32,
}

impl Status {
    pub fn pack(self) -> isize {
        1 | (self.recording as isize) << 1
            | (self.paused as isize) << 2
            | (self.hotkey_ok as isize) << 3
            | (self.buffered_s.min(0xFFFF) as isize) << 8
    }
    fn unpack(v: usize) -> Option<Self> {
        (v & 1 == 1).then_some(Self {
            recording: v & 2 != 0,
            paused: v & 4 != 0,
            hotkey_ok: v & 8 != 0,
            buffered_s: (v >> 8 & 0xFFFF) as u32,
        })
    }
}

pub fn agent() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None) }.ok().filter(|h| !h.is_invalid())
}

pub fn send(cmd: usize) -> bool {
    agent().is_some_and(|h| unsafe { PostMessageW(Some(h), WM_CMD, WPARAM(cmd), LPARAM(0)) }.is_ok())
}

pub fn status() -> Option<Status> {
    let mut r = 0usize;
    let h = agent()?;
    unsafe {
        SendMessageTimeoutW(h, WM_CMD, WPARAM(STATUS), LPARAM(0), SMTO_ABORTIFHUNG, 200, Some(&mut r));
    }
    Status::unpack(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn etat_aller_retour() {
        let s = Status { recording: true, paused: false, hotkey_ok: true, buffered_s: 121 };
        assert_eq!(Status::unpack(s.pack() as usize), Some(s));
        assert_eq!(Status::unpack(0), None);
    }
}
