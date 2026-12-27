//! Mise à jour : demande à GitHub la dernière version, la télécharge, la vérifie et
//! remplace le programme. Rien n'est installé sans que l'utilisateur l'ait demandé.
use crate::http::{Fail, Request};
use crate::win::log;
use crate::{ipc, win};
use serde::Deserialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Page des versions, pour une installation à la main.
pub const PAGE: &str = "https://github.com/Manasjrr/rec/releases/latest";
const API: &str = "https://api.github.com/repos/Manasjrr/rec/releases/latest";
const FILES: &str = "https://github.com/Manasjrr/rec/releases/download/";
const NAMES: [&str; 1] = ["rec.exe"];
/// La fenêtre, à part jusqu'à la version 0.2.2.
const OLD_UI: &str = "rec-ui.exe";
/// Bien plus que la taille du programme : borne une réponse anormale.
const BIGGEST: u64 = 64 << 20;

/// Développement seulement : `REC_MAJ` désigne un faux serveur sur ce PC.
fn source() -> (String, String) {
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("REC_MAJ") {
        return (format!("{u}/latest"), format!("{u}/"));
    }
    (API.into(), FILES.into())
}

#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    /// `sha256:…`, calculé par GitHub à la réception du fichier.
    digest: Option<String>,
    browser_download_url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    files: Vec<Remote>,
}

#[derive(Clone, Debug, PartialEq)]
struct Remote {
    name: &'static str,
    url: String,
    size: u64,
    sha256: String,
}

/// Nouveautés de cette version-ci.
pub const NOTES: &str = include_str!("../docs/NOUVEAUTES.md");

/// Les nouveautés d'une version, une par ligne : la liste qui ouvre ses notes. Dans chacune, les
/// morceaux d'indice impair étaient en gras.
pub fn changes(notes: &str) -> Vec<Vec<String>> {
    let lines = notes.lines().map(str::trim).skip_while(|l| !l.starts_with("- "));
    let list = lines.take_while(|l| l.starts_with("- ")).take(12);
    list.map(|l| l[2..].chars().take(400).collect::<String>().split("**").map(plain).collect()).collect()
}

/// Texte sans adresses ni signes de mise en forme : `[ici](https://…)` devient `ici`.
fn plain(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some((before, name, after)) = rest.split_once("](").and_then(|(a, b)| {
        let (before, name) = a.rsplit_once('[')?;
        Some((before, name, b.split_once(')')?.1))
    }) {
        out += before;
        out += name;
        rest = after;
    }
    (out + rest).replace('`', "")
}

fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut p = v.trim_start_matches('v').split('.').map(|x| x.parse().ok());
    let n = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(n)
}

/// Version proposée par la réponse de GitHub, si elle est plus récente et complète.
fn parse(json: &[u8], current: &str, files: &str) -> Result<Option<Release>, String> {
    let a: Answer = serde_json::from_slice(json).map_err(|_| "réponse de GitHub illisible")?;
    let read = |v| numbers(v).ok_or("numéro de version illisible");
    if read(&a.tag_name)? <= read(current)? {
        return Ok(None);
    }
    let find = |name: &'static str| {
        let f = a.assets.iter().find(|x| x.name == name)?;
        let sha256 = f.digest.as_deref()?.strip_prefix("sha256:")?.to_lowercase();
        let sane = sha256.len() == 64 && f.size <= BIGGEST && f.browser_download_url.starts_with(files);
        sane.then(|| Remote { name, url: f.browser_download_url.clone(), size: f.size, sha256 })
    };
    let files = NAMES.map(find).into_iter().collect::<Option<Vec<_>>>().ok_or("cette version est incomplète")?;
    Ok(Some(Release { version: a.tag_name.trim_start_matches('v').into(), notes: a.body.unwrap_or_default(), files }))
}

