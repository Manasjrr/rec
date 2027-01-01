//! Sauvegarde d'un clip : simple copie des paquets, sans réencodage.
use super::audio::{BITRATE, FRAME, RATE};
use super::Shared;
use crate::mp4::{self, Kind, Sample, Track};
use crate::ring::{self, Meta, Ring};
use crate::win;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Paquets vidéo à garder : de l'image clé précédant `from` jusqu'à `to`.
fn select(metas: &[Meta], from: i64, to: i64, max_gap: i64) -> Option<(usize, usize)> {
    let end = metas.iter().rposition(|m| m.time <= to)? + 1;
    // Ne traverse pas une interruption (mise en veille).
    let mut lo = end - 1;
    while lo > 0 && metas[lo].time - metas[lo - 1].time <= max_gap {
        lo -= 1;
    }
    let wanted = metas[lo..end].iter().rposition(|m| m.key && m.time <= from);
    let start = lo + wanted.or_else(|| metas[lo..end].iter().position(|m| m.key))?;
    Some((start, end))
}

/// Piste vidéo, sans ses images.
pub fn video_kind(info: &super::VideoInfo) -> Kind {
    Kind::Video { width: info.width, height: info.height, codec: info.codec.clone() }
}

/// Le son part au plus près du début de l'image : décalage maximal d'une demi-trame (11 ms).
pub fn audio_from(video: i64, fps: i64) -> i64 {
    video * RATE / fps - FRAME / 2
}

fn samples(metas: &[Meta], last: i64) -> Vec<Sample> {
    let next = metas.iter().skip(1).map(|m| m.time);
    metas
        .iter()
        .zip(next.map(Some).chain([None]))
        .map(|(m, n)| Sample {
            size: m.len,
            duration: n.map_or(last, |n| n - m.time) as u32,
            key: m.key,
        })
        .collect()
}

/// Où ranger un enregistrement : `<racine>\<jeu>\<date>\<jeu>_<date>_<heure>.mp4`.
pub struct Place {
    pub root: PathBuf,
    pub game: String,
    pub date: String,
    pub clock: String,
}

impl Place {
    fn dir(&self) -> PathBuf {
        self.root.join(&self.game).join(&self.date)
    }

    fn base(&self) -> String {
        format!("{}_{}_{}", self.game, self.date, self.clock)
    }

