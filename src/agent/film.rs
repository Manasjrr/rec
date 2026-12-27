//! Film : tout ce qui se passe entre deux appuis, écrit au fur et à mesure.
//!
//! Rien n'est encodé en plus : les paquets sont recopiés depuis les tampons des clips,
//! qui donnent aussi le temps d'absorber un disque lent. L'index du MP4 s'écrit à la fin ;
//! un journal à côté permet de terminer le film après un plantage.
use super::audio::{self, BITRATE, FRAME, RATE};
use super::clip::{audio_from, video_kind, Place};
use super::{Shared, VideoInfo};
use crate::mp4::{self, Chunk, Kind, Sample, Track, VideoCodec};
use crate::ring::{self, Meta, Ring};
use crate::win::{self, now};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};

/// Place toujours laissée sur le disque : le film s'arrête avant.
const KEEP_FREE: u64 = 1 << 30;
/// Au-delà, les positions du son ne tiendraient plus sur 32 bits : un autre film prend la suite.
const LONGEST: i64 = 24 * 3600;
/// Sur un disque limité à 4 Go par fichier, un autre film prend la suite avant.
const FAT_MOST: u64 = 3_900_000_000;
const PREFIX: &str = "rec-film-";
const KEY: u32 = 1 << 31;
/// Dans le journal, annonce le nom du jeu au lieu d'un groupe de paquets.
const GAME: u32 = u32::MAX;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum End {
    /// Arrêt demandé.
    Asked,
    /// La capture s'est interrompue (veille, réglages changés).
    Capture,
    DiskFull,
    /// Le disque a refusé une écriture ou une lecture.
    Broken,
}

/// Ce qu'il faut savoir pour terminer un film sans l'agent qui l'a commencé.
#[derive(Serialize, Deserialize)]
struct Head {
    width: u32,
    height: u32,
    codec: VideoCodec,
    fps: u32,
    tracks: usize,
    created: u64,
    game: String,
    date: String,
    clock: String,
}

/// Paquets écrits : pour chacun, sa place dans le temps, puis sa taille et `KEY`.
#[derive(Default)]
struct Index {
    packets: Vec<Vec<(u32, u32)>>,
    chunks: Vec<Chunk>,
    offsets: Vec<u64>,
    end: u64,
}

impl Index {
    fn new(tracks: usize) -> Self {
        Self { packets: vec![Vec::new(); tracks], end: mp4::open_header().len() as u64, ..Default::default() }
    }

    fn add(&mut self, track: usize, packets: &[(u32, u32)]) {
        self.chunks.push(Chunk { track, first: self.packets[track].len(), count: packets.len() });
        self.offsets.push(self.end);
        self.end += packets.iter().map(|p| (p.1 & !KEY) as u64).sum::<u64>();
        self.packets[track].extend(packets);
    }

    /// Oublie le dernier groupe.
    fn drop_last(&mut self) {
        if let (Some(c), Some(at)) = (self.chunks.pop(), self.offsets.pop()) {
            self.packets[c.track].truncate(c.first);
            self.end = at;
        }
    }

    /// Écrit l'index du MP4 et rend la durée du film.
    fn close(mut self, f: &mut File, h: &Head) -> io::Result<f64> {
        let mut tracks = Vec::new();
        for (i, p) in self.packets.iter().enumerate() {
            let (kind, timescale, unit, last) = if i == 0 {
                (Kind::Video { width: h.width, height: h.height, codec: h.codec.clone() }, h.fps * 512, 512, 1)
            } else {
                (Kind::Audio { bitrate: BITRATE }, RATE as u32, 1, FRAME as u32)
            };
            let next = p.iter().skip(1).map(|p| Some(p.0)).chain([None]);
            let samples = p.iter().zip(next).map(|(p, n)| Sample {
                size: p.1 & !KEY,
                duration: n.map_or(last, |n| n - p.0) * unit,
                key: p.1 & KEY != 0,
            });
            tracks.push(Track { kind, timescale, samples: samples.collect() });
        }
        let Some(last) = self.packets[0].last() else {
            return Err(io::Error::other("aucune image"));
        };
        let seconds = (last.0 + 1) as f64 / h.fps as f64;
        // Une piste restée vide n'aurait pas sa place dans le fichier.
        let kept: Vec<usize> = (0..tracks.len()).filter(|i| !tracks[*i].samples.is_empty()).collect();
        self.chunks.iter_mut().for_each(|c| c.track = kept.iter().position(|k| *k == c.track).unwrap());
        tracks.retain(|t| !t.samples.is_empty());
        mp4::close(f, self.end, &tracks, &self.chunks, &self.offsets, h.created)?;
        Ok(seconds)
    }
}

