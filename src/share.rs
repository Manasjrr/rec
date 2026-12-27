//! Partage par lien : envoie un clip au site de rec, et retient de quoi reprendre ou effacer
//! chaque lien. Rien ne part sans que l'utilisateur l'ait demandé.
use crate::config::home;
use crate::http::{Fail, Request};
use crate::win::log;
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

const SITE: &str = "https://rec.arthurtheard.com";
const STOPPED: &str = "Envoi annulé";

/// Développement seulement : `REC_PARTAGE` désigne un serveur sur ce PC.
fn site() -> String {
    #[cfg(debug_assertions)]
    if let Ok(u) = std::env::var("REC_PARTAGE") {
        return u;
    }
    SITE.into()
}

/// Un clip en ligne.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub id: String,
    pub url: String,
    /// Donnée une seule fois par le site : elle seule permet de couper ou d'effacer.
    key: String,
    pub clip: PathBuf,
    pub game: String,
    /// `AAAA-MM-JJ`, jour du clip.
    pub date: String,
}

impl Link {
    /// Page du clip, avec les droits de son auteur. Après le `#`, la clé n'est pas envoyée au site.
    pub fn owner_url(&self) -> String {
        format!("{}#cle={}", self.url, self.key)
    }
}

/// Les liens sont relus et réécrits d'un bloc.
static FILE: Mutex<()> = Mutex::new(());

fn path() -> PathBuf {
    home().join("partages.json")
}

/// Un partage a déjà été fait : inutile de réexpliquer.
pub fn known() -> bool {
    path().exists()
}

pub fn links() -> Vec<Link> {
    let _l = FILE.lock().unwrap();
    read().unwrap_or_default()
}

fn read() -> std::io::Result<Vec<Link>> {
    let b = match std::fs::read(path()) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    Ok(serde_json::from_slice(&b).unwrap_or_else(|e| {
        log(format!("liens illisibles, gardés à côté : {e}"));
        let _ = std::fs::rename(path(), home().join("partages.json.illisible"));
        Vec::new()
    }))
}

/// Un fichier tenu un instant par un antivirus ne doit pas faire perdre les liens.
fn change(f: impl Fn(&mut Vec<Link>)) -> std::io::Result<()> {
    let _l = FILE.lock().unwrap();
    let once = || {
        let mut all = read()?;
        f(&mut all);
        let tmp = home().join("partages.json.tmp");
        let mut o = std::fs::File::create(&tmp)?;
        o.write_all(&serde_json::to_vec_pretty(&all)?)?;
        o.sync_all()?;
        drop(o);
        std::fs::rename(tmp, path())
    };
    let mut r = once();
    for _ in 0..40 {
        if r.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        r = once();
    }
    r
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    id: String,
    lien: String,
    cle: String,
    erreur: String,
}

fn offline(e: Fail) -> String {
    log(format!("partage : {e:?}"));
    "Le site de rec ne répond pas. Vérifie ta connexion et réessaie.".into()
}

/// Réponse du site, ou son explication en cas de refus.
fn finish(r: &Request) -> Result<Answer, (u32, String)> {
    let read = || {
        let code = r.answer()?;
        let (mut out, mut buf) = (Vec::new(), [0u8; 4096]);
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 || out.len() > 64 << 10 {
                return Ok((code, out));
            }
            out.extend_from_slice(&buf[..n]);
        }
    };
    let (code, body) = read().map_err(|e| (0, offline(e)))?;
    let a = serde_json::from_slice::<Answer>(&body).ok();
    match (code, a) {
        (200..=299, Some(a)) => Ok(a),
        (_, Some(a)) if !a.erreur.is_empty() => Err((code, a.erreur)),
        _ => Err((code, format!("Le site de rec a répondu par une erreur ({code})."))),
    }
}