fn offline(e: Fail) -> String {
    match e {
        Fail::Address => "adresse refusée".into(),
        Fail::Network(e) => {
            log(format!("mise à jour : {e}"));
            "GitHub ne répond pas. Vérifie ta connexion et réessaie.".into()
        }
    }
}

/// Lit une adresse, `limit` octets au plus. Rien si elle n'existe pas (404).
fn get(url: &str, limit: u64, mut progress: impl FnMut(u64)) -> Result<Option<Vec<u8>>, String> {
    let r = Request::new("GET", url).map_err(offline)?;
    r.send(0).map_err(offline)?;
    match r.answer().map_err(offline)? {
        200 => {}
        404 => return Ok(None),
        403 | 429 => return Err("GitHub demande d'attendre un peu. Réessaie dans une heure.".into()),
        c => return Err(format!("GitHub a répondu par une erreur ({c}).")),
    }
    let (mut out, mut buf) = (Vec::new(), vec![0u8; 64 << 10]);
    loop {
        let n = r.read(&mut buf).map_err(offline)?;
        if n == 0 {
            return Ok(Some(out));
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > limit {
            return Err("fichier plus gros que prévu".into());
        }
        progress(out.len() as u64);
    }
}

fn sha256(d: &[u8]) -> String {
    let mut h = [0u8; 32];
    let ok = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, d, &mut h) }.is_ok();
    if ok { h.iter().map(|b| format!("{b:02x}")).collect() } else { String::new() }
}

/// Version plus récente, s'il y en a une.
pub fn check() -> Result<Option<Release>, String> {
    let (api, files) = source();
    match get(&api, 1 << 20, |_| {})? {
        Some(json) => parse(&json, VERSION, &files).inspect_err(|e| log(format!("mise à jour : {e}"))),
        None => Ok(None),
    }
}

fn folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// Le programme en place, une fois la mise à jour installée.
pub fn program() -> PathBuf {
    folder().join(NAMES[0])
}

/// Jusqu'à la 0.2.2, rec réclame aussi un `rec-ui.exe` pour se mettre à jour, puis le lance. Il
/// reçoit une copie de ce programme, qui passe la main à `rec.exe` avant d'être effacée.
pub fn hand_over() -> bool {
    let named = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.eq_ignore_ascii_case(OLD_UI)));
    if named != Some(true) || !program().exists() {
        return false;
    }
    let mut c = std::process::Command::new(program());
    if std::env::args().len() > 1 {
        c.arg(crate::agent::UI).args(std::env::args_os().skip(1));
    }
    c.spawn().map_err(|e| log(format!("rec.exe ne se lance pas : {e}"))).is_ok()
}

/// Télécharge et vérifie le programme à côté de celui en place, sans y toucher.
/// `progress` reçoit la part faite, en pour cent.
pub fn download(r: &Release, mut progress: impl FnMut(u32)) -> Result<(), String> {
    let total: u64 = r.files.iter().map(|f| f.size).sum();
    let mut before = 0;
    for f in &r.files {
        let d = get(&f.url, f.size, |n| progress(((before + n) * 100 / total.max(1)) as u32))?.ok_or("fichier introuvable sur GitHub")?;
        if d.len() as u64 != f.size || sha256(&d) != f.sha256 {
            return Err("Le fichier reçu est abîmé. Rien n'a été changé, réessaie.".into());
        }
        // Sur le disque pour de bon avant l'échange : une coupure de courant ne doit pas
        // laisser un programme vide.
        let mut o = std::fs::File::create(folder().join(format!("{}.nouveau", f.name))).map_err(refused)?;
        o.write_all(&d).and_then(|_| o.sync_all()).map_err(refused)?;
        before += f.size;
    }
    Ok(())
}

fn refused(e: std::io::Error) -> String {
    log(format!("mise à jour : {e}"));
    "Windows refuse d'écrire dans le dossier de rec. Installe la nouvelle version à la main.".into()
}

