//! Icône de la zone de notification.
use crate::ipc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;

/// Dessine l'icône : anneau blanc et point rouge (gris en pause).
pub fn icon_rgba(size: u32, paused: bool) -> Vec<u8> {
    let c = size as f32 / 2.0;
    let mut px = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt() / c;
            let edge = |r: f32| ((r - d) * c + 0.5).clamp(0.0, 1.0);
            let (ring, dot) = (edge(0.98) - edge(0.80), edge(0.58));
            let col = if paused { [150.0, 150.0, 150.0] } else { [240.0, 60.0, 60.0] };
            let a = ring + dot;
            for v in col {
                px.push(if a > 0.0 { ((ring * 245.0 + dot * v) / a) as u8 } else { 0 });
            }
            px.push((a.min(1.0) * 255.0) as u8);
        }
    }
    px
}

fn icon(paused: bool) -> HICON {
    let n = 32;
    let mut px = icon_rgba(n, paused);
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    unsafe {
        let color = CreateBitmap(n as i32, n as i32, 1, 32, Some(px.as_ptr().cast()));
        let mask = CreateBitmap(n as i32, n as i32, 1, 1, Some([0u8; 128].as_ptr().cast()));
        let i = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() };
        let h = CreateIconIndirect(&i).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        h
    }
}

fn data(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() }
}

fn copy(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    dst.iter_mut().zip(s.encode_utf16().take(n)).for_each(|(d, c)| *d = c);
}

pub fn set(h: HWND, paused: bool, add: bool) {
    let mut d = data(h);
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = icon(paused);
    copy(&mut d.szTip, if paused { "rec : en pause" } else { "rec : enregistrement" });
    unsafe {
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &d);
        let _ = DestroyIcon(d.hIcon);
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

pub fn menu(h: HWND, paused: bool) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let pause = HSTRING::from(if paused { "Reprendre l'enregistrement" } else { "Mettre en pause" });
        let _ = AppendMenuW(m, MF_STRING, 100, w!("Mes clips"));
        let _ = AppendMenuW(m, MF_STRING, 101, w!("Réglages"));
        let _ = AppendMenuW(m, MF_STRING, ipc::SAVE, w!("Sauvegarder un clip"));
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
