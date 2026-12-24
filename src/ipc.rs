//! Messages entre l'interface et l'agent, via la fenêtre cachée de ce dernier.
use crate::win::wide;
use std::sync::LazyLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Classe de la fenêtre et verrou d'instance unique. Une installation de test (`REC_HOME`)
/// a les siens : elle tourne à côté de la vraie sans la déranger.
static NAMES: LazyLock<[Vec<u16>; 2]> = LazyLock::new(|| {
    let own = std::env::var_os("REC_HOME").map(|h| crate::win::path_id(h.as_ref())).unwrap_or_default();
    [wide(format!("rec_agent_window{own}")), wide(format!("Local\\rec_agent{own}"))]
});

pub fn class() -> PCWSTR {
    PCWSTR(NAMES[0].as_ptr())
}
pub fn lock() -> PCWSTR {
    PCWSTR(NAMES[1].as_ptr())
}

pub const WM_CMD: u32 = WM_APP + 2;

pub const RELOAD: usize = 1;
pub const SAVE: usize = 2;
pub const QUIT: usize = 3;
pub const TOGGLE_PAUSE: usize = 4;
pub const STATUS: usize = 5;
/// Commence un film, ou arrête celui en cours.
pub const FILM: usize = 6;
/// De l'agent à lui-même : le film est écrit.
pub const FILM_DONE: usize = 7;
/// Suspend les raccourcis (1) pendant qu'on en choisit un, ou les rend (0).
pub const KEYS: usize = 8;
pub const SHORT: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Status {
    pub recording: bool,
    pub paused: bool,
    /// Raccourcis refusés par Windows, un bit par action.
    pub refused: u8,
    pub buffered_s: u32,
    /// Durée du film en cours, en secondes.
    pub film_s: Option<u32>,
}

impl Status {
    pub fn pack(self) -> isize {
        1 | (self.recording as isize) << 1
            | (self.paused as isize) << 2
            | (self.film_s.is_some() as isize) << 5
            | (self.buffered_s.min(0xFFFF) as isize) << 8
            | (self.film_s.unwrap_or(0).min(0xFF_FFFF) as isize) << 24
            | (self.refused as isize) << 48
    }
    fn unpack(v: usize) -> Option<Self> {
        (v & 1 == 1).then_some(Self {
            recording: v & 2 != 0,
            paused: v & 4 != 0,
            refused: (v >> 48) as u8,
            buffered_s: (v >> 8 & 0xFFFF) as u32,
            film_s: (v & 32 != 0).then_some((v >> 24 & 0xFF_FFFF) as u32),
        })
    }
}

pub fn agent() -> Option<HWND> {
    unsafe { FindWindowW(class(), None) }.ok().filter(|h| !h.is_invalid())
}

pub fn send(cmd: usize) -> bool {
    send_with(cmd, 0)
}

pub fn send_with(cmd: usize, arg: isize) -> bool {
    agent().is_some_and(|h| unsafe { PostMessageW(Some(h), WM_CMD, WPARAM(cmd), LPARAM(arg)) }.is_ok())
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
        for film_s in [None, Some(0), Some(100_000)] {
            let s = Status { recording: true, paused: false, refused: if film_s.is_none() { 0 } else { 0b10010 }, buffered_s: 3600, film_s };
            assert_eq!(Status::unpack(s.pack() as usize), Some(s));
        }
        assert_eq!(Status::unpack(0), None);
    }
}