/// Renomme, en laissant une seconde à l'antivirus qui examine un fichier tout neuf.
fn rename(from: PathBuf, to: PathBuf) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(&from, &to) {
            Err(e) if tries < 10 && e.kind() != std::io::ErrorKind::NotFound => tries += 1,
            r => return r,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Une coupure pendant l'échange a pu laisser un programme sous son nom de côté.
pub fn repair() {
    repair_in(&folder());
}

fn repair_in(dir: &Path) {
    for n in NAMES {
        let (exe, old) = (dir.join(n), dir.join(format!("{n}.ancien")));
        if !exe.exists() && old.exists() {
            log(format!("{n} remis en place après une mise à jour interrompue"));
            let _ = rename(old, exe);
        }
    }
}

/// Met les nouveaux programmes en place. Windows laisse renommer un programme ouvert, mais
/// pas le remplacer : les anciens sont mis de côté, et remis au moindre problème.
fn swap(dir: &Path) -> std::io::Result<()> {
    let at = |n: &str, end: &str| dir.join(format!("{n}{end}"));
    let mut done = Vec::new();
    let r = NAMES.iter().try_for_each(|n| {
        let _ = std::fs::remove_file(at(n, ".ancien"));
        if at(n, "").exists() {
            rename(at(n, ""), at(n, ".ancien"))?;
        }
        done.push(n);
        rename(at(n, ".nouveau"), at(n, ""))
    });
    if r.is_err() {
        for n in done {
            if let Err(e) = rename(at(n, ".ancien"), at(n, "")) {
                log(format!("mise à jour : {n} non remis en place : {e}"));
            }
        }
    }
    r
}

/// Arrête l'agent, change les programmes et le relance.
pub fn install() -> Result<(), String> {
    if ipc::status().is_some_and(|s| s.film_s.is_some()) {
        return Err("Arrête d'abord l'enregistrement en cours.".into());
    }
    let paused = ipc::status().is_some_and(|s| s.paused);
    let running = ipc::agent();
    if let Some(h) = running {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            const ADMIN: &str = "rec tourne en administrateur. Quitte-le depuis son icône près de l'horloge, puis réessaie.";
            let p = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).map_err(|_| ADMIN)?;
            // Un clip en cours d'écriture est terminé avant l'arrêt : une heure de vidéo sur
            // un disque lent demande plusieurs minutes, et l'arrêt ne s'annule pas.
            let sent = ipc::send(ipc::QUIT);
            let stopped = sent && WaitForSingleObject(p, 600_000) == WAIT_OBJECT_0;
            let _ = CloseHandle(p);
            if !sent {
                return Err(ADMIN.into());
            }
            if !stopped {
                return Err("rec ne s'est pas arrêté à temps. Réessaie.".into());
            }
        }
    }
    let r = swap(&folder()).map_err(refused);
    if running.is_some() {
        // Relancé même après un échec : c'est alors l'ancien, toujours en place.
        let _ = std::process::Command::new(program()).arg("--agent").spawn();
        if paused {
            pause_again();
        }
    }
    if r.is_ok() {
        win::log("mise à jour installée");
    }
    r
}

