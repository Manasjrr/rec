//! Petits services Windows partagés.
use std::path::{Path, PathBuf};
use windows::core::{w, Owned, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, GetVolumePathNameW};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, CreateWindowExW, DestroyWindow, ASFW_ANY, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}

pub fn from_wide(w: &[u16]) -> String {
    let n = w.iter().position(|c| *c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n])
}

/// Met ce texte dans le presse-papiers de Windows. Celui de la fenêtre (egui) reste interne à rec.
pub fn copy_text(s: &str) -> bool {
    unsafe fn put(owner: HWND, text: &[u16]) -> windows::core::Result<()> {
        unsafe {
            // Un autre programme peut le tenir un instant.
            let mut tries = 0;
            while let Err(e) = OpenClipboard(Some(owner)) {
                tries += 1;
                if tries == 20 {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let r = (|| {
                let m = Owned::new(GlobalAlloc(GMEM_MOVEABLE, size_of_val(text))?);
                let p = GlobalLock(*m) as *mut u16;
                if p.is_null() {
                    return Err(windows::core::Error::from_thread());
                }
                p.copy_from_nonoverlapping(text.as_ptr(), text.len());
                let _ = GlobalUnlock(*m);
                EmptyClipboard()?;
                SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(m.0)))?;
                // Windows en est maintenant propriétaire.
                std::mem::forget(m);
                Ok(())
            })();
            let _ = CloseClipboard();
            r
        }
    }
    unsafe {
        // Sans fenêtre à lui, un programme ne peut rien y déposer.
        let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else {
            return false;
        };
        let r = put(h, &wide(s));
        let _ = DestroyWindow(h);
        r.inspect_err(|e| log(format!("presse-papiers : {e}"))).is_ok()
    }
}

/// `2026-12-27` → « 27 décembre 2026 » ; le texte tel quel si ce n'est pas une date.
pub fn date_in_words(d: &str) -> String {
    const MONTHS: [&str; 12] = [
        "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre",
        "novembre", "décembre",
    ];
    let mut p = d.split('-');
    let (y, m, day) = (p.next(), p.next(), p.next());
    let month = m.and_then(|m| m.parse::<usize>().ok()).and_then(|m| MONTHS.get(m.wrapping_sub(1)));
    match (y, month, day.and_then(|d| d.parse::<u32>().ok())) {
        (Some(y), Some(m), Some(day)) => format!("{day}{} {m} {y}", if day == 1 { "er" } else { "" }),
        _ => d.to_string(),
    }
}

/// Horloge commune à l'image et au son, en unités de 100 ns (celle de WASAPI).
pub fn now() -> i64 {
    use std::sync::OnceLock;
    static FREQ: OnceLock<i64> = OnceLock::new();
    let f = *FREQ.get_or_init(|| {
        let mut f = 0;
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    let mut c = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut c) };
    (c as i128 * 10_000_000 / f as i128) as i64
}

pub fn free_space(dir: &Path) -> Option<u64> {
    disk_space(dir).map(|d| d.0)
}

/// Le disque refuse les fichiers de plus de 4 Go (clés USB et vieux disques en FAT32).
pub fn small_files(dir: &Path) -> bool {
    let (dir, mut root, mut kind) = (wide(dir), [0u16; 260], [0u16; 32]);
    unsafe {
        GetVolumePathNameW(PCWSTR(dir.as_ptr()), &mut root).is_ok()
            && GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut kind)).is_ok()
            && String::from_utf16_lossy(&kind).starts_with("FAT")
    }
}

/// Mémoire vive du PC, en octets.
pub fn total_memory() -> u64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullTotalPhys
}

/// Place libre et taille du disque qui contient `dir`.
pub fn disk_space(dir: &Path) -> Option<(u64, u64)> {
    // Le dossier peut ne pas exister encore : remonte au premier parent présent.
    let dir = dir.ancestors().find(|p| p.is_dir())?;
    let (mut free, mut total) = (0, 0);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide(dir).as_ptr()), Some(&mut free), Some(&mut total), None) }.ok()?;
    Some((free, total))
}

/// `Vidéos\Clips`, ou le disque interne le plus libre si celui-ci manque de place.
pub fn default_clips_dir() -> PathBuf {
    const COMFORT: u64 = 50 << 30;
    let videos = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().and_then(|p: PWSTR| {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as _));
            s
        })
    }
    .map_or_else(|| PathBuf::from(r"C:\"), PathBuf::from);
    if free_space(&videos).unwrap_or(0) < COMFORT {
        let mask = unsafe { GetLogicalDrives() };
        let best = (0..26u8)
            .filter(|i| mask >> i & 1 == 1)
            .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char)))
            .filter(|p| unsafe { GetDriveTypeW(PCWSTR(wide(p).as_ptr())) } == 3) // DRIVE_FIXED
            .max_by_key(|p| free_space(p).unwrap_or(0));
        if let Some(d) = best.filter(|d| free_space(d) > free_space(&videos)) {
            return d.join("Clips");
        }
    }
    videos.join("Clips")
}

