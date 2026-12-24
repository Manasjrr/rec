//! Écriture de MP4 sans réencodage.
//!
//! Toutes les tailles sont connues avant d'écrire : l'index est placé en tête
//! (lecture immédiate en ligne) et le fichier est écrit d'une traite.
use std::io::{self, Read, Seek, SeekFrom, Write};

pub enum Kind {
    Video { width: u32, height: u32, codec: VideoCodec },
    /// AAC-LC 48 kHz stéréo.
    Audio { bitrate: u32 },
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum VideoCodec {
    /// Bloc `avcC`.
    H264(Vec<u8>),
    /// Bloc `hvcC`.
    Hevc(Vec<u8>),
    /// Bloc `av1C`.
    Av1(Vec<u8>),
}

#[derive(Clone, Copy)]
pub struct Sample {
    pub size: u32,
    pub duration: u32,
    pub key: bool,
}

pub struct Track {
    pub kind: Kind,
    pub timescale: u32,
    pub samples: Vec<Sample>,
}

/// Groupe d'échantillons contigus d'une même piste.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chunk {
    pub track: usize,
    pub first: usize,
    pub count: usize,
}

const MOVIE_TIMESCALE: u32 = 1000;

fn bx(out: &mut Vec<u8>, name: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend([0; 4]);
    out.extend(name);
    f(out);
    let len = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&len.to_be_bytes());
}

fn u16b(o: &mut Vec<u8>, v: u16) {
    o.extend(v.to_be_bytes());
}
fn u32b(o: &mut Vec<u8>, v: u32) {
    o.extend(v.to_be_bytes());
}
fn u64b(o: &mut Vec<u8>, v: u64) {
    o.extend(v.to_be_bytes());
}

fn matrix(o: &mut Vec<u8>) {
    for v in [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000] {
        u32b(o, v);
    }
}

/// Entrelace les pistes par tranches d'environ une seconde.
pub fn interleave(tracks: &[Track]) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut pos: Vec<(usize, u64)> = vec![(0, 0); tracks.len()];
    let mut second = 1u64;
    while pos.iter().zip(tracks).any(|(p, t)| p.0 < t.samples.len()) {
        for (i, t) in tracks.iter().enumerate() {
            let first = pos[i].0;
            while pos[i].0 < t.samples.len() && pos[i].1 < second * t.timescale as u64 {
                pos[i].1 += t.samples[pos[i].0].duration as u64;
                pos[i].0 += 1;
            }
            if pos[i].0 > first {
                chunks.push(Chunk { track: i, first, count: pos[i].0 - first });
            }
        }
        second += 1;
    }
    chunks
}

/// En-tête complet (`ftyp`, `moov`, début de `mdat`) ; les données suivent dans
/// l'ordre de `chunks`.
pub fn header(tracks: &[Track], chunks: &[Chunk], created: u64) -> Vec<u8> {
    let sizes: Vec<u64> = chunks
        .iter()
        .map(|c| {
            tracks[c.track].samples[c.first..c.first + c.count].iter().map(|s| s.size as u64).sum()
        })
        .collect();
    let payload: u64 = sizes.iter().sum();
    // La taille de l'index ne dépend pas des positions : deux passes suffisent.
    let mut offsets = vec![0u64; chunks.len()];
    let wide = payload > 0xF000_0000;
    let probe = build(tracks, chunks, &offsets, wide, payload, created);
    let mut at = probe.len() as u64;
    for (o, s) in offsets.iter_mut().zip(&sizes) {
        *o = at;
        at += s;
    }
    build(tracks, chunks, &offsets, wide, payload, created)
}

fn build(
    tracks: &[Track],
    chunks: &[Chunk],
    offsets: &[u64],
    wide: bool,
    payload: u64,
    created: u64,
) -> Vec<u8> {
    let mut o = Vec::with_capacity(256 * 1024);
    ftyp(&mut o);
    moov(&mut o, tracks, chunks, offsets, wide, created);
    // Taille sur 64 bits seulement si nécessaire.
    if wide {
        u32b(&mut o, 1);
        o.extend(b"mdat");
        u64b(&mut o, payload + 16);
    } else {
        u32b(&mut o, (payload + 8) as u32);
        o.extend(b"mdat");
    }
    o
}