/// rec était en pause avant la mise à jour : il le reste.
fn pause_again() {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if let Some(s) = ipc::status() {
            if !s.paused {
                ipc::send(ipc::TOGGLE_PAUSE);
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Efface les restes d'une mise à jour. L'ancienne fenêtre peut mettre un instant à se fermer.
pub fn clean() {
    repair();
    let at = |n: &str, end: &str| folder().join(format!("{n}{end}"));
    for n in NAMES {
        let _ = std::fs::remove_file(at(n, ".nouveau"));
    }
    // L'ancien programme reste tant que le nouveau n'est pas en place.
    if !program().exists() {
        return;
    }
    // rec tient maintenant dans un seul fichier : la fenêtre à part s'en va aussi.
    let old = [at(NAMES[0], ".ancien"), at(OLD_UI, ""), at(OLD_UI, ".ancien"), at(OLD_UI, ".nouveau")];
    let left = || old.iter().filter(|p| p.exists() && std::fs::remove_file(p).is_err()).count();
    let until = Instant::now() + Duration::from_secs(20);
    while left() > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(tag: &str, url: &str, digest: &str) -> Vec<u8> {
        let f = |n| format!(r#"{{"name":"{n}","size":5,"digest":{digest},"browser_download_url":"{url}{tag}/{n}"}}"#);
        format!(r#"{{"tag_name":"{tag}","body":"Du neuf","assets":[{},{}]}}"#, f("autre.zip"), f("rec.exe")).into_bytes()
    }

    #[test]
    fn ne_propose_que_du_plus_recent_et_de_complet() {
        let hash = format!("\"sha256:{}\"", "A".repeat(64));
        let r = |tag, url, d: &str| parse(&json(tag, url, d), "0.9.2", FILES);
        let v = r("v0.10.0", FILES, &hash).unwrap().unwrap();
        assert_eq!((v.version.as_str(), v.files.len(), v.files[0].name), ("0.10.0", 1, "rec.exe"));
        assert_eq!(v.files[0].sha256, "a".repeat(64));
        assert_eq!(r("v0.9.2", FILES, &hash), Ok(None));
        assert_eq!(r("v0.9.1", FILES, &hash), Ok(None));
        assert!(r("v0.10.0", "https://ailleurs.example/", &hash).is_err());
        assert!(r("v0.10.0", FILES, "null").is_err());
        assert!(r("v0.10.0", FILES, "\"sha256:abc\"").is_err());
        assert!(r("beta", FILES, &hash).is_err());
        assert!(parse(b"<html>", "0.9.2", FILES).is_err());
    }

    /// `cargo test github -- --ignored --nocapture` : vraie connexion, avec redirection.
    #[test]
    #[ignore = "demande internet"]
    fn github_repond() {
        println!("{:?}", check());
        assert!(check().is_ok());
        assert!(get(PAGE, 4 << 20, |_| {}).unwrap().is_some_and(|d| d.len() > 1000));
        assert!(get(PAGE, 1000, |_| {}).is_err());
    }

    #[test]
    fn nouveautes_lisibles() {
        let n = changes("Bonjour\n\n- **Un lien** : voir [la page](https://x.y/z) et `ça`.\r\n- Deux\n\n**Installer :** non\n- pas ça");
        assert_eq!(n, [vec!["".to_string(), "Un lien".into(), " : voir la page et ça.".into()], vec!["Deux".into()]]);
        assert!(changes("rien").is_empty() && changes("- [a](b").len() == 1);
        // Les notes de cette version se lisent dans la fenêtre.
        let mine = changes(NOTES);
        assert!(mine.len() >= 2 && mine.iter().flatten().all(|s| !s.contains(['*', '[', '`'])), "{mine:?}");
    }

    #[test]
    fn empreinte_connue() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn echange_complet_ou_pas_du_tout() {
        let d = std::env::temp_dir().join(format!("rec-maj-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |n: &str, s: &str| std::fs::write(d.join(n), s).unwrap();
        let read = |n: &str| std::fs::read_to_string(d.join(n)).unwrap_or_default();
        put("rec.exe", "vieux");
        // Le nouveau fichier manque : l'ancien revient en place.
        assert!(swap(&d).is_err());
        assert_eq!(read("rec.exe"), "vieux");
        put("rec.exe.nouveau", "neuf");
        swap(&d).unwrap();
        assert_eq!((read("rec.exe"), read("rec.exe.ancien")), ("neuf".into(), "vieux".into()));
        // Coupure entre deux renommages : le programme mis de côté revient.
        std::fs::remove_file(d.join("rec.exe")).unwrap();
        repair_in(&d);
        assert_eq!(read("rec.exe"), "vieux");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
