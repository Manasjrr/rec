//! Tampon circulaire de paquets compressés.
//!
//! Un seul bloc mémoire, alloué une fois : aucune allocation par image.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
pub struct Meta {
    /// Position en images (vidéo) ou en échantillons (audio) depuis l'origine.
    pub time: i64,
    /// Numéro du paquet, jamais réutilisé.
    pub seq: u64,
    off: usize,
    pub len: usize,
    pub key: bool,
}

pub struct Ring {
    buf: Vec<u8>,
    metas: VecDeque<Meta>,
    write: usize,
    next_seq: u64,
}

impl Ring {
    pub fn new(capacity: usize) -> Self {
        // `vec![0; n]` réserve l'espace ; Windows ne fournit les pages qu'à l'écriture.
        Self { buf: vec![0; capacity], metas: VecDeque::new(), write: 0, next_seq: 0 }
    }

    /// Ajoute un paquet formé de plusieurs morceaux, en écrasant les plus anciens.
    pub fn push(&mut self, time: i64, key: bool, parts: &[&[u8]]) {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        if len == 0 || len > self.buf.len() {
            return;
        }
        if self.write + len > self.buf.len() {
            // Pas de paquet coupé en deux : la fin du bloc est abandonnée.
            while self.metas.front().is_some_and(|m| m.off >= self.write) {
                self.metas.pop_front();
            }
            self.write = 0;
        }
        let (a, b) = (self.write, self.write + len);
        while self.metas.front().is_some_and(|m| m.off < b && m.off + m.len > a) {
            self.metas.pop_front();
        }
        let mut at = a;
        for p in parts {
            self.buf[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        self.metas.push_back(Meta { time, seq: self.next_seq, off: a, len, key });
        self.next_seq += 1;
        self.write = b;
    }

    pub fn metas(&self) -> impl DoubleEndedIterator<Item = &Meta> + ExactSizeIterator {
        self.metas.iter()
    }

    /// Contenu d'un paquet, ou `None` s'il a été écrasé entre-temps.
    pub fn get(&self, m: &Meta) -> Option<&[u8]> {
        let first = self.metas.front()?.seq;
        (m.seq >= first && m.seq < self.next_seq).then(|| &self.buf[m.off..m.off + m.len])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garde_les_plus_recents_et_leur_contenu() {
        let mut r = Ring::new(1000);
        let mut seen = Vec::new();
        for i in 0..500i64 {
            let len = 1 + (i * 37 % 91) as usize;
            let data = vec![i as u8; len];
            r.push(i, i % 10 == 0, &[&data[..len / 2], &data[len / 2..]]);
            seen.push(*r.metas().last().unwrap());
            let mut prev = None;
            for m in r.metas() {
                assert_eq!(r.get(m).unwrap(), vec![m.time as u8; m.len].as_slice());
                assert!(prev.is_none_or(|p| m.seq == p + 1), "suite de paquets trouée");
                prev = Some(m.seq);
            }
            assert_eq!(prev, Some(i as u64));
        }
        assert!(r.metas().len() > 5);
        assert!(r.get(&seen[0]).is_none(), "un paquet écrasé ne doit pas être relu");
    }

    #[test]
    fn ignore_un_paquet_trop_gros() {
        let mut r = Ring::new(10);
        r.push(0, true, &[&[1; 11]]);
        assert_eq!(r.metas().len(), 0);
        r.push(1, true, &[&[2; 10]]);
        r.push(2, true, &[&[3; 10]]);
        assert_eq!(r.metas().map(|m| m.time).collect::<Vec<_>>(), [2]);
    }
}