/// Fichiers d'un film en cours : les données et leur journal.
struct Files {
    data: BufWriter<File>,
    log: BufWriter<File>,
    tmp: PathBuf,
    head: Head,
    index: Index,
}

/// Fichier que les autres programmes peuvent lire, mais ni effacer ni déplacer tant qu'il s'écrit.
fn guarded(path: &Path) -> io::Result<File> {
    File::options().write(true).create_new(true).share_mode(1).open(path)
}

fn journal(tmp: &Path) -> PathBuf {
    tmp.with_extension("idx")
}

impl Files {
    fn create(root: &Path, info: &VideoInfo, fps: u32, tracks: usize, game: String) -> io::Result<Self> {
        let Kind::Video { width, height, codec } = video_kind(info) else { unreachable!() };
        let t = win::local_time();
        let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let head = Head { width, height, codec, fps, tracks, created, game, date: t.date(), clock: t.clock("-") };
        std::fs::create_dir_all(root)?;
        let tmp = root.join(format!("{PREFIX}{}_{}-{}.tmp", head.date, head.clock, now()));
        let mut data = BufWriter::with_capacity(1 << 20, guarded(&tmp)?);
        data.write_all(&mp4::open_header())?;
        let start = || -> io::Result<BufWriter<File>> {
            let mut log = BufWriter::new(guarded(&journal(&tmp))?);
            log.write_all(&serde_json::to_vec(&head)?)?;
            log.write_all(b"\n")?;
            log.flush()?;
            Ok(log)
        };
        match start() {
            Ok(log) => Ok(Self { data, log, tmp, index: Index::new(tracks), head }),
            Err(e) => {
                drop(data);
                discard(&tmp);
                Err(e)
            }
        }
    }

    /// Le jeu le plus présent a changé : le journal le sait aussi, en cas de plantage.
    fn set_game(&mut self, name: String) -> io::Result<()> {
        if self.head.game != name {
            for v in [GAME, name.len() as u32] {
                self.log.write_all(&v.to_le_bytes())?;
            }
            self.log.write_all(name.as_bytes())?;
            self.head.game = name;
        }
        Ok(())
    }

    fn write(&mut self, track: usize, packets: &[(u32, u32)], bytes: &[u8]) -> io::Result<()> {
        if packets.is_empty() {
            return Ok(());
        }
        self.data.write_all(bytes)?;
        self.index.add(track, packets);
        for v in [track as u32, packets.len() as u32] {
            self.log.write_all(&v.to_le_bytes())?;
        }
        for (t, s) in packets {
            self.log.write_all(&t.to_le_bytes())?;
            self.log.write_all(&s.to_le_bytes())?;
        }
        Ok(())
    }

    /// Les données d'abord : le journal ne parle jamais d'octets absents.
    fn flush(&mut self) -> io::Result<()> {
        self.data.flush()?;
        self.log.flush()
    }

    fn finish(mut self, root: &Path) -> io::Result<(PathBuf, f64)> {
        self.flush()?;
        let mut f = self.data.into_inner().map_err(|e| e.into_error())?;
        drop(self.log);
        if self.index.packets[0].is_empty() {
            drop(f);
            discard(&self.tmp);
            return Err(io::Error::other("aucune image"));
        }
        let s = self.index.close(&mut f, &self.head)?;
        // Sur le disque pour de bon avant d'effacer le journal, seul recours après une coupure.
        f.sync_all()?;
        drop(f);
        Ok((place(root, &self.tmp, &self.head)?, s))
    }
}

fn discard(tmp: &Path) {
    let _ = std::fs::remove_file(tmp);
    let _ = std::fs::remove_file(journal(tmp));
}

/// Range un film terminé avec les clips du même jeu.
fn place(root: &Path, tmp: &Path, h: &Head) -> io::Result<PathBuf> {
    let place = Place { root: root.into(), game: h.game.clone(), date: h.date.clone(), clock: h.clock.clone() };
    let path = place.take(tmp)?;
    let _ = std::fs::remove_file(journal(tmp));
    Ok(path)
}