    /// Donne à `tmp` son nom définitif, sans jamais remplacer un fichier : deux
    /// sauvegardes de la même seconde reçoivent des noms différents.
    pub fn take(&self, tmp: &Path) -> io::Result<PathBuf> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock();
        let (dir, base) = (self.dir(), self.base());
        std::fs::create_dir_all(&dir)?;
        let path = (1..)
            .map(|i| dir.join(if i == 1 { format!("{base}.mp4") } else { format!("{base}_{i}.mp4") }))
            .find(|p| !p.exists())
            .unwrap();
        // Un antivirus ou un indexeur peut tenir ce fichier tout neuf un instant.
        let mut tries = 0;
        while let Err(e) = std::fs::rename(tmp, &path) {
            tries += 1;
            if tries > 30 || e.kind() == io::ErrorKind::NotFound {
                return Err(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(path)
    }
}

/// Efface les clips inachevés laissés par une coupure avant l'instant `before`.
pub fn sweep(root: &Path, before: std::time::SystemTime) {
    let list = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().collect::<Vec<_>>();
    for g in list(root) {
        for d in list(&g.path()) {
            let start = format!("{}_{}_", g.file_name().to_string_lossy(), d.file_name().to_string_lossy());
            for f in list(&d.path()) {
                let n = f.file_name().to_string_lossy().into_owned();
                let old = || f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < before);
                if n.starts_with(&start) && n.ends_with(".tmp") && old() {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }
}

/// Suspend l'effacement par âge, de l'appui jusqu'à la fin de l'écriture : même avec un
/// disque lent à répondre, la marge reste celle du tampon entier.
pub struct Hold(Arc<Shared>);

impl Hold {
    pub fn new(sh: Arc<Shared>) -> Self {
        sh.video.lock().unwrap().hold();
        Self(sh)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.video.lock().unwrap().release();
    }
}

/// Liste des paquets, copiée par lots : une heure à 240 images par seconde retiendrait la
/// capture plus longtemps que la durée d'une image.
fn snapshot(r: &Mutex<Ring>) -> Vec<Meta> {
    const LOT: usize = 1 << 14;
    let mut v: Vec<Meta> = Vec::with_capacity(r.lock().unwrap().metas().len() + 1024);
    loop {
        let had = v.len();
        let at = v.last().map_or(0, Meta::end);
        v.extend(r.lock().unwrap().since(at).take(LOT));
        if v.len() - had < LOT {
            return v;
        }
    }
}

/// Il y a de quoi faire un clip.
pub fn ready(sh: &Shared) -> bool {
    sh.video_info.get().is_some() && sh.video.lock().unwrap().metas().len() > 0
}

/// Enregistre les `seconds` secondes précédant `end` (horloge commune).
pub fn save(sh: &Shared, end: i64, seconds: u32, place: &Place) -> Result<(PathBuf, f64), String> {
    let info = sh.video_info.get().ok_or("la capture n'a pas encore démarré")?;
    let fps = sh.fps as i64;
    let to = (end - sh.t0) * fps / 10_000_000;
    let mut all = snapshot(&sh.video);
    let (a, b) = select(&all, to - seconds.min(sh.duration_s) as i64 * fps, to, fps * 5)
        .ok_or("rien à sauvegarder pour l'instant")?;
    let (v0, v1) = (all[a].time, all[b - 1].time + 1);
    all.truncate(b);
    all.drain(..a);
    let mut rings = vec![&sh.video];
    let mut metas = vec![all];
    let mut tracks = vec![Track {
        kind: video_kind(info),
        // Multiple de la cadence : durées exactes, sans dérive d'arrondi.
        timescale: sh.fps * 512,
        samples: samples(&metas[0], 1)
            .into_iter()
            .map(|s| Sample { duration: s.duration * 512, ..s })
            .collect(),
    }];
    for r in &sh.audio {
        let from = audio_from(v0, fps);
        let mut m = snapshot(r);
        m.retain(|m| m.time >= from && m.time < v1 * RATE / fps);
        if m.is_empty() {
            continue;
        }
        tracks.push(Track {
            kind: Kind::Audio { bitrate: BITRATE },
            timescale: RATE as u32,
            samples: samples(&m, FRAME),
        });
        rings.push(r);
        metas.push(m);
    }

    let io = |e: io::Error| format!("écriture du clip impossible : {e}");
    let dir = place.dir();
    std::fs::create_dir_all(&dir).map_err(io)?;
    let bytes: u64 = metas.iter().flatten().map(|m| m.len as u64).sum();
    if win::free_space(&dir).is_some_and(|f| f < bytes + (200 << 20)) {
        return Err("espace disque insuffisant".into());
    }
    // L'heure seule ne suffit pas : deux clips lancés ensemble prenaient parfois le même nom.
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let tmp = dir.join(format!("{}-{}-{}.tmp", place.base(), win::now(), COUNT.fetch_add(1, Relaxed)));
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let write = || -> io::Result<PathBuf> {
        let mut f = io::BufWriter::with_capacity(1 << 20, std::fs::File::create_new(&tmp)?);
        mp4::write(&mut f, &tracks, created, |c, out| {
            let metas = &metas[c.track][c.first..c.first + c.count];
            out.reserve(metas.iter().map(|m| m.len as usize).sum());
            for m in metas {
                // Verrou bref, un paquet à la fois : la capture n'attend jamais.
                if !ring::read(rings[c.track], m, out)? {
                    return Err(io::Error::other("disque trop lent, début du clip déjà effacé"));
                }
            }
            Ok(())
        })?;
        f.flush()?;
        drop(f);
        place.take(&tmp)
    };
    let path = write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })?;
    Ok((path, (v1 - v0) as f64 / fps as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::VideoCodec;

    fn ring(times: &[(i64, bool)]) -> Vec<Meta> {
        let mut r = Ring::new(4096);
        times.iter().for_each(|(t, k)| r.push(*t, *k, &[&[1]]));
        r.metas().copied().collect()
    }

    #[test]
    fn liste_copiee_par_lots() {
        let mut r = Ring::new(1 << 20);
        (0..40_000).for_each(|i| r.push(i, i % 60 == 0, &[&[1]]));
        let r = Mutex::new(r);
        assert!(snapshot(&r).iter().map(|m| m.time).eq(0..40_000));
        assert!(snapshot(&Mutex::new(Ring::new(10))).is_empty());
    }

    /// Un antivirus qui tient le fichier un instant ne doit pas faire perdre le clip.
    #[test]
    fn clip_tenu_par_un_autre_programme() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!("rec-tenu-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let tmp = root.join("a.tmp");
        std::fs::write(&tmp, b"x").unwrap();
        let held = std::fs::File::options().read(true).share_mode(1).open(&tmp).unwrap();
        let place = Place { root: root.clone(), game: "Jeu".into(), date: "2026-12-24".into(), clock: "10-00-00".into() };
        let path = std::thread::scope(|t| {
            t.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                drop(held);
            });
            place.take(&tmp).unwrap()
        });
        assert!(path.exists() && !tmp.exists());
        assert!(place.take(&tmp).is_err(), "fichier absent : inutile d'attendre");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn part_de_l_image_cle_precedente() {
        let m = ring(&(0..100).map(|i| (i, i % 10 == 0)).collect::<Vec<_>>());
        assert_eq!(select(&m, 55, 95, 50), Some((50, 96)));
        assert_eq!(select(&m, -20, 95, 50), Some((0, 96)));
    }

    #[test]
    fn ne_traverse_pas_une_veille() {
        let m = ring(&[(0, true), (1, false), (900, false), (901, true), (902, false)]);
        assert_eq!(select(&m, 0, 902, 50), Some((3, 5)));
    }

    #[test]
    fn images_sautees_allongent_la_precedente() {
        let m = ring(&[(0, true), (1, false), (4, false)]);
        assert_eq!(samples(&m, 1).iter().map(|s| s.duration).collect::<Vec<_>>(), [1, 3, 1]);
    }

    /// Empreinte FNV-1a du fichier, dates de création mises à zéro.
    fn fingerprint(mut d: Vec<u8>) -> (usize, u64) {
        for i in 4..d.len().min(200_000) {
            if matches!(&d[i - 4..i], b"mvhd" | b"tkhd" | b"mdhd") {
                d[i + 4..i + 20].fill(0);
            }
        }
        (d.len(), d.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3)))
    }

    /// Dix minutes de paquets irréguliers dans des tampons qui ont fait plusieurs tours.
    fn shared(video: Ring) -> Shared {
        let info = super::super::VideoInfo { width: 1920, height: 1080, codec: VideoCodec::H264(vec![1, 2, 3, 4]) };
        let (mut video, mut audio) = (video, Ring::new(400_000));
        let mut x = 1u32;
        let mut packet = |max: u32| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (0..1 + (x >> 8) % max).map(|i| (x >> (i % 24)) as u8 ^ i as u8).collect::<Vec<_>>()
        };
        for i in (0..36_000i64).filter(|i| i % 97 != 5) {
            let key = i % 120 == 0;
            let d = packet(if key { 9_000 } else { 900 });
            let (a, b) = d.split_at(d.len() / 3);
            video.push(i, key, &[a, b]);
        }
        for i in 0..600 * RATE / FRAME {
            audio.push(i * FRAME, true, &[&packet(200)]);
        }
        let sh = Shared {
            t0: 0,
            fps: 60,
            duration_s: 20,
            stop: Default::default(),
            recording: Default::default(),
            video: Mutex::new(video),
            video_info: Default::default(),
            audio: vec![Mutex::new(audio)],
        };
        let _ = sh.video_info.set(info);
        sh
    }