fn ftyp(o: &mut Vec<u8>) {
    bx(o, b"ftyp", |o| {
        o.extend(b"isom");
        u32b(o, 0x200);
        o.extend(b"isomiso2mp41");
    });
}

/// Début d'un fichier dont la durée n'est pas encore connue ; l'index viendra à la fin.
pub fn open_header() -> Vec<u8> {
    let mut o = Vec::new();
    ftyp(&mut o);
    u32b(&mut o, 1);
    o.extend(b"mdat");
    u64b(&mut o, 0);
    o
}

/// Termine un fichier commencé par `open_header` : les données vont jusqu'à `end`.
pub fn close(f: &mut (impl Write + Seek), end: u64, tracks: &[Track], chunks: &[Chunk], offsets: &[u64], created: u64) -> io::Result<()> {
    let head = open_header().len() as u64;
    let mut o = Vec::new();
    moov(&mut o, tracks, chunks, offsets, end > 0xF000_0000, created);
    f.seek(SeekFrom::Start(end))?;
    f.write_all(&o)?;
    f.seek(SeekFrom::Start(head - 8))?;
    f.write_all(&(end - head + 16).to_be_bytes())?;
    f.flush()
}

fn moov(o: &mut Vec<u8>, tracks: &[Track], chunks: &[Chunk], offsets: &[u64], wide: bool, created: u64) {
    let secs = |t: &Track| {
        t.samples.iter().map(|s| s.duration as u64).sum::<u64>() as f64 / t.timescale as f64
    };
    let movie = |t: &Track| (secs(t) * MOVIE_TIMESCALE as f64).round() as u64;
    let created = created + 2_082_844_800; // 1904 -> 1970
    bx(o, b"moov", |o| {
        bx(o, b"mvhd", |o| {
            u32b(o, 0x0100_0000);
            u64b(o, created);
            u64b(o, created);
            u32b(o, MOVIE_TIMESCALE);
            u64b(o, tracks.iter().map(movie).max().unwrap_or(0));
            u32b(o, 0x10000);
            u16b(o, 0x100);
            o.extend([0; 10]);
            matrix(o);
            o.extend([0; 24]);
            u32b(o, tracks.len() as u32 + 1);
        });
        let mut audio_seen = false;
        for (i, t) in tracks.iter().enumerate() {
            let video = matches!(t.kind, Kind::Video { .. });
            // Une seule piste audio active par défaut ; les autres restent sélectionnables.
            let enabled = video || !std::mem::replace(&mut audio_seen, true);
            bx(o, b"trak", |o| {
                bx(o, b"tkhd", |o| {
                    u32b(o, 0x0100_0000 | if enabled { 3 } else { 2 });
                    u64b(o, created);
                    u64b(o, created);
                    u32b(o, i as u32 + 1);
                    u32b(o, 0);
                    u64b(o, movie(t));
                    o.extend([0; 8]);
                    u16b(o, 0);
                    u16b(o, if video { 0 } else { 1 });
                    u16b(o, if video { 0 } else { 0x100 });
                    u16b(o, 0);
                    matrix(o);
                    let (w, h) = match t.kind {
                        Kind::Video { width, height, .. } => (width, height),
                        _ => (0, 0),
                    };
                    u32b(o, w << 16);
                    u32b(o, h << 16);
                });
                bx(o, b"mdia", |o| {
                    bx(o, b"mdhd", |o| {
                        u32b(o, 0x0100_0000);
                        u64b(o, created);
                        u64b(o, created);
                        u32b(o, t.timescale);
                        u64b(o, t.samples.iter().map(|s| s.duration as u64).sum());
                        u16b(o, 0x55C4); // langue indéterminée
                        u16b(o, 0);
                    });
                    bx(o, b"hdlr", |o| {
                        u32b(o, 0);
                        u32b(o, 0);
                        o.extend(if video { b"vide" } else { b"soun" });
                        o.extend([0; 12]);
                        o.extend(if video { &b"Video\0"[..] } else { &b"Audio\0"[..] });
                    });
                    bx(o, b"minf", |o| {
                        if video {
                            bx(o, b"vmhd", |o| {
                                u32b(o, 1);
                                o.extend([0; 8]);
                            });
                        } else {
                            bx(o, b"smhd", |o| o.extend([0; 8]));
                        }
                        bx(o, b"dinf", |o| {
                            bx(o, b"dref", |o| {
                                u32b(o, 0);
                                u32b(o, 1);
                                bx(o, b"url ", |o| u32b(o, 1));
                            })
                        });
                        let list: Vec<_> = chunks
                            .iter()
                            .zip(offsets)
                            .filter(|(c, _)| c.track == i)
                            .map(|(c, off)| (c.count as u32, *off))
                            .collect();
                        bx(o, b"stbl", |o| stbl(o, t, &list, wide));
                    });
                });
            });
        }
    });
}