/// Termine un film interrompu par un plantage ou une coupure de courant.
pub fn repair(root: &Path, tmp: &Path) -> io::Result<(PathBuf, f64)> {
    let begin = || -> io::Result<(BufReader<File>, Head)> {
        let mut log = BufReader::new(File::open(journal(tmp))?);
        let mut line = Vec::new();
        log.read_until(b'\n', &mut line)?;
        Ok((log, serde_json::from_slice(&line)?))
    };
    let (mut log, mut head) = begin().inspect_err(|_| {
        // Sans une seule image, ce n'est qu'un reste : inutile d'en reparler à chaque lancement.
        if std::fs::metadata(tmp).is_ok_and(|m| m.len() <= mp4::open_header().len() as u64) {
            discard(tmp);
        }
    })?;
    let mut f = File::options().read(true).write(true).open(tmp)?;
    let size = f.metadata()?.len();
    let mut index = Index::new(head.tracks);
    let word = |log: &mut BufReader<File>| {
        let mut b = [0; 4];
        log.read_exact(&mut b).ok().map(|_| u32::from_le_bytes(b))
    };
    // S'arrête au premier groupe incomplet.
    while let (Some(track), Some(n)) = (word(&mut log), word(&mut log)) {
        if track == GAME {
            let mut name = vec![0; n.min(1024) as usize];
            match log.read_exact(&mut name).ok().and_then(|_| String::from_utf8(name).ok()) {
                Some(name) => head.game = name,
                None => break,
            }
            continue;
        }
        let packets: Option<Vec<_>> = (0..n).map(|_| Some((word(&mut log)?, word(&mut log)?))).collect();
        let Some(p) = packets.filter(|_| (track as usize) < head.tracks && n > 0) else { break };
        let rising = p.windows(2).all(|w| w[0].0 < w[1].0)
            && index.packets[track as usize].last().is_none_or(|l| l.0 < p[0].0);
        if !rising || index.end + p.iter().map(|p| (p.1 & !KEY) as u64).sum::<u64>() > size {
            break;
        }
        index.add(track as usize, &p);
    }
    // Courant coupé : la fin du fichier peut n'être que des zéros, alors qu'aucun paquet ne
    // commence ainsi.
    let mut b = [0; 4];
    while index.offsets.last().is_some_and(|at| f.seek_read(&mut b, *at).is_ok_and(|n| n == 4 && b == [0; 4])) {
        index.drop_last();
    }
    if index.packets[0].is_empty() {
        // Coupé avant la première image : il n'y a rien à récupérer.
        drop((f, log));
        discard(tmp);
        return Err(io::Error::other("aucune image"));
    }
    f.set_len(index.end)?;
    let s = index.close(&mut f, &head)?;
    f.sync_all()?;
    drop(f);
    Ok((place(root, tmp, &head)?, s))
}

/// Films restés en plan, commencés avant l'instant `before`. Efface au passage les journaux
/// dont le film est déjà rangé.
pub fn leftovers(root: &Path, before: std::time::SystemTime) -> Vec<PathBuf> {
    let old = |end: &str| -> Vec<PathBuf> {
        let all = std::fs::read_dir(root).into_iter().flatten().flatten();
        all.filter(|f| f.file_name().to_str().is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(end)))
            .filter(|f| f.metadata().and_then(|m| m.created()).is_ok_and(|t| t < before))
            .map(|f| f.path())
            .collect()
    };
    for log in old(".idx") {
        if matches!(log.with_extension("tmp").try_exists(), Ok(false)) {
            let _ = std::fs::remove_file(log);
        }
    }
    old(".tmp")
}

/// Où en est la lecture d'un tampon.
struct Cursor {
    /// Fin du dernier paquet lu.
    at: u64,
    /// Instant du premier paquet : le zéro de la piste.
    zero: Option<i64>,
}

