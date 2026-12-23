//! Reconnaît le jeu au premier plan, sans rien injecter ni lire dans son processus.
use crate::win::{from_wide, now, wide};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const DESKTOP: &str = "Bureau";

/// Programmes souvent en plein écran qui ne sont pas des jeux.
const NOT_GAMES: &[&str] = &[
    "explorer", "chrome", "msedge", "firefox", "brave", "opera", "opera_gx", "vivaldi", "vlc", "mpv",
    "mpc-hc64", "discord", "spotify", "applicationframehost", "code", "obs64", "powerpnt", "winword",
    "excel", "photoshop", "acrobat", "rec-ui", "rec", "steam", "steamwebhelper", "epicgameslauncher",
    "riotclientux", "riotclientservices", "lockapp", "searchapp", "shellexperiencehost",
    "startmenuexperiencehost", "nvidia overlay", "nvidia app", "idea64", "filmora", "video.ui",
    "microsoft.photos", "teams", "ms-teams", "anydesk", "mstsc", "curseforge",
];

/// Jeux dont le nom de fichier ne dit pas grand-chose.
const KNOWN: &[(&str, &str)] = &[
    ("robloxplayerbeta", "Roblox"),
    ("fortniteclient-win64-shipping", "Fortnite"),
    ("valorant-win64-shipping", "VALORANT"),
    ("league of legends", "League of Legends"),
    ("cs2", "Counter-Strike 2"),
    ("minecraft.windows", "Minecraft"),
];

/// Dossiers de bibliothèques : le dossier suivant porte le nom du jeu.
const LIBRARIES: &[&str] = &[
    "riot games", "epic games", "xboxgames", "gog games", "ea games", "origin games", "ubisoft games",
    "jeux", "games",
];

fn title_of(h: HWND) -> String {
    let mut b = [0u16; 256];
    unsafe { GetWindowTextW(h, &mut b) };
    from_wide(&b)
}

fn process_path(h: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = [0u16; 1024];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(from_wide(&b[..n as usize]))
    }
}

fn fullscreen(h: HWND) -> bool {
    unsafe {
        let mut class = [0u16; 64];
        GetClassNameW(h, &mut class);
        if matches!(from_wide(&class).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
            return false;
        }
        let mut r = RECT::default();
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetWindowRect(h, &mut r).is_ok()
            && GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool()
            && r.left <= mi.rcMonitor.left
            && r.top <= mi.rcMonitor.top
            && r.right >= mi.rcMonitor.right
            && r.bottom >= mi.rcMonitor.bottom
    }
}

/// Nom de produit inscrit dans l'exécutable.
fn product_name(path: &str) -> Option<String> {
    unsafe {
        let p = wide(path);
        let n = GetFileVersionInfoSizeW(PCWSTR(p.as_ptr()), None);
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u8; n as usize];
        GetFileVersionInfoW(PCWSTR(p.as_ptr()), None, n, buf.as_mut_ptr().cast()).ok()?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
        VerQueryValueW(buf.as_ptr().cast(), w!(r"\VarFileInfo\Translation"), &mut ptr, &mut len)
            .ok()
            .ok()?;
        if len < 4 {
            return None;
        }
        let t = *(ptr as *const [u16; 2]);
        ["ProductName", "FileDescription"].iter().find_map(|k| {
            let q = wide(format!(r"\StringFileInfo\{:04x}{:04x}\{k}", t[0], t[1]));
            VerQueryValueW(buf.as_ptr().cast(), PCWSTR(q.as_ptr()), &mut ptr, &mut len).ok().ok()?;
            let s = from_wide(std::slice::from_raw_parts(ptr as *const u16, len as usize));
            (!s.trim().is_empty()).then(|| s.trim().to_string())
        })
    }
}

/// Nom utilisable comme dossier Windows.
pub fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !matches!(c, '™' | '®' | '©'))
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
        .collect();
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let s = s.trim_end_matches(['.', ' ']).to_string();
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit());
    match s.as_str() {
        "" => DESKTOP.into(),
        _ if reserved => format!("{s}_"),
        _ => s,
    }
}

