//! Sauvegarde d'un clip : simple copie des paquets, sans réencodage.
use super::audio::{BITRATE, FRAME, RATE};
use super::Shared;
use crate::mp4::{self, Kind, Sample, Track, VideoCodec};
use crate::ring::{Meta, Ring};
use crate::win;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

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

fn samples(metas: &[Meta], last: i64) -> Vec<Sample> {
    let next = metas.iter().skip(1).map(|m| m.time);
    metas
        .iter()
        .zip(next.map(Some).chain([None]))
        .map(|(m, n)| Sample {
            size: m.len as u32,
            duration: n.map_or(last, |n| n - m.time) as u32,
            key: m.key,
        })
        .collect()
}

pub fn file_path(root: &Path, game: &str, t: &win::LocalTime) -> PathBuf {
    let dir = root.join(game).join(t.date());
    let base = format!("{game}_{}_{}", t.date(), t.clock("-"));
    (1..)
        .map(|i| dir.join(if i == 1 { format!("{base}.mp4") } else { format!("{base}_{i}.mp4") }))
        .find(|p| !p.exists())
        .unwrap()
}

/// Enregistre les `duration_s` secondes précédant `end` (horloge commune).
pub fn save(sh: &Shared, end: i64, path: &Path) -> Result<f64, String> {
    let info = sh.video_info.get().ok_or("la capture n'a pas encore démarré")?;
    let fps = sh.fps as i64;
    let to = (end - sh.t0) * fps / 10_000_000;
    let snap = |r: &Mutex<Ring>| r.lock().unwrap().metas().copied().collect::<Vec<_>>();
    let all = snap(&sh.video);
    let (a, b) = select(&all, to - sh.duration_s as i64 * fps, to, fps * 5)
        .ok_or("rien à sauvegarder pour l'instant")?;
    let mut rings = vec![&sh.video];
    let mut metas = vec![all[a..b].to_vec()];
    let (v0, v1) = (all[a].time, all[b - 1].time + 1);
    let mut tracks = vec![Track {
        kind: Kind::Video {
            width: info.width,
            height: info.height,
            codec: match &info.codec {
                VideoCodec::H264(c) => VideoCodec::H264(c.clone()),
                VideoCodec::Hevc(c) => VideoCodec::Hevc(c.clone()),
                VideoCodec::Av1(c) => VideoCodec::Av1(c.clone()),
            },
        },
        // Multiple de la cadence : durées exactes, sans dérive d'arrondi.
        timescale: sh.fps * 512,
        samples: samples(&metas[0], 1)
            .into_iter()
            .map(|s| Sample { duration: s.duration * 512, ..s })
            .collect(),
    }];
    for r in &sh.audio {
        // Au plus proche du début de l'image : décalage maximal d'une demi-trame (11 ms).
        let from = v0 * RATE / fps - FRAME / 2;
        let m: Vec<_> = snap(r).into_iter().filter(|m| m.time >= from && m.time < v1 * RATE / fps).collect();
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
    std::fs::create_dir_all(path.parent().unwrap()).map_err(io)?;
    let bytes: u64 = metas.iter().flatten().map(|m| m.len as u64).sum();
    if win::free_space(path).is_some_and(|f| f < bytes + (200 << 20)) {
        return Err("espace disque insuffisant".into());
    }
    let tmp = path.with_extension("tmp");
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let write = || -> io::Result<()> {
        let mut f = io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        mp4::write(&mut f, &tracks, created, |c, out| {
            // Verrou bref, une seconde de vidéo à la fois : la capture continue.
            let r = rings[c.track].lock().unwrap();
            for m in &metas[c.track][c.first..c.first + c.count] {
                out.extend(r.get(m).ok_or_else(|| {
                    io::Error::other("disque trop lent, début du clip déjà effacé")
                })?);
            }
            Ok(())
        })?;
        f.flush()?;
        drop(f);
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })?;
    Ok((v1 - v0) as f64 / fps as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(times: &[(i64, bool)]) -> Vec<Meta> {
        let mut r = Ring::new(4096);
        times.iter().for_each(|(t, k)| r.push(*t, *k, &[&[1]]));
        r.metas().copied().collect()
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
}