/// Texte quelconque dans un en-tête.
fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Met un clip en ligne et retient son lien. `progress` reçoit la part faite, en pour cent.
pub fn send(clip: &Path, game: &str, date: &str, stop: &AtomicBool, progress: impl FnMut(u32)) -> Result<Link, String> {
    // Le PC ne s'endort pas au milieu d'un envoi. L'écran, lui, peut s'éteindre.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let sent = upload(&site(), clip, game, date, stop, progress);
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    let link = sent?;
    change(|all| all.push(link.clone())).map_err(|e| {
        log(format!("lien non retenu : {e}"));
        // Sans sa clé, il resterait en ligne sans que personne puisse l'effacer.
        let _ = delete(&site(), &link);
        "Windows refuse d'écrire dans le dossier de rec. Rien n'a été mis en ligne.".to_string()
    })?;
    Ok(link)
}

fn upload(site: &str, clip: &Path, game: &str, date: &str, stop: &AtomicBool, mut progress: impl FnMut(u32)) -> Result<Link, String> {
    let gone = |e: std::io::Error| {
        log(format!("partage : {e}"));
        "Impossible de lire ce clip.".to_string()
    };
    let mut f = std::fs::File::open(clip).map_err(gone)?;
    let size = f.metadata().map_err(gone)?.len();
    // Le site dit non tout de suite, plutôt qu'après des minutes d'envoi.
    let room = || {
        let ask = Request::new("GET", &format!("{site}/api/place?taille={size}")).map_err(|e| (0, offline(e)))?;
        ask.send(0).map_err(|e| (0, offline(e)))?;
        finish(&ask)
    };
    room().map_err(|e| e.1)?;
    let total = u32::try_from(size).map_err(|_| "Ce clip est trop gros pour être partagé.")?;

    let r = Request::new("POST", &format!("{site}/api/clips")).map_err(offline)?;
    let cut = |e| {
        offline(e);
        "L'envoi a été coupé. Vérifie ta connexion et réessaie.".to_string()
    };
    r.patience(60_000).map_err(cut)?;
    r.header("Content-Type", "video/mp4").map_err(cut)?;
    r.header("X-Nom", &encode(game)).map_err(cut)?;
    r.send(total).map_err(cut)?;
    let (mut buf, mut done) = (vec![0u8; 128 << 10], 0u64);
    while done < size {
        if stop.load(Relaxed) {
            return Err(STOPPED.into());
        }
        let want = buf.len().min((size - done) as usize);
        let n = f.read(&mut buf[..want]).map_err(gone)?;
        if n == 0 {
            return Err("Ce clip a changé pendant l'envoi. Réessaie.".into());
        }
        r.write(&buf[..n]).map_err(|e| match room() {
            // Le site a coupé exprès : il dit pourquoi.
            Err((code, why)) if code > 0 => why,
            _ => cut(e),
        })?;
        done += n as u64;
        progress((done * 100 / size) as u32);
    }
    let a = finish(&r).map_err(|e| e.1)?;
    if a.id.is_empty() || a.cle.is_empty() || !a.lien.starts_with(site) {
        return Err("Le site de rec a répondu n'importe quoi.".into());
    }
    let link = Link { id: a.id, url: a.lien, key: a.cle, clip: clip.into(), game: game.into(), date: date.into() };
    if stop.load(Relaxed) {
        let _ = delete(site, &link);
        return Err(STOPPED.into());
    }
    Ok(link)
}

fn delete(site: &str, l: &Link) -> Result<(), String> {
    let r = Request::new("DELETE", &format!("{site}/api/clips/{}", l.id)).map_err(offline)?;
    r.header("Authorization", &format!("Bearer {}", l.key)).map_err(offline)?;
    r.send(0).map_err(offline)?;
    match finish(&r) {
        // Déjà parti : c'est ce qu'on voulait.
        Ok(_) | Err((404, _)) => Ok(()),
        Err(e) => Err(e.1),
    }
}

/// Le site ne connaît plus ce lien, qui est alors oublié. Dans le doute, il est gardé.
pub fn dead(l: &Link) -> bool {
    gone(&site(), l) && change(|all| all.retain(|x| x.id != l.id)).is_ok()
}

