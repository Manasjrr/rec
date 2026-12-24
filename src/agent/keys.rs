//! Raccourcis globaux. Ceux du clavier sont réservés auprès de Windows, mais un jeu peut les
//! couper : comme les boutons de souris, leurs touches sont donc aussi lues régulièrement.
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
    /// Arrête le fil qui lit les touches.
    watcher: Option<Arc<AtomicBool>>,
    /// Dernier appui de chaque action : lu par rec ou non, et son heure.
    last: [Option<(bool, i32)>; Action::ALL.len()],
}

impl Keys {
    fn clear(&mut self, h: HWND) {
        for i in 1..=Action::ALL.len() as i32 {
            let _ = unsafe { UnregisterHotKey(Some(h), i) };
        }
        self.unwatch();
    }

    fn unwatch(&mut self) {
        if let Some(stop) = self.watcher.take() {
            stop.store(true, Relaxed);
        }
    }

    /// Lit les touches des raccourcis, sauf de ceux qui appartiennent à un autre logiciel.
    fn watch(&mut self, h: HWND, cfg: &Config) {
        self.unwatch();
        let keys: Vec<_> = Action::ALL
            .into_iter()
            .enumerate()
            .map(|(i, a)| (i, cfg.key(a)))
            .filter(|(i, k)| k.is_set() && self.refused >> i & 1 == 0)
            .collect();
        if !keys.is_empty() {
            let stop = Arc::new(AtomicBool::new(false));
            self.watcher = Some(stop.clone());
            let h = h.0 as usize;
            std::thread::spawn(move || watch(&keys, &stop, HWND(h as _)));
        }
    }

    /// Vrai si cet appui est déjà arrivé par l'autre voie. `read` : lu par rec, sinon annoncé
    /// par Windows ; `t` : heure du message, en millisecondes.
    pub fn echo(&mut self, action: usize, read: bool, t: i32) -> bool {
        let Some(last) = self.last.get_mut(action) else { return false };
        if last.is_some_and(|(r, at)| r != read && t.wrapping_sub(at).unsigned_abs() < 400) {
            *last = None;
            return true;
        }
        *last = Some((read, t));
        false
    }

    /// Installe tous les raccourcis. L'ancien jeu est d'abord rendu en entier, pour
    /// qu'on puisse en échanger deux.
    pub fn set(&mut self, h: HWND, cfg: &Config) {
        self.clear(h);
        (self.refused, self.off_until) = (0, 0);
        self.retry_at = now() + 30 * SECOND;
        for (i, a) in Action::ALL.into_iter().enumerate() {
            let k = cfg.key(a);
            if k.is_set() && !k.is_mouse() && !reserve(h, i, k) {
                self.refused |= 1 << i;
            }
        }
        self.watch(h, cfg);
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
            let before = self.refused;
            // Ceux qui marchent ne sont pas touchés : un appui à cet instant serait perdu.
            for (i, a) in Action::ALL.into_iter().enumerate() {
                if self.refused >> i & 1 != 0 && reserve(h, i, cfg.key(a)) {
                    self.refused &= !(1 << i);
                }
            }
            if self.refused != before {
                self.watch(h, cfg);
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

/// Raccourci à déclencher quand cette touche s'enfonce. À la souris, celui dont toutes les
/// touches sont tenues, le plus précis d'abord : une de plus (courir, s'accroupir) ne gêne pas.
/// Au clavier, exactement celles du raccourci, comme le veut Windows.
fn chosen(keys: &[(usize, Hotkey)], vk: u32, held: u32) -> Option<usize> {
    keys.iter()
        .filter(|(_, k)| k.vk == vk && if k.is_mouse() { k.mods & held == k.mods } else { k.mods == held })
        .max_by_key(|(_, k)| k.mods.count_ones())
        .map(|k| k.0)
}

/// Lire l'état des touches ne ralentit ni la souris ni le clavier, contrairement à un filtre
/// posé sur leurs messages, qui peut aussi déplaire aux anti-triches.
fn watch(keys: &[(usize, Hotkey)], stop: &AtomicBool, h: HWND) {
    let state = |vk: u32| unsafe { GetAsyncKeyState(vk as i32) };
    let mut down: Vec<(bool, u32)> = keys.iter().map(|k| (true, k.1.vk)).collect();
    down.sort_unstable();
    down.dedup();
    // Un clic est plus bref qu'un appui au clavier.
    let pause = Duration::from_millis(if keys.iter().any(|k| k.1.is_mouse()) { 16 } else { 30 });
    while !stop.load(Relaxed) {
        for (was, vk) in &mut down {
            let (s, vk) = (state(*vk), *vk);
            // Le bit de poids faible retient un clic plus court que l'attente.
            if (s < 0 || s & 1 != 0) && !*was {
                if let Some(i) = chosen(keys, vk, held()) {
                    let _ = unsafe { PostMessageW(Some(h), WM_HOTKEY, WPARAM(i + 1), LPARAM(0)) };
                }
            }
            *was = s < 0;
        }
        std::thread::sleep(pause);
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
        // Au clavier, une touche de plus est un autre raccourci.
        let keys = [(0, k(MOD_CONTROL.0, 0x77))];
        assert_eq!(chosen(&keys, 0x77, MOD_CONTROL.0), Some(0));
        assert_eq!(chosen(&keys, 0x77, MOD_CONTROL.0 | MOD_SHIFT.0), None);
        assert_eq!(chosen(&keys, 0x77, 0), None);
    }

    #[test]
    fn un_appui_ne_compte_qu_une_fois() {
        let mut k = Keys::default();
        // Windows puis rec, ou l'inverse : un seul appui.
        assert!(!k.echo(0, false, 1000) && k.echo(0, true, 1020));
        assert!(!k.echo(0, true, 1200) && k.echo(0, false, 1190));
        // Le jeu coupe Windows : chaque appui compte, même rapproché.
        assert!(!k.echo(0, true, 2000) && !k.echo(0, true, 2150));
        // Autre action, appui bien plus tard, horloge qui repasse par zéro.
        assert!(!k.echo(1, false, 2150) && !k.echo(0, false, 3000));
        assert!(!k.echo(2, false, i32::MAX) && k.echo(2, true, i32::MIN + 5));
    }
}