/// Recopie les paquets arrivés depuis la dernière fois, jusqu'à l'instant `to` exclu.
fn pull(track: usize, ring: &Mutex<Ring>, c: &mut Cursor, to: i64, out: &mut Files) -> io::Result<()> {
    let fresh: Vec<Meta> = ring.lock().unwrap().since(c.at).copied().take_while(|m| m.time < to).collect();
    let (mut bytes, mut list) = (Vec::new(), Vec::new());
    for m in &fresh {
        // Après un trou, l'image reste figée jusqu'à la prochaine image clé.
        if !m.follows(c.at) && !m.key {
            continue;
        }
        if !ring::read(ring, m, &mut bytes)? {
            continue;
        }
        let zero = *c.zero.get_or_insert(m.time);
        list.push(((m.time - zero) as u32, m.len | if m.key { KEY } else { 0 }));
        c.at = m.end();
        // Un rattrapage peut être gros : guère plus de 16 Mo à la fois en mémoire.
        if bytes.len() > 16 << 20 {
            out.write(track, &list, &bytes)?;
            (bytes, list) = (Vec::new(), Vec::new());
        }
    }
    out.write(track, &list, &bytes)
}

pub struct Film {
    /// Instant de l'arrêt demandé, 0 avant.
    stop: Arc<AtomicI64>,
    done: Arc<AtomicBool>,
    game: Arc<Mutex<String>>,
    thread: std::thread::JoinHandle<(Result<(PathBuf, f64), String>, End)>,
    pub since: i64,
}

impl Film {
    pub fn start(sh: Arc<Shared>, root: PathBuf, game: String) -> Self {
        let (stop, game) = (Arc::new(AtomicI64::new(0)), Arc::new(Mutex::new(game)));
        let since = now();
        let done = Arc::new(AtomicBool::new(false));
        let (s, g, d) = (stop.clone(), game.clone(), done.clone());
        let thread = std::thread::spawn(move || {
            // L'écran ne s'éteint pas tout seul pendant un film.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
            let mut end = End::Asked;
            let r = run(&sh, since, &s, &g, &root, &mut end).map_err(|e| e.to_string());
            d.store(true, Relaxed);
            crate::ipc::send(crate::ipc::FILM_DONE);
            (r, end)
        });
        Self { stop, done, game, thread, since }
    }

    pub fn seconds(&self) -> u32 {
        ((now() - self.since) / 10_000_000) as u32
    }

    /// Le jeu le plus présent décide du dossier où le film sera rangé.
    pub fn set_game(&self, g: String) {
        *self.game.lock().unwrap() = g;
    }

    pub fn ask_stop(&self) {
        let _ = self.stop.compare_exchange(0, now(), Relaxed, Relaxed);
        self.thread.thread().unpark();
    }

    /// Arrêt demandé : seule l'écriture de la fin reste à faire.
    pub fn stopping(&self) -> bool {
        self.stop.load(Relaxed) != 0
    }

    pub fn finished(&self) -> bool {
        self.done.load(Relaxed) || self.thread.is_finished()
    }

    pub fn join(self) -> (Result<(PathBuf, f64), String>, End) {
        self.thread.join().unwrap_or((Err("arrêt inattendu".into()), End::Capture))
    }
}