fn stbl(o: &mut Vec<u8>, t: &Track, chunks: &[(u32, u64)], wide: bool) {
    bx(o, b"stsd", |o| {
        u32b(o, 0);
        u32b(o, 1);
        match &t.kind {
            Kind::Video { width, height, codec } => {
                let (name, conf_name, conf) = match codec {
                    VideoCodec::H264(c) => (b"avc1", b"avcC", c),
                    VideoCodec::Hevc(c) => (b"hvc1", b"hvcC", c),
                    VideoCodec::Av1(c) => (b"av01", b"av1C", c),
                };
                bx(o, name, |o| {
                    o.extend([0; 6]);
                    u16b(o, 1);
                    o.extend([0; 16]);
                    u16b(o, *width as u16);
                    u16b(o, *height as u16);
                    u32b(o, 0x48_0000);
                    u32b(o, 0x48_0000);
                    u32b(o, 0);
                    u16b(o, 1);
                    o.extend([0; 32]);
                    u16b(o, 0x18);
                    u16b(o, 0xFFFF);
                    bx(o, conf_name, |o| o.extend(conf));
                    bx(o, b"colr", |o| {
                        o.extend(b"nclx");
                        for _ in 0..3 {
                            u16b(o, 1); // BT.709
                        }
                        o.push(0);
                    });
                });
            }
            Kind::Audio { bitrate } => bx(o, b"mp4a", |o| {
                o.extend([0; 6]);
                u16b(o, 1);
                o.extend([0; 8]);
                u16b(o, 2);
                u16b(o, 16);
                u32b(o, 0);
                u32b(o, 48_000 << 16);
                bx(o, b"esds", |o| {
                    u32b(o, 0);
                    o.extend([0x03, 25, 0, 1, 0]);
                    o.extend([0x04, 17, 0x40, 0x15, 0, 0, 0]);
                    u32b(o, *bitrate);
                    u32b(o, *bitrate);
                    o.extend([0x05, 2, 0x11, 0x90]); // AAC-LC, 48 kHz, stéréo
                    o.extend([0x06, 1, 2]);
                });
            }),
        }
    });
    // Durées, regroupées par valeurs identiques.
    bx(o, b"stts", |o| {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for s in &t.samples {
            match runs.last_mut() {
                Some(r) if r.1 == s.duration => r.0 += 1,
                _ => runs.push((1, s.duration)),
            }
        }
        u32b(o, 0);
        u32b(o, runs.len() as u32);
        for (n, d) in runs {
            u32b(o, n);
            u32b(o, d);
        }
    });
    if t.samples.iter().any(|s| !s.key) {
        bx(o, b"stss", |o| {
            let keys: Vec<u32> = (1..).zip(&t.samples).filter(|(_, s)| s.key).map(|(i, _)| i).collect();
            u32b(o, 0);
            u32b(o, keys.len() as u32);
            keys.iter().for_each(|k| u32b(o, *k));
        });
    }
    bx(o, b"stsc", |o| {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for (i, (count, _)) in (1..).zip(chunks) {
            if runs.last().is_none_or(|r| r.1 != *count) {
                runs.push((i, *count));
            }
        }
        u32b(o, 0);
        u32b(o, runs.len() as u32);
        for (first, count) in runs {
            u32b(o, first);
            u32b(o, count);
            u32b(o, 1);
        }
    });
    bx(o, b"stsz", |o| {
        u32b(o, 0);
        u32b(o, 0);
        u32b(o, t.samples.len() as u32);
        t.samples.iter().for_each(|s| u32b(o, s.size));
    });
    bx(o, if wide { b"co64" } else { b"stco" }, |o| {
        u32b(o, 0);
        u32b(o, chunks.len() as u32);
        for (_, off) in chunks {
            if wide {
                u64b(o, *off);
            } else {
                u32b(o, *off as u32);
            }
        }
    });
}