fn gone(site: &str, l: &Link) -> bool {
    let ask = || {
        let r = Request::new("HEAD", &format!("{site}/c/{}", l.id))?;
        r.send(0)?;
        r.answer()
    };
    ask().is_ok_and(|code| code == 404)
}

/// Efface un clip du site, puis oublie son lien.
pub fn remove(l: &Link) -> Result<(), String> {
    delete(&site(), l)?;
    change(|all| all.retain(|x| x.id != l.id)).map_err(|e| format!("Lien effacé, mais rec ne peut pas le noter : {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Faux site : répond à chaque demande par la ligne suivante, et rend ce qu'il a reçu.
    fn fake(answers: Vec<(u32, String)>) -> (String, std::thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let here = url.clone();
        let t = std::thread::spawn(move || {
            let one = |(code, body): (u32, String)| {
                let mut s = BufReader::new(l.accept().unwrap().0);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    s.read_line(&mut head).unwrap();
                }
                let n = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok()).unwrap_or(0);
                let mut got = vec![0; n];
                s.read_exact(&mut got).unwrap();
                let body = body.replace("SITE", &here);
                let r = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                s.get_mut().write_all(r.as_bytes()).unwrap();
                (head, got)
            };
            answers.into_iter().map(one).collect()
        });
        (url, t)
    }

    fn clip(name: &str) -> (PathBuf, Vec<u8>) {
        let p = std::env::temp_dir().join(format!("rec-partage-{name}-{}.mp4", std::process::id()));
        let d: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&p, &d).unwrap();
        (p, d)
    }

    #[test]
    fn envoie_le_clip_entier_puis_l_efface() {
        let (p, d) = clip("entier");
        let ok = |s: &str| (200, s.to_string());
        let (site, t) = fake(vec![ok("{}"), ok(r#"{"id":"abc","lien":"SITE/c/abc","cle":"secret","jours":30}"#), (404, "{}".into())]);
        let mut seen = 0;
        let l = upload(&site, &p, "Hadès II", "2026-12-27", &AtomicBool::new(false), |x| seen = x).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!((seen, l.url.as_str(), l.owner_url()), (100, &*format!("{site}/c/abc"), format!("{site}/c/abc#cle=secret")));
        assert_eq!(delete(&site, &l), Ok(()));
        let got = t.join().unwrap();
        assert!(got[0].0.starts_with("GET /api/place?taille=300000 "));
        assert!(got[1].0.starts_with("POST /api/clips ") && got[1].0.contains("X-Nom: Had%C3%A8s%20II\r\n"));
        assert!(got[1].1 == d);
        // Un lien expiré se reconnaît ; un site en panne ou absent ne fait rien oublier.
        let (site, t) = fake(vec![(404, "".into()), (200, "".into()), (502, "".into())]);
        assert_eq!([(); 3].map(|_| gone(&site, &l)), [true, false, false]);
        assert!(t.join().unwrap()[0].0.starts_with("HEAD /c/abc "));
        assert!(!gone(&site, &l));
        assert!(got[2].0.starts_with("DELETE /api/clips/abc ") && got[2].0.contains("Authorization: Bearer secret\r\n"));
    }

    #[test]
    fn dit_pourquoi_le_site_refuse() {
        let (p, _) = clip("refus");
        let go = |site: &str, stop| upload(site, &p, "Rust", "2026-12-27", &AtomicBool::new(stop), |_| {});
        let (site, t) = fake(vec![(413, r#"{"erreur":"Trop gros."}"#.into()), (502, "<html>".into())]);
        assert_eq!(go(&site, false), Err("Trop gros.".into()));
        assert!(go(&site, false).unwrap_err().contains("502"));
        t.join().unwrap();
        // Plus personne à cette adresse.
        assert!(go(&site, false).unwrap_err().contains("ne répond pas"));
        std::fs::remove_file(&p).unwrap();
        assert!(go(&site, false).unwrap_err().contains("lire"));
    }
}