fn run(sh: &Shared, since: i64, stop: &AtomicI64, game: &Mutex<String>, root: &Path, end: &mut End) -> io::Result<(PathBuf, f64)> {
    let fps = sh.fps as i64;
    let frame = |t: i64| (t - sh.t0) * fps / 10_000_000;
    let ended = || (stop.load(Relaxed) != 0, sh.stop.load(Relaxed));
    // Dernière image clé avant l'appui, ou la première si la capture démarre à peine.
    let from = loop {
        let r = sh.video.lock().unwrap();
        let before = r.metas().rev().find(|m| m.key && m.time <= frame(since));
        let last = before.or_else(|| r.metas().find(|m| m.key)).copied();
        drop(r);
        if let (Some(m), Some(_)) = (last, sh.video_info.get()) {
            break m;
        }
        if ended() != (false, false) {
            *end = if ended().0 { End::Asked } else { End::Capture };
            return Err(io::Error::other("la capture n'avait pas encore démarré"));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if win::free_space(root).is_some_and(|f| f < KEEP_FREE * 2) {
        *end = End::DiskFull;
        return Err(io::Error::other("il reste moins de 2 Go sur le disque des clips"));
    }
    let info = sh.video_info.get().unwrap();
    let mut out = Files::create(root, info, sh.fps, 1 + sh.audio.len(), game.lock().unwrap().clone())?;
    let tmp = out.tmp.clone();
    match follow(sh, from, stop, game, root, &mut out) {
        Ok(e) => {
            *end = e;
            out.head.game = game.lock().unwrap().clone();
            // Index ou renommage refusé : les données et leur journal, eux, sont complets.
            out.finish(root).or_else(|e| {
                *end = End::Broken;
                repair(root, &tmp).map_err(|_| e)
            })
        }
        Err(e) => {
            // Ce qui est déjà écrit est gardé, comme après un plantage.
            *end = End::Broken;
            drop(out);
            repair(root, &tmp).map_err(|_| e)
        }
    }
}

/// Recopie les tampons dans le film, à partir de l'image `from`, jusqu'à son arrêt.
fn follow(sh: &Shared, from: Meta, stop: &AtomicI64, game: &Mutex<String>, root: &Path, out: &mut Files) -> io::Result<End> {
    let fps = sh.fps as i64;
    let mut video = Cursor { at: from.end() - from.len as u64, zero: None };
    let most = if win::small_files(root) { FAT_MOST } else { u64::MAX };
    let mut audio: Vec<Cursor> = sh.audio.iter().map(|_| Cursor { at: 0, zero: None }).collect();
    for n in 1u32.. {
        let (asked, dead) = (stop.load(Relaxed) != 0, sh.stop.load(Relaxed));
        if asked && !dead {
            // Laisse au son le temps de rattraper l'instant de l'appui.
            std::thread::sleep(Duration::from_millis(250));
            audio::wait_for(sh, stop.load(Relaxed));
        }
        let name = game.lock().unwrap().clone();
        out.set_game(name)?;
        let last = if asked { (stop.load(Relaxed) - sh.t0) * fps / 10_000_000 + 1 } else { i64::MAX };
        pull(0, &sh.video, &mut video, last, out)?;
        // Première image écrite, qui n'est pas `from` si le disque a trop tardé.
        let sound = audio_from(video.zero.unwrap_or(from.time), fps);
        // Le son ne dépasse pas l'image déjà écrite, pour que les deux finissent ensemble.
        let seen = out.index.packets[0].last().map_or(0, |p| video.zero.unwrap_or(0) + p.0 as i64 + 1);
        for (i, r) in sh.audio.iter().enumerate() {
            let c = &mut audio[i];
            if c.zero.is_none() {
                let first = r.lock().unwrap().metas().find(|m| m.time >= sound).copied();
                let Some(m) = first else { continue };
                c.at = m.end() - m.len as u64;
            }
            pull(i + 1, r, c, seen * RATE / fps, out)?;
        }
        out.flush()?;
        let full = n % 8 == 0 && win::free_space(root).is_some_and(|f| f < KEEP_FREE);
        let long = out.index.packets[0].last().is_some_and(|p| p.0 as i64 >= LONGEST * fps);
        // Il faut encore la place de l'index à la fin.
        let heavy = out.index.end >= most;
        if asked || dead || full || long || heavy {
            return Ok(if asked { End::Asked } else if full { End::DiskFull } else { End::Capture });
        }
        std::thread::park_timeout(Duration::from_millis(500));
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn film_en_cours_protege() {
        let p = dir("garde");
        let mut f = guarded(&p).unwrap();
        assert!(std::fs::remove_file(&p).is_err() && std::fs::rename(&p, p.with_extension("x")).is_err());
        f.write_all(b"x").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"x");
        drop(f);
        std::fs::remove_file(&p).unwrap();
        assert!(!win::small_files(&std::env::temp_dir()));
    }

    fn dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rec-film-{}-{name}", std::process::id()))
    }

    fn files(root: &Path) -> Files {
        std::fs::create_dir_all(root).unwrap();
        let info = VideoInfo { width: 64, height: 36, codec: VideoCodec::H264(vec![1, 2, 3]) };
        Files::create(root, &info, 60, 2, "Jeu".into()).unwrap()
    }

    /// Fichiers de travail encore présents à la racine.
    fn count(root: &Path) -> usize {
        std::fs::read_dir(root).unwrap().flatten().filter(|f| f.path().is_file()).count()
    }

    #[test]
    fn suit_les_tampons_et_saute_les_trous() {
        let root = dir("suit");
        let ring = Mutex::new(Ring::new(1_000));
        let mut f = files(&root);
        let mut c = Cursor { at: 0, zero: None };
        let push = |t: std::ops::Range<i64>| t.for_each(|i| ring.lock().unwrap().push(i, i % 10 == 0, &[&[i as u8; 10]]));
        push(100..150);
        pull(0, &ring, &mut c, 140, &mut f).unwrap();
        pull(0, &ring, &mut c, i64::MAX, &mut f).unwrap();
        // Le tampon fait plus d'un tour avant la lecture suivante : le début manque.
        push(150..283);
        pull(0, &ring, &mut c, i64::MAX, &mut f).unwrap();
        let t: Vec<u32> = f.index.packets[0].iter().map(|p| p.0 + 100).collect();
        assert_eq!(t[..50], (100..150).collect::<Vec<_>>());
        assert!(t[50] > 150 && t[50] % 10 == 0, "reprend sur une image clé");
        assert_eq!(t[50..], (t[50]..283).collect::<Vec<_>>());
        let (path, s) = f.finish(&root).unwrap();
        assert!((s - 183.0 / 60.0).abs() < 1e-9);
        assert!((mp4::read_duration(&path).unwrap() - s).abs() < 0.002);
        assert!(path.starts_with(root.join("Jeu")));
        assert_eq!(count(&root), 0, "fichiers de travail oubliés");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn film_interrompu_recupere() {
        let root = dir("coupe");
        let mut f = files(&root);
        for k in 0..20u32 {
            let v: Vec<_> = (0..30).map(|i| (k * 30 + i, 7 | if i == 0 { KEY } else { 0 })).collect();
            f.write(0, &v, &[k as u8; 210]).unwrap();
            f.write(1, &[(k * 1024, 5 | KEY)], &[k as u8; 5]).unwrap();
        }
        f.set_game("Autre jeu".into()).unwrap();
        // Groupes annoncés, mais jamais arrivés jusqu'au disque.
        f.write(0, &[(600, 50 | KEY)], &[0; 50]).unwrap();
        f.write(1, &[(20 * 1024, 5 | KEY)], &[0; 5]).unwrap();
        f.write(0, &[(601, 50)], &[9; 50]).unwrap();
        f.flush().unwrap();
        let tmp = f.tmp.clone();
        drop(f);
        // Coupure : le journal finit au milieu d'un groupe, les données en ont un peu trop.
        let log = std::fs::read(journal(&tmp)).unwrap();
        std::fs::write(journal(&tmp), &log[..log.len() - 9]).unwrap();
        File::options().append(true).open(&tmp).unwrap().write_all(&[0; 99]).unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(9);
        assert!(leftovers(&root, std::time::SystemTime::UNIX_EPOCH).is_empty(), "film en cours pris pour un reste");
        // Journal d'un film déjà rangé : effacé. Celui d'un film à récupérer reste.
        let orphan = root.join(format!("{PREFIX}seul.idx"));
        std::fs::write(&orphan, b"x").unwrap();
        assert_eq!(leftovers(&root, later), [tmp.clone()]);
        assert!(!orphan.exists() && journal(&tmp).exists());
        let (path, s) = repair(&root, &tmp).unwrap();
        assert_eq!(s, 10.0);
        assert_eq!(mp4::read_duration(&path).unwrap(), 10.0);
        assert!(path.starts_with(root.join("Autre jeu")));
        assert!(leftovers(&root, later).is_empty() && count(&root) == 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reste_sans_journal() {
        let root = dir("reste");
        std::fs::create_dir_all(&root).unwrap();
        let tmp = root.join("rec-film-x.tmp");
        std::fs::write(&tmp, b"").unwrap();
        assert!(repair(&root, &tmp).is_err() && !tmp.exists());
        // Des données sans journal ne sont pas à nous de les effacer.
        std::fs::write(&tmp, [7; 5000]).unwrap();
        assert!(repair(&root, &tmp).is_err() && tmp.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn film_coupe_avant_la_premiere_image() {
        let root = dir("rien");
        let mut f = files(&root);
        f.flush().unwrap();
        let tmp = f.tmp.clone();
        drop(f);
        assert!(repair(&root, &tmp).is_err());
        assert_eq!(count(&root), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn film_vide_ne_laisse_rien() {
        let root = dir("vide");
        assert!(files(&root).finish(&root).is_err());
        assert_eq!(count(&root), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