/// Durée en secondes lue dans l'en-tête, sans parcourir le fichier.
pub fn read_duration(path: &std::path::Path) -> io::Result<f64> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let mut f = std::fs::File::open(path)?;
    let end = f.metadata()?.len();
    let (mut pos, mut h) = (0u64, [0u8; 48]);
    while pos.saturating_add(8) <= end {
        f.seek(SeekFrom::Start(pos))?;
        f.read_exact(&mut h[..16])?;
        let mut size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        if size == 1 {
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
        }
        match &h[4..8] {
            b"moov" => pos += 8,
            b"mvhd" => {
                f.seek(SeekFrom::Start(pos + 8))?;
                f.read_exact(&mut h[..32])?;
                let r32 = |i: usize| u32::from_be_bytes(h[i..i + 4].try_into().unwrap());
                let (scale, dur) = if h[0] == 1 {
                    (r32(20), u64::from_be_bytes(h[24..32].try_into().unwrap()))
                } else {
                    (r32(12), r32(16) as u64)
                };
                return if scale == 0 { Err(bad()) } else { Ok(dur as f64 / scale as f64) };
            }
            _ if size < 8 => return Err(bad()),
            _ => pos = pos.saturating_add(size),
        }
    }
    Err(bad())
}

/// Écrit un fichier entier ; `data` fournit les octets d'un groupe.
pub fn write(
    out: &mut impl Write,
    tracks: &[Track],
    created: u64,
    mut data: impl FnMut(Chunk, &mut Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    let chunks = interleave(tracks);
    out.write_all(&header(tracks, &chunks, created))?;
    let mut scratch = Vec::new();
    for c in chunks {
        scratch.clear();
        data(c, &mut scratch)?;
        out.write_all(&scratch)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entrelace_sans_perte() {
        let t = |ts: u32, n: usize, d: u32| Track {
            kind: Kind::Audio { bitrate: 1 },
            timescale: ts,
            samples: vec![Sample { size: 3, duration: d, key: true }; n],
        };
        let tracks = [t(60, 150, 1), t(48000, 117, 1024)];
        let chunks = interleave(&tracks);
        for i in 0..2 {
            let mut next = 0;
            for c in chunks.iter().filter(|c| c.track == i) {
                assert_eq!(c.first, next);
                next += c.count;
            }
            assert_eq!(next, tracks[i].samples.len());
        }
        assert_eq!(chunks[0], Chunk { track: 0, first: 0, count: 60 });
    }

    #[test]
    fn duree_relue() {
        let tracks = [Track {
            kind: Kind::Audio { bitrate: 192_000 },
            timescale: 48000,
            samples: vec![Sample { size: 2, duration: 1024, key: true }; 469],
        }];
        let p = std::env::temp_dir().join(format!("rec-test-{}.mp4", std::process::id()));
        let mut f = std::fs::File::create(&p).unwrap();
        write(&mut f, &tracks, 0, |c, o| {
            o.resize(c.count * 2, 0);
            Ok(())
        })
        .unwrap();
        drop(f);
        let d = read_duration(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert!((d - 469.0 * 1024.0 / 48000.0).abs() < 0.002, "{d}");
    }
}
