//! Conversion des flux des encodeurs vers la forme attendue par le MP4.
use crate::config::Codec;

/// Position et longueur du prochain code de départ (`00 00 01` ou `00 00 00 01`).
fn start_code(d: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= d.len() {
        if d[i + 2] > 1 {
            i += 3;
        } else if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            return Some(if i > from && d[i - 1] == 0 { (i - 1, 4) } else { (i, 3) });
        } else {
            i += 1;
        }
    }
    None
}

/// Découpe un flux Annex B. Avec `single_slice`, la première tranche d'image est
/// forcément la dernière unité : inutile de parcourir ses données.
fn nals(d: &[u8], codec: Codec, single_slice: bool, mut f: impl FnMut(u8, &[u8])) {
    let Some((p, l)) = start_code(d, 0) else { return };
    let mut at = p + l;
    while at < d.len() {
        let ty = if codec == Codec::H264 { d[at] & 0x1F } else { d[at] >> 1 & 0x3F };
        let slice = if codec == Codec::H264 { (1..=5).contains(&ty) } else { ty < 32 };
        let next = if slice && single_slice { None } else { start_code(d, at) };
        let end = next.map_or(d.len(), |n| n.0);
        f(ty, &d[at..end]);
        match next {
            Some((p, l)) => at = p + l,
            None => break,
        }
    }
}

const MAX_NALS: usize = 32;

/// Appelle `sink` avec les morceaux à stocker pour une image.
pub fn packet(codec: Codec, d: &[u8], slices: u32, sink: impl FnOnce(&[&[u8]])) {
    if codec == Codec::Av1 {
        // Le délimiteur temporel n'a pas sa place dans un MP4.
        return sink(&[d.strip_prefix(&[0x12, 0x00]).unwrap_or(d)]);
    }
    let mut ranges = [(0usize, 0usize); MAX_NALS];
    let mut n = 0;
    let base = d.as_ptr() as usize;
    nals(d, codec, slices <= 1, |ty, nal| {
        let header = match codec {
            Codec::H264 => (7..=9).contains(&ty),
            _ => (32..=35).contains(&ty),
        };
        if !header && n < MAX_NALS {
            ranges[n] = (nal.as_ptr() as usize - base, nal.len());
            n += 1;
        }
    });
    let mut lens = [[0u8; 4]; MAX_NALS];
    for (l, r) in lens.iter_mut().zip(&ranges[..n]) {
        *l = (r.1 as u32).to_be_bytes();
    }
    let mut parts: [&[u8]; MAX_NALS * 2] = [&[]; MAX_NALS * 2];
    for i in 0..n {
        parts[i * 2] = &lens[i];
        parts[i * 2 + 1] = &d[ranges[i].0..ranges[i].0 + ranges[i].1];
    }
    sink(&parts[..n * 2]);
}

fn put(o: &mut Vec<u8>, nal: &[u8]) {
    o.extend((nal.len() as u16).to_be_bytes());
    o.extend(nal);
}

pub fn avcc(raw: &[u8]) -> Option<Vec<u8>> {
    let (mut sps, mut pps) = (Vec::new(), Vec::new());
    nals(raw, Codec::H264, false, |ty, n| match ty {
        7 => sps = n.to_vec(),
        8 => pps = n.to_vec(),
        _ => {}
    });
    if sps.len() < 4 || pps.is_empty() {
        return None;
    }
    let mut o = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    put(&mut o, &sps);
    o.push(1);
    put(&mut o, &pps);
    if matches!(sps[1], 100 | 110 | 122 | 144) {
        o.extend([0xFD, 0xF8, 0xF8, 0]); // 4:2:0, 8 bits
    }
    Some(o)
}

pub fn hvcc(raw: &[u8]) -> Option<Vec<u8>> {
    let mut sets: [Vec<u8>; 3] = Default::default();
    nals(raw, Codec::Hevc, false, |ty, n| {
        if let 32..=34 = ty {
            sets[ty as usize - 32] = n.to_vec();
        }
    });
    // Retire les octets d'échappement avant de lire le profil.
    let mut sps: Vec<u8> = Vec::new();
    for b in &sets[1] {
        if !(*b == 3 && sps.ends_with(&[0, 0])) {
            sps.push(*b);
        }
    }
    if sps.len() < 15 || sets[0].is_empty() || sets[2].is_empty() {
        return None;
    }
    let mut o = vec![1];
    o.extend(&sps[3..15]); // profil, compatibilité, contraintes, niveau
    o.extend([0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0]);
    let layers = (sps[2] >> 1 & 7) + 1;
    let nested = sps[2] & 1;
    o.push(layers << 3 | nested << 2 | 3);
    o.push(3);
    for (i, s) in sets.iter().enumerate() {
        o.extend([0x80 | (32 + i as u8), 0, 1]);
        put(&mut o, s);
    }
    Some(o)
}

