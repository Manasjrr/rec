//! Tampon circulaire de paquets compressés.
//!
//! La mémoire est découpée en blocs, pris quand le débit l'exige et recyclés :
//! aucune allocation par image, et rien n'est gardé au-delà de la durée utile.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug)]
pub struct Meta {
    /// Position en images (vidéo) ou en échantillons (audio) depuis l'origine.
    pub time: i64,
    /// Position du premier octet depuis l'origine, jamais réutilisée.
    off: u64,
    pub len: u32,
    pub key: bool,
}

pub struct Ring {
    capacity: u64,
    /// Durée à garder, dans l'unité de `Meta::time`.
    span: i64,
    holds: u32,
    /// Blocs consécutifs ; un paquet peut être à cheval sur plusieurs.
    blocks: VecDeque<Vec<u8>>,
    block: usize,
    /// Numéro du premier bloc depuis l'origine.
    base: u64,
    spare: Vec<Vec<u8>>,
    metas: VecDeque<Meta>,
    end: u64,
    #[cfg(test)]
    exhausted: bool,
}

impl Ring {
    /// Tampon borné à `capacity` octets, sans limite de durée.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity as u64,
            span: i64::MAX,
            holds: 0,
            blocks: VecDeque::new(),
            block: (capacity / 64).clamp(1 << 6, 1 << 20),
            base: 0,
            spare: Vec::new(),
            metas: VecDeque::new(),
            end: 0,
            #[cfg(test)]
            exhausted: false,
        }
    }

    /// Libère aussi ce qui est plus vieux que `span`, en gardant toujours l'image
    /// clé qui précède cette limite.
    pub fn with_span(capacity: usize, span: i64) -> Self {
        Self { span, ..Self::new(capacity) }
    }

    /// Pendant une sauvegarde, seul le manque de place efface des paquets.
    pub fn hold(&mut self) {
        self.holds += 1;
    }

    pub fn release(&mut self) {
        self.holds -= 1;
    }

    /// Ajoute un paquet formé de plusieurs morceaux, en écrasant les plus anciens.
    pub fn push(&mut self, time: i64, key: bool, parts: &[&[u8]]) {
        let len = parts.iter().map(|p| p.len()).sum::<usize>() as u64;
        if len == 0 || len > self.capacity {
            return;
        }
        while self.metas.front().is_some_and(|m| self.end + len - m.off > self.capacity) {
            self.metas.pop_front();
        }
        if key && self.holds == 0 {
            self.expire(time.saturating_sub(self.span));
        }
        self.recycle();
        if !self.reserve(self.end + len) {
            return;
        }
        let off = self.end;
        for p in parts {
            let mut p = *p;
            while !p.is_empty() {
                let b = &mut self.blocks[(self.end / self.block as u64 - self.base) as usize];
                let (now, later) = p.split_at(p.len().min(self.block - b.len()));
                b.extend_from_slice(now);
                self.end += now.len() as u64;
                p = later;
            }
        }
        self.metas.push_back(Meta { time, off, len: len as u32, key });
    }

    /// Retire les groupes d'images entiers dont la suite commence avant `limit`.
    fn expire(&mut self, limit: i64) {
        while let Some(n) = self
            .metas
            .iter()
            .take_while(|m| m.time <= limit)
            .skip(1)
            .position(|m| m.key)
        {
            self.metas.drain(..=n);
        }
    }

    /// Récupère les blocs dont plus aucun paquet ne se sert.
    fn recycle(&mut self) {
        let first = self.metas.front().map_or(self.end, |m| m.off);
        while (self.base + 1) * self.block as u64 <= first {
            let Some(mut b) = self.blocks.pop_front() else { break };
            self.base += 1;
            // Une petite réserve évite de rendre et de redemander sans cesse la même
            // mémoire ; le surplus retourne à Windows.
            if self.spare.len() <= self.blocks.len() / 32 {
                b.clear();
                self.spare.push(b);
            }
        }
    }

    /// Prépare les blocs jusqu'à la position `to`.
    fn reserve(&mut self, to: u64) -> bool {
        while (self.base + self.blocks.len() as u64) * (self.block as u64) < to {
            match self.spare.pop().or_else(|| self.alloc()) {
                Some(b) => self.blocks.push_back(b),
                // Mémoire du PC épuisée : on se contente de celle déjà obtenue.
                None if self.metas.pop_front().is_some() => self.recycle(),
                None => return false,
            }
        }
        true
    }

    fn alloc(&self) -> Option<Vec<u8>> {
        #[cfg(test)]
        if self.exhausted {
            return None;
        }
        let mut b = Vec::new();
        b.try_reserve_exact(self.block).ok()?;
        Some(b)
    }

    pub fn metas(&self) -> impl DoubleEndedIterator<Item = &Meta> + ExactSizeIterator {
        self.metas.iter()
    }

    /// Ajoute à `out` le contenu d'un paquet. Faux s'il a été écrasé entre-temps.
    pub fn read(&self, m: &Meta, out: &mut Vec<u8>) -> bool {
        if self.metas.front().is_none_or(|f| m.off < f.off) {
            return false;
        }
        let (mut at, end) = (m.off, m.off + m.len as u64);
        while at < end {
            let b = &self.blocks[(at / self.block as u64 - self.base) as usize];
            let from = (at % self.block as u64) as usize;
            let n = (b.len() - from).min((end - at) as usize);
            out.extend_from_slice(&b[from..from + n]);
            at += n as u64;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Première version, un seul bloc : sert de référence pour ce qui doit être gardé.
    struct Reference {
        size: usize,
        write: usize,
        metas: VecDeque<(i64, usize, usize)>,
    }

    impl Reference {
        fn push(&mut self, time: i64, len: usize) {
            if self.write + len > self.size {
                while self.metas.front().is_some_and(|m| m.1 >= self.write) {
                    self.metas.pop_front();
                }
                self.write = 0;
            }
            let (a, b) = (self.write, self.write + len);
            while self.metas.front().is_some_and(|m| m.1 < b && m.1 + m.2 > a) {
                self.metas.pop_front();
            }
            self.metas.push_back((time, a, len));
            self.write = b;
        }
    }

    fn data(time: i64, len: usize) -> Vec<u8> {
        (0..len).map(|i| (time as usize * 31 + i) as u8).collect()
    }

    fn check(r: &Ring) {
        let mut out = Vec::new();
        let mut prev = None;
        for m in r.metas() {
            out.clear();
            assert!(r.read(m, &mut out));
            assert_eq!(out, data(m.time, m.len as usize));
            assert!(prev.is_none_or(|p| p + 1 == m.time), "suite de paquets trouée");
            prev = Some(m.time);
        }
    }

    fn memory(r: &Ring) -> usize {
        (r.blocks.len() + r.spare.len()) * r.block
    }

    #[test]
    fn garde_au_moins_autant_qu_un_bloc_unique() {
        let mut r = Ring::new(10_000);
        let mut old = Reference { size: 10_000, write: 0, metas: VecDeque::new() };
        let mut seen = Vec::new();
        for i in 0..5000i64 {
            // Tailles très inégales, dont des paquets plus grands qu'un bloc.
            let len = 1 + (i * 7919 % if i % 50 == 0 { 3001 } else { 211 }) as usize;
            let d = data(i, len);
            r.push(i, i % 10 == 0, &[&d[..len / 2], &d[len / 2..]]);
            old.push(i, len);
            seen.push(*r.metas().last().unwrap());
            assert!(r.metas().next().unwrap().time <= old.metas[0].0);
            assert!(r.metas().map(|m| m.len as usize).sum::<usize>() <= 10_000);
            assert!(memory(&r) <= 10_000 + 2 * r.block);
            check(&r);
        }
        assert!(!r.read(&seen[0], &mut Vec::new()), "un paquet écrasé ne doit pas être relu");
    }

    #[test]
    fn rend_la_memoire_sans_raccourcir_la_duree() {
        let mut r = Ring::with_span(1_000_000, 300);
        for i in 0..6000i64 {
            // Une pointe de débit entre deux périodes calmes.
            let d = data(i, if (2000..3000).contains(&i) { 2000 } else { 100 });
            r.push(i, i % 60 == 0, &[&d]);
            let first = r.metas().next().unwrap();
            assert!(first.key && (first.time <= i - 300 || first.time == 0));
            assert!(first.time >= i - 300 - 120);
        }
        check(&r);
        assert!(memory(&r) < 100_000, "{}", memory(&r));
    }

    #[test]
    fn garde_la_derniere_image_cle_meme_lointaine() {
        let mut r = Ring::with_span(100_000, 50);
        (0..1000).for_each(|i| r.push(i, i == 0 || i == 980, &[&data(i, 10)]));
        assert_eq!(r.metas().next().unwrap().time, 0);
    }

    #[test]
    fn rien_n_expire_pendant_une_sauvegarde() {
        let mut r = Ring::with_span(100_000, 50);
        let fill = |r: &mut Ring, t: std::ops::Range<i64>| t.for_each(|i| r.push(i, i % 10 == 0, &[&data(i, 10)]));
        fill(&mut r, 0..100);
        let first = *r.metas().next().unwrap();
        r.hold();
        fill(&mut r, 100..1000);
        assert_eq!(r.metas().next().unwrap().time, first.time);
        r.release();
        fill(&mut r, 1000..1020);
        assert_eq!(r.metas().next().unwrap().time, 960);
        check(&r);
    }

    #[test]
    fn memoire_epuisee_recycle_les_plus_anciens() {
        let mut r = Ring::new(100_000);
        r.exhausted = true;
        r.push(0, true, &[&data(0, 10)]);
        assert_eq!(r.metas().len(), 0);
        r.exhausted = false;
        (0..200).for_each(|i| r.push(i, true, &[&data(i, 100)]));
        let before = memory(&r);
        r.exhausted = true;
        (200..2000).for_each(|i| r.push(i, true, &[&data(i, 100)]));
        assert!(memory(&r) <= before && r.metas().len() > 150);
        assert_eq!(r.metas().last().unwrap().time, 1999);
        check(&r);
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