/// Décide du nom à partir du chemin ; séparé de Windows pour être testable.
fn identify(path: &str, title: &str, fullscreen: bool, product: impl FnOnce() -> Option<String>) -> Option<String> {
    let parts: Vec<&str> = path.split('\\').collect();
    let stem = Path::new(path).file_stem()?.to_string_lossy().into_owned();
    let low = stem.to_lowercase();
    if let Some((_, n)) = KNOWN.iter().find(|(k, _)| *k == low) {
        return Some(n.to_string());
    }
    if matches!(low.as_str(), "javaw" | "java") {
        return title.contains("Minecraft").then(|| "Minecraft".into());
    }
    if NOT_GAMES.contains(&low.as_str()) {
        return None;
    }
    // Le nom du jeu doit être un dossier, pas l'exécutable lui-même.
    let folder = |i: usize| parts.get(i + 1).filter(|_| i + 2 < parts.len()).map(|s| s.to_string());
    if let Some(i) = parts.iter().position(|p| p.eq_ignore_ascii_case("steamapps")) {
        if parts.get(i + 1).is_some_and(|p| p.eq_ignore_ascii_case("common")) {
            return folder(i + 1);
        }
    }
    let lib = parts.iter().rposition(|p| LIBRARIES.contains(&p.to_lowercase().as_str()));
    if let Some(n) = lib.and_then(folder) {
        if !matches!(n.to_lowercase().as_str(), "launcher" | "riot client") {
            return Some(n);
        }
        return None;
    }
    if !fullscreen {
        return None;
    }
    let clean = |s: &str| {
        let l = s.to_lowercase();
        let cut = ["-win64-shipping", "-wingdk-shipping", "_x64", "-win64"].iter().find_map(|x| l.find(x));
        s[..cut.filter(|c| s.is_char_boundary(*c)).unwrap_or(s.len())].to_string()
    };
    Some(product().filter(|p| !p.contains("Microsoft")).unwrap_or_else(|| clean(&stem)))
}

fn foreground() -> Option<String> {
    let h = unsafe { GetForegroundWindow() };
    if h.is_invalid() {
        return None;
    }
    let path = process_path(h)?;
    identify(&path, &title_of(h), fullscreen(h), || product_name(&path)).map(|n| sanitize(&n))
}

/// Historique du premier plan : un clip lancé après un alt-tab reste au bon jeu.
#[derive(Default)]
pub struct History(VecDeque<(i64, Option<String>)>);

impl History {
    pub fn sample(&mut self, keep_s: u32) {
        let t = now();
        self.0.push_back((t, foreground()));
        let limit = t - keep_s as i64 * 10_000_000;
        while self.0.front().is_some_and(|s| s.0 < limit) {
            self.0.pop_front();
        }
    }

    /// Jeu le plus présent sur la période du clip.
    pub fn dominant(&self, duration_s: u32) -> String {
        let from = now() - duration_s as i64 * 10_000_000;
        let mut count: HashMap<&str, u32> = HashMap::new();
        for g in self.0.iter().filter(|s| s.0 >= from).filter_map(|s| s.1.as_deref()) {
            *count.entry(g).or_default() += 1;
        }
        count.into_iter().max_by_key(|c| c.1).map_or(DESKTOP, |c| c.0).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(path: &str, title: &str, full: bool) -> Option<String> {
        identify(path, title, full, || None)
    }

    #[test]
    fn reconnait_les_jeux() {
        let s = |x: &str| Some(x.to_string());
        assert_eq!(id(r"D:\SteamLibrary\steamapps\common\Rust\RustClient.exe", "", false), s("Rust"));
        assert_eq!(id(r"E:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe", "", true), s("VALORANT"));
        assert_eq!(id(r"D:\Epic Games\RocketLeague\Binaries\Win64\RocketLeague.exe", "", false), s("RocketLeague"));
        assert_eq!(id(r"C:\j\bin\javaw.exe", "Minecraft 1.21.1", false), s("Minecraft"));
        assert_eq!(id(r"C:\Truc\Palworld-Win64-Shipping.exe", "", true), s("Palworld"));
    }

    #[test]
    fn ignore_le_reste() {
        assert_eq!(id(r"C:\Program Files\Google\Chrome\chrome.exe", "", true), None);
        assert_eq!(id(r"C:\j\bin\javaw.exe", "Éditeur", true), None);
        assert_eq!(id(r"C:\Truc\outil.exe", "", false), None);
        assert_eq!(id(r"E:\Riot Games\Riot Client\Autre.exe", "", false), None);
        assert_eq!(id(r"D:\Epic Games\Launcher\x\Autre.exe", "", true), None);
    }

    #[test]
    fn noms_de_dossier_valides() {
        assert_eq!(sanitize("NieR:Automata™"), "NieR Automata");
        assert_eq!(sanitize("  R.E.P.O. "), "R.E.P.O");
        assert_eq!(sanitize("???"), DESKTOP);
        assert_eq!(sanitize("con"), "con_");
    }
}