struct Bits<'a>(&'a [u8], usize);
impl Bits<'_> {
    fn get(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            let b = *self.0.get(self.1 / 8)? >> (7 - self.1 % 8) & 1;
            v = v << 1 | b as u32;
            self.1 += 1;
        }
        Some(v)
    }
}

pub fn av1c(raw: &[u8]) -> Option<Vec<u8>> {
    let mut d = raw.strip_prefix(&[0x12, 0x00]).unwrap_or(raw);
    let mut obu = d;
    let head = *d.first()?;
    if head >> 3 & 15 != 1 {
        return None;
    }
    d = &d[1 + (head >> 2 & 1) as usize..];
    if head & 2 != 0 {
        // La première image suit parfois l'en-tête : on s'arrête à sa longueur.
        let n = d.iter().position(|b| b & 0x80 == 0)? + 1;
        let len = d[..n].iter().rev().fold(0usize, |v, b| v << 7 | (b & 0x7F) as usize);
        d = d.get(n..n.checked_add(len)?)?;
        obu = &obu[..d.as_ptr() as usize - obu.as_ptr() as usize + len];
    }
    let mut b = Bits(d, 0);
    let profile = b.get(3)?;
    b.get(1)?;
    let (level, mut tier) = (|| {
        if b.get(1)? == 1 {
            return Some((b.get(5)?, 0));
        }
        if b.get(1)? == 1 {
            b.get(64)?;
            if b.get(1)? == 1 {
                let mut zeros = 0;
                while b.get(1)? == 0 {
                    zeros += 1;
                }
                b.get(zeros)?;
            }
            if b.get(1)? == 1 {
                b.get(47)?; // modèle de décodeur
            }
        }
        b.get(1)?;
        b.get(5)?;
        b.get(12)?;
        let level = b.get(5)?;
        Some((level, if level > 7 { b.get(1)? } else { 0 }))
    })()?;
    tier &= 1;
    let mut o = vec![0x81, (profile << 5 | level) as u8, (tier << 7) as u8 | 0x0C, 0];
    o.extend(obu);
    Some(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(d: &[u8], slices: u32) -> Vec<u8> {
        let mut o = Vec::new();
        packet(Codec::H264, d, slices, |p| p.iter().for_each(|x| o.extend(*x)));
        o
    }

    #[test]
    fn annexb_vers_longueurs() {
        // SPS retiré, SEI et tranche conservés.
        let d = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 6, 5, 0, 0, 0, 1, 0x65, 7, 8];
        assert_eq!(collect(&d, 1), [0, 0, 0, 2, 6, 5, 0, 0, 0, 3, 0x65, 7, 8]);
    }

    #[test]
    fn plusieurs_tranches() {
        let d = [0, 0, 0, 1, 0x65, 7, 0, 0, 1, 0x65, 8];
        assert_eq!(collect(&d, 2), [0, 0, 0, 2, 0x65, 7, 0, 0, 0, 2, 0x65, 8]);
    }

    /// Un en-tête relevé dans un vrai flux, seul ou suivi de la première image.
    #[test]
    fn av1c_sans_la_premiere_image() {
        let head = [0x0A, 0x0F, 0, 0, 0, 0x6E, 0xAB, 0xBF, 0xC3, 0x7E, 0, 0x10, 0xCC, 0x80, 0x80, 0x80, 0x82];
        let wanted = [&[0x81, 0x0D, 0x8C, 0][..], &head].concat();
        assert_eq!(av1c(&head).unwrap()[4..], head);
        let c = av1c(&[&[0x12, 0][..], &head, &[0x32, 3, 1, 2, 3]].concat()).unwrap();
        assert_eq!((c[0], c[1], &c[3..]), (0x81, 0x0D, &wanted[3..]));
        assert!(av1c(&head[..9]).is_none(), "en-tête coupé");
    }

    #[test]
    fn avcc_complet() {
        let c = avcc(&[0, 0, 0, 1, 0x67, 100, 0, 42, 1, 0, 0, 0, 1, 0x68, 3]).unwrap();
        assert_eq!(c, [1, 100, 0, 42, 0xFF, 0xE1, 0, 5, 0x67, 100, 0, 42, 1, 1, 0, 2, 0x68, 3, 0xFD, 0xF8, 0xF8, 0]);
    }
}
