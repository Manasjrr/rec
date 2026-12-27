//! Icône de la zone de notification.
use crate::ipc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;

const ICON: &[u8] = include_bytes!("../../assets/icones/barre.ico");
const ICON_PAUSED: &[u8] = include_bytes!("../../assets/icones/barre-pause.ico");

/// Image du fichier `.ico` prévue pour `size` pixels, ou la suivante plus grande.
fn pick(ico: &[u8], size: u32) -> Option<&[u8]> {
    let n = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?) as usize;
    let entries = ico.get(6..6 + n * 16)?.chunks_exact(16);
    let e = entries.clone().find(|e| e[0] as u32 >= size).or(entries.last())?;
    let u = |i: usize| u32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]]) as usize;
    ico.get(u(12)..u(12) + u(8))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Live,
    Paused,
    Film,
    /// La capture échoue ; rec réessaie.
    Broken,
}

fn icon(paused: bool) -> HICON {
    unsafe {
        let n = GetSystemMetrics(SM_CXSMICON);
        pick(if paused { ICON_PAUSED } else { ICON }, n as u32)
            .and_then(|b| CreateIconFromResourceEx(b, true, 0x0003_0000, n, n, LR_DEFAULTCOLOR).ok())
            .unwrap_or_default()
    }
}

fn data(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
}

fn copy(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    dst.iter_mut().zip(s.encode_utf16().take(n)).for_each(|(d, c)| *d = c);
}

/// Dessine l'icône. Faux si l'explorateur de Windows n'a pas répondu.
pub fn set(h: HWND, look: Look, add: bool) -> bool {
    let mut d = data(h);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = icon(matches!(look, Look::Paused | Look::Broken));
    let tip = match look {
        Look::Live => "rec : prêt à garder un clip",
        Look::Paused => "rec : clips en pause",
        Look::Film => "rec : enregistrement en cours",
        Look::Broken => "rec : capture impossible, nouvel essai en cours",
    };
    copy(&mut d.szTip, tip);
    unsafe {
        let ok = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &d).as_bool();
        let _ = DestroyIcon(d.hIcon);
        ok
    }
}

pub fn remove(h: HWND) {
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(h)) };
}

pub fn notify(h: HWND, title: &str, text: &str) {
    let mut d = data(h);
    d.uFlags = NIF_INFO;
    d.dwInfoFlags = NIIF_WARNING;
    copy(&mut d.szInfoTitle, title);
    copy(&mut d.szInfo, text);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
}

pub fn menu(h: HWND, look: Look, paused: bool) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let pause = HSTRING::from(if paused { "Reprendre les clips" } else { "Mettre les clips en pause" });
        let film = if look == Look::Film { w!("Arrêter l'enregistrement") } else { w!("Démarrer un enregistrement") };
        let _ = AppendMenuW(m, MF_STRING, 100, w!("Mes clips"));
        let _ = AppendMenuW(m, MF_STRING, 101, w!("Réglages"));
        let _ = AppendMenuW(m, MF_STRING, ipc::SAVE, w!("Sauvegarder un clip"));
        let _ = AppendMenuW(m, MF_STRING, ipc::FILM, film);
        let _ = AppendMenuW(m, MF_STRING, ipc::TOGGLE_PAUSE, &pause);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, ipc::QUIT, w!("Quitter"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h);
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None).0 as usize;
        let _ = DestroyMenu(m);
        match id {
            0 => {}
            100 => super::open_ui(&[]),
            101 => super::open_ui(&["--settings"]),
            _ => {
                let _ = PostMessageW(Some(h), ipc::WM_CMD, WPARAM(id), LPARAM(0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icones_lisibles() {
        for ico in [ICON, ICON_PAUSED] {
            for (asked, got) in [(16, 16), (18, 20), (32, 32), (64, 32)] {
                // Largeur inscrite dans l'en-tête de l'image choisie.
                assert_eq!(pick(ico, asked).unwrap()[4], got);
            }
        }
        for paused in [false, true] {
            let h = icon(paused);
            assert!(!h.is_invalid());
            let _ = unsafe { DestroyIcon(h) };
        }
    }
}
