//! Bibliothèque de clips : lecture du dossier, miniatures et actions sur les fichiers.
use crate::win::wide;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub path: PathBuf,
    pub game: String,
    /// `AAAA-MM-JJ`, nom du dossier.
    pub date: String,
    /// `HH:MM`, tiré du nom de fichier.
    pub time: String,
    pub size: u64,
    pub modified: SystemTime,
    pub duration: Option<f64>,
}

/// Mémorise les durées pour ne rouvrir que les fichiers nouveaux.
#[derive(Default)]
pub struct Scanner(HashMap<PathBuf, (SystemTime, Option<f64>)>);

fn dirs(p: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    std::fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
}

pub fn is_date(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

/// Heure inscrite dans `<jeu>_<date>_<HH-MM-SS>[_n]`.
pub fn time_of(stem: &str, date: &str) -> String {
    stem.rfind(date)
        .and_then(|i| stem.get(i + date.len() + 1..i + date.len() + 6))
        // Un clip renommé peut avoir n'importe quoi après sa date.
        .filter(|t| t.bytes().enumerate().all(|(i, b)| if i == 2 { b == b'-' } else { b.is_ascii_digit() }))
        .map(|t| t.replace('-', ":"))
        .unwrap_or_default()
}

impl Scanner {
    /// Parcourt `<racine>\<jeu>\<date>\*.mp4`, du plus récent au plus ancien.
    pub fn scan(&mut self, root: &Path) -> Vec<Clip> {
        let mut out = Vec::new();
        // Seuls les fichiers revus restent en mémoire.
        let known = std::mem::take(&mut self.0);
        for (game, gdir) in dirs(root) {
            for (date, ddir) in dirs(&gdir).filter(|d| is_date(&d.0)) {
                for f in std::fs::read_dir(ddir).into_iter().flatten().flatten() {
                    let path = f.path();
                    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
                        continue;
                    }
                    let Ok(m) = f.metadata() else { continue };
                    let modified = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    let duration = match known.get(&path) {
                        Some((t, d)) if *t == modified => Ok(*d),
                        _ => match crate::mp4::read_duration(&path) {
                            Ok(d) => Ok(Some(d)),
                            Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::UnexpectedEof) => Ok(None),
                            // Fichier tenu un instant : la prochaine lecture réessaiera.
                            Err(e) => Err(e),
                        },
                    };
                    if let Ok(d) = duration {
                        self.0.insert(path.clone(), (modified, d));
                    }
                    let duration = duration.unwrap_or_default();
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                    let time = time_of(&stem, &date);
                    out.push(Clip { game: game.clone(), date: date.clone(), time, size: m.len(), modified, duration, path });
                }
            }
        }
        out.sort_by(|a, b| (&b.date, b.modified).cmp(&(&a.date, a.modified)));
        out
    }
}

pub fn com_init() {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
}

/// Miniature 16:9 fournie par Windows, en RGBA, large d'au moins `width` si possible.
pub fn thumbnail(path: &Path, width: i32) -> Option<([usize; 2], Vec<u8>)> {
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bmp = item.GetImage(SIZE { cx: width, cy: width * 9 / 16 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut b = BITMAP::default();
        GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some((&raw mut b).cast()));
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        let mut px = vec![0u8; (w * h * 4) as usize];
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let dc = GetDC(None);
        let n = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if n == 0 {
            return None;
        }
        px.chunks_exact_mut(4).for_each(|p| {
            p.swap(0, 2);
            p[3] = 255;
        });
        Some(([w as usize, h as usize], px))
    }
}

/// Ouvre un clip dans le lecteur par défaut, ou un dossier dans l'explorateur.
pub fn open(path: &Path) -> bool {
    let p = wide(path);
    let r = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL) };
    r.0 as usize > 32
}

/// Affiche le dossier avec le fichier sélectionné.
pub fn reveal(path: &Path) -> Result<()> {
    unsafe {
        let mut id: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path), None, &mut id, 0, None)?;
        let r = SHOpenFolderAndSelectItems(id, None, 0);
        CoTaskMemFree(Some(id as _));
        r
    }
}

/// Au-delà de 259 caractères, Windows efface pour de bon ce qu'on lui demande de mettre à la corbeille.
pub fn too_deep(path: &Path) -> bool {
    wide(path).len() > 260
}

/// Met à la corbeille. Windows prévient si le disque n'en a pas ; `None` si l'utilisateur
/// renonce alors.
pub fn recycle(path: &Path) -> Option<bool> {
    if too_deep(path) {
        return Some(false);
    }
    let mut from = wide(path);
    from.push(0); // liste terminée par deux zéros
    let mut op = SHFILEOPSTRUCTW {
        hwnd: unsafe { GetActiveWindow() },
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r == ERROR_CANCELLED.0 as i32 || op.fAnyOperationsAborted.as_bool() { None } else { Some(r == 0) }
}

/// Demande un dossier, devant la fenêtre `owner`. Bloque jusqu'à la réponse : à lancer dans son propre fil.
pub fn pick_folder(start: &Path, owner: Option<HWND>) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None) {
            let _ = d.SetFolder(&i);
        }
        // Appel direct : passer par `cast::<IModalWindow>()` fait planter comdlg32.
        d.Show(owner).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        s.map(PathBuf::from)
    }
}

/// Même demande sans bloquer : `done` reçoit la réponse dans un autre fil.
/// À appeler depuis le fil de la fenêtre, qui reste inactive pendant le choix.
pub fn ask_folder(start: PathBuf, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let owner = unsafe { GetActiveWindow() }.0 as usize;
    std::thread::spawn(move || {
        com_init();
        done(pick_folder(&start, (owner != 0).then_some(HWND(owner as _))));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jamais_efface_pour_de_bon() {
        assert!(!too_deep(Path::new(&format!(r"C:\{}", "a".repeat(256)))));
        let long = format!(r"C:\{}", "a".repeat(257));
        assert!(too_deep(Path::new(&long)) && recycle(Path::new(&long)) == Some(false));
    }

    #[test]
    fn lit_l_arborescence() {
        assert!(is_date("2026-12-23") && !is_date("2026-12-2a") && !is_date("captures"));
        assert_eq!(time_of("R.E.P.O_2026-12-23_14-43-51_2", "2026-12-23"), "14:43");
        assert_eq!(time_of("autre", "2026-12-23"), "");
        assert_eq!(time_of("2026-12-23 super kill", "2026-12-23"), "");
        let root = std::env::temp_dir().join(format!("rec-lib-{}", std::process::id()));
        for (g, d, h) in [("Rust", "2026-12-22", "10-00-00"), ("Hades", "2026-12-23", "09-30-00")] {
            let dir = root.join(g).join(d);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{g}_{d}_{h}.mp4")), b"x").unwrap();
            std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        }
        let c = Scanner::default().scan(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let v: Vec<_> = c.iter().map(|c| (c.game.as_str(), c.time.as_str())).collect();
        assert_eq!(v, [("Hades", "09:30"), ("Rust", "10:00")]);
    }
}