    fn saved(sh: &Shared, name: &str) -> (f64, (usize, u64)) {
        let dir = std::env::temp_dir().join(format!("rec-clip-{}-{name}", std::process::id()));
        let place = Place { root: dir.clone(), game: "Jeu".into(), date: "2026-12-24".into(), clock: "10-00-00".into() };
        // Deux appuis dans la même seconde : deux fichiers entiers.
        let one = || save(sh, 599 * 10_000_000, 20, &place).unwrap();
        let ((p, s), (q, _)) = std::thread::scope(|t| {
            let a = t.spawn(one);
            (one(), a.join().unwrap())
        });
        let d = std::fs::read(&p).unwrap();
        assert!(p != q && d.len() == std::fs::read(&q).unwrap().len());
        let day = p.parent().unwrap();
        assert_eq!(std::fs::read_dir(day).unwrap().count(), 2, "fichier temporaire oublié");
        // Le balai n'enlève que nos restes.
        for n in ["Jeu_2026-12-24_09-00-00.tmp", "a-moi.tmp"] {
            std::fs::write(day.join(n), b"x").unwrap();
        }
        sweep(&dir, std::time::SystemTime::now() + std::time::Duration::from_secs(9));
        assert_eq!(std::fs::read_dir(day).unwrap().count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
        (s, fingerprint(d))
    }

    #[test]
    fn fichier_identique_octet_pour_octet() {
        // Empreinte relevée avec la première version du tampon.
        let wanted = (21.016666666666666, (720_172, 16_327_192_302_305_108_659));
        assert_eq!(saved(&shared(Ring::new(1_500_000)), "plein"), wanted);
        assert_eq!(saved(&shared(Ring::with_span(1_500_000, 30 * 60)), "allégé"), wanted);
    }
}