pub struct Monitor {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Position sur le bureau.
    pub at: (i32, i32),
    pub primary: bool,
    pub adapter: IDXGIAdapter1,
    pub output: IDXGIOutput1,
}

pub fn monitors() -> windows::core::Result<Vec<Monitor>> {
    use windows::core::Interface;
    let mut v = Vec::new();
    unsafe {
        let f: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut a = 0;
        while let Ok(adapter) = f.EnumAdapters1(a) {
            a += 1;
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                o += 1;
                let d = output.GetDesc()?;
                let r = d.DesktopCoordinates;
                v.push(Monitor {
                    name: from_wide(&d.DeviceName),
                    width: (r.right - r.left) as u32,
                    height: (r.bottom - r.top) as u32,
                    at: (r.left, r.top),
                    primary: r.left == 0 && r.top == 0,
                    adapter: adapter.clone(),
                    output: output.cast()?,
                });
            }
        }
    }
    Ok(v)
}

/// Définition choisie dans Windows pour cet écran, même si un jeu l'a changée en ce moment.
pub fn lasting_size(name: &str) -> Option<(u32, u32)> {
    use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_REGISTRY_SETTINGS};
    let mut m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR(wide(name).as_ptr()), ENUM_REGISTRY_SETTINGS, &mut m) }.as_bool();
    (ok && m.dmPelsWidth > 0 && m.dmPelsHeight > 0).then_some((m.dmPelsWidth, m.dmPelsHeight))
}

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

/// Ajoute ou retire l'agent du démarrage de la session.
pub fn set_autostart(on: bool) -> windows::core::Result<()> {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = wide(format!("\"{}\" --agent", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                w!("rec"),
                REG_SZ.0,
                Some(cmd.as_ptr().cast()),
                (cmd.len() * 2) as u32,
            )
            .ok()
        } else {
            match RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("rec")) {
                ERROR_FILE_NOT_FOUND => Ok(()),
                e => e.ok(),
            }
        }
    }
}

/// Repère propre à un dossier, pour nommer un objet Windows.
pub fn path_id(p: &Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    p.to_string_lossy().to_lowercase().hash(&mut h);
    format!("_{:x}", h.finish())
}

/// Une seule fenêtre par installation : les suivantes réveillent la première.
pub struct Only {
    /// Demandes d'affichage, puis d'affichage des réglages.
    asks: [HANDLE; 2],
}

unsafe impl Send for Only {}

impl Only {
    /// Rien si une fenêtre existe déjà : elle vient d'être appelée. `replace` attend au
    /// contraire qu'elle se ferme, après une mise à jour.
    pub fn new(settings: bool, replace: bool) -> Option<Self> {
        let id = path_id(&crate::config::home());
        let event = |n: u32| unsafe {
            let name = wide(format!("Local\\rec_ui{id}_{n}"));
            let h = CreateEventW(None, false, false, PCWSTR(name.as_ptr()));
            (GetLastError() == ERROR_ALREADY_EXISTS, h)
        };
        let mut tries = 0;
        loop {
            let ((taken, a), (_, b)) = (event(0), event(1));
            // Sans ces événements, mieux vaut deux fenêtres qu'aucune.
            let asks = [a.unwrap_or_default(), b.unwrap_or_default()];
            tries += 1;
            // Après une mise à jour, une ancienne fenêtre qui s'attarde ne doit pas laisser
            // l'utilisateur sans rien.
            if !taken || replace && tries == 100 {
                return Some(Self { asks });
            }
            unsafe {
                if !replace {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    let _ = SetEvent(asks[settings as usize]);
                }
                let _ = asks.map(|h| CloseHandle(h));
            }
            if !replace {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    /// Bloque jusqu'à la prochaine demande ; vrai si elle vise les réglages.
    pub fn wait(&self) -> Option<bool> {
        match unsafe { WaitForMultipleObjects(&self.asks, false, INFINITE) }.0 {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

/// Journal minimal : événements et erreurs, jamais d'écriture en régime normal.
pub fn log(msg: impl AsRef<str>) {
    use std::io::Write;
    let path = crate::config::home().join("rec.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
        // Un seul ancien journal : de quoi comprendre une panne sans grossir.
        let _ = std::fs::rename(&path, path.with_extension("ancien.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = local_time();
        let _ = writeln!(f, "{} {} {}", t.date(), t.clock(":"), msg.as_ref());
    }
}

pub struct LocalTime(pub SYSTEMTIME);

pub fn local_time() -> LocalTime {
    LocalTime(unsafe { windows::Win32::System::SystemInformation::GetLocalTime() })
}

impl LocalTime {
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.0.wYear, self.0.wMonth, self.0.wDay)
    }
    pub fn clock(&self, sep: &str) -> String {
        format!("{:02}{sep}{:02}{sep}{:02}", self.0.wHour, self.0.wMinute, self.0.wSecond)
    }
}
