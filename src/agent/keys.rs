//! Raccourcis globaux : clavier par Windows, boutons de souris par lecture régulière.
use crate::config::{Action, Config, Hotkey};
use crate::win::{log, now};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_HOTKEY};

const SECOND: i64 = 10_000_000;

#[derive(Default)]
pub struct Keys {
    /// Un bit par action dont le raccourci est refusé par Windows.
    pub refused: u8,
    /// Suspendus jusqu'à cet instant, le temps d'en choisir un dans les réglages.
    off_until: i64,
    retry_at: i64,
    mouse: Option<Arc<AtomicBool>>,
}

impl Keys {
    fn clear(&mut self, h: HWND) {
        for i in 1..=Action::ALL.len() as i32 {
            let _ = unsafe { UnregisterHotKey(Some(h), i) };
        }
        if let Some(stop) = self.mouse.take() {
            stop.store(true, Relaxed);
        }
    }

    /// Installe tous les raccourcis. L'ancien jeu est d'abord rendu en entier, pour
    /// qu'on puisse en échanger deux.
    pub fn set(&mut self, h: HWND, cfg: &Config) {
        self.clear(h);
        (self.refused, self.off_until) = (0, 0);
        self.retry_at = now() + 30 * SECOND;
        let mut mouse = Vec::new();
        for (i, a) in Action::ALL.into_iter().enumerate() {
            let k = cfg.key(a);
            if !k.is_set() {
                continue;
            }
            if k.is_mouse() {
                mouse.push((i, k));
            } else if !reserve(h, i, k) {
                self.refused |= 1 << i;
            }
        }
        if !mouse.is_empty() {
            let stop = Arc::new(AtomicBool::new(false));
            self.mouse = Some(stop.clone());
            let h = h.0 as usize;
            std::thread::spawn(move || watch(&mouse, &stop, HWND(h as _)));
        }
    }

    /// Coupe les raccourcis quelques secondes ; à redemander tant que le choix dure.
    pub fn suspend(&mut self, h: HWND) {
        if self.off_until == 0 {
            self.clear(h);
        }
        self.off_until = now() + 5 * SECOND;
    }

    /// Reprend après une suspension oubliée, et retente ce qu'un autre logiciel a pu rendre.
    pub fn tick(&mut self, h: HWND, cfg: &Config) {
        let t = now();
        if self.off_until != 0 {
            if t > self.off_until {
                self.set(h, cfg);
            }
        } else if self.refused != 0 && t > self.retry_at {
            self.retry_at = t + 30 * SECOND;
            // Ceux qui marchent ne sont pas touchés : un appui à cet instant serait perdu.
            for (i, a) in Action::ALL.into_iter().enumerate() {
                if self.refused >> i & 1 != 0 && reserve(h, i, cfg.key(a)) {
                    self.refused &= !(1 << i);
                }
            }
            if self.refused == 0 {
                log("raccourcis de nouveau disponibles");
            }
        }
    }
}

fn reserve(h: HWND, i: usize, k: Hotkey) -> bool {
    unsafe { RegisterHotKey(Some(h), i as i32 + 1, HOT_KEY_MODIFIERS(k.mods) | MOD_NOREPEAT, k.vk) }.is_ok()
}

/// Raccourci à déclencher quand ce bouton s'enfonce : celui dont toutes les touches sont
/// tenues, le plus précis d'abord. Une touche de plus (courir, s'accroupir) ne gêne pas.
fn chosen(keys: &[(usize, Hotkey)], vk: u32, held: u32) -> Option<usize> {
    keys.iter().filter(|(_, k)| k.vk == vk && k.mods & held == k.mods).max_by_key(|(_, k)| k.mods.count_ones()).map(|k| k.0)
}

/// Les boutons de souris ne peuvent pas être réservés auprès de Windows. Les lire 60 fois
/// par seconde ne ralentit pas la souris, contrairement à un filtre posé sur ses messages.
fn watch(keys: &[(usize, Hotkey)], stop: &AtomicBool, h: HWND) {
    let state = |vk: u32| unsafe { GetAsyncKeyState(vk as i32) };
    let mut down = [true; 3];
    while !stop.load(Relaxed) {
        for (was, vk) in down.iter_mut().zip(4u32..) {
            if !keys.iter().any(|k| k.1.vk == vk) {
                continue;
            }
            let s = state(vk);
            // Le bit de poids faible retient un clic plus court que l'attente.
            if (s < 0 || s & 1 != 0) && !*was {
                if let Some(i) = chosen(keys, vk, held()) {
                    let _ = unsafe { PostMessageW(Some(h), WM_HOTKEY, WPARAM(i + 1), LPARAM(0)) };
                }
            }
            *was = s < 0;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// Ctrl, Alt, Maj et Win tenus en ce moment.
pub fn held() -> u32 {
    [(0x11, MOD_CONTROL), (0x12, MOD_ALT), (0x10, MOD_SHIFT), (0x5B, MOD_WIN), (0x5C, MOD_WIN)]
        .into_iter()
        .filter(|(vk, _)| unsafe { GetAsyncKeyState(*vk) } < 0)
        .fold(0, |m, k| m | k.1 .0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bouton_de_souris_le_plus_precis() {
        let k = |mods, vk| Hotkey { mods, vk };
        let keys = [(0, k(0, 5)), (1, k(MOD_CONTROL.0, 5)), (2, k(MOD_ALT.0, 6))];
        assert_eq!(chosen(&keys, 5, 0), Some(0));
        assert_eq!(chosen(&keys, 5, MOD_SHIFT.0), Some(0));
        assert_eq!(chosen(&keys, 5, MOD_CONTROL.0 | MOD_SHIFT.0), Some(1));
        assert_eq!(chosen(&keys, 6, 0), None);
        assert_eq!(chosen(&keys, 4, 0), None);
    }
}
