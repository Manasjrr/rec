//! Tampon circulaire de paquets compressés.
//!
//! La mémoire est découpée en blocs, pris quand le débit l'exige et recyclés :
//! aucune allocation par image, et rien n'est gardé au-delà de la durée utile.
//! En mode disque, chaque bloc plein part dans un fichier (`store`).
use crate::store::{Slab, Store, BLOCK};
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
pub struct Meta {
    /// Position en images (vidéo) ou en échantillons (audio) depuis l'origine.
    pub time: i64,
    /// Position du premier octet depuis l'origine, jamais réutilisée.
    off: u64,
    pub len: u32,
    pub key: bool,
}

impl Meta {
    /// Position qui suit ce paquet : celle du suivant si rien ne manque.
    pub fn end(&self) -> u64 {
        self.off + self.len as u64
    }
    pub fn follows(&self, end: u64) -> bool {
        self.off == end
    }
}

enum Block {
    Ram(Vec<u8>),
    Disk(Arc<Slab>),
}

pub struct Ring {
    capacity: u64,
    /// Octets permis en plus pendant une sauvegarde, rendus ensuite.
    slack: u64,
    /// Durée à garder, dans l'unité de `Meta::time`.
    span: i64,
    holds: u32,
    /// Blocs consécutifs ; un paquet peut être à cheval sur plusieurs.
    blocks: VecDeque<Block>,
    block: usize,
    /// Numéro du premier bloc depuis l'origine.
    base: u64,
    spare: Vec<Vec<u8>>,
    metas: VecDeque<Meta>,
    end: u64,
    /// Un paquet a été perdu : la suite est illisible jusqu'à la prochaine image clé.
    lost: bool,
    store: Option<Store>,
    #[cfg(test)]
    exhausted: bool,
}

impl Ring {
    /// Tampon borné à `capacity` octets, sans limite de durée.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity as u64,
            slack: 0,
            span: i64::MAX,
            holds: 0,
            blocks: VecDeque::new(),
            block: (capacity / 64).clamp(1 << 6, 1 << 20),
            base: 0,
            spare: Vec::new(),
            metas: VecDeque::new(),
            end: 0,
            lost: false,
            store: None,
            #[cfg(test)]
            exhausted: false,
        }
    }

    /// Libère aussi ce qui est plus vieux que `span`, en gardant toujours l'image
    /// clé qui précède cette limite.
    pub fn with_span(capacity: usize, span: i64) -> Self {
        Self { span, ..Self::new(capacity) }
    }

    /// Même tampon, dont les blocs pleins vont sur le disque.
    pub fn on(mut self, store: Option<Store>) -> Self {
        if store.is_some() {
            self.block = BLOCK;
        }
        self.store = store;
        self
    }

    /// Laisse à un disque en veille le temps de se réveiller : sans cette marge, le début
    /// d'un clip court serait effacé avant d'être lu.
    pub fn slack(mut self, bytes: u64) -> Self {
        self.slack = bytes;
        self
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
        let room = self.capacity + if self.holds > 0 { self.slack } else { 0 };
        while self.metas.front().is_some_and(|m| self.end + len - m.off > room) {
            self.metas.pop_front();
        }
        if key && self.holds == 0 {
            self.expire(time.saturating_sub(self.span));
        }
        self.recycle();
        self.lost &= !key;
        if self.lost || !self.reserve(self.end + len) {
            self.lost = true;
            return;
        }
        let off = self.end;
        for p in parts {
            let mut p = *p;
            while !p.is_empty() {
                let i = (self.end / self.block as u64 - self.base) as usize;
                let Block::Ram(b) = &mut self.blocks[i] else { unreachable!("bloc déjà rangé") };
                let (now, later) = p.split_at(p.len().min(self.block - b.len()));
                b.extend_from_slice(now);
                if let (true, Some(s)) = (b.len() == self.block, &self.store) {
                    self.blocks[i] = Block::Disk(s.put(std::mem::take(b)));
                }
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
            let Some(b) = self.blocks.pop_front() else { break };
            self.base += 1;
            let Block::Ram(mut b) = b else { continue };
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
                Some(b) => self.blocks.push_back(Block::Ram(b)),
                // Mémoire du PC épuisée : on se contente de celle déjà obtenue. Effacer
                // d'anciens paquets n'aiderait pas un disque trop lent.
                None if self.store.is_none() && self.metas.pop_front().is_some() => self.recycle(),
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
        if let Some(s) = &self.store {
            return s.buffer();
        }
        let mut b = Vec::new();
        b.try_reserve_exact(self.block).ok()?;
        Some(b)
    }

    pub fn metas(&self) -> impl DoubleEndedIterator<Item = &Meta> + ExactSizeIterator {
        self.metas.iter()
    }

    /// Paquets placés à partir de la position `off`.
    pub fn since(&self, off: u64) -> impl Iterator<Item = &Meta> {
        self.metas.range(self.metas.partition_point(|m| m.off < off)..)
    }

    /// Panne du disque qui porte le tampon.
    pub fn error(&self) -> Option<&str> {
        self.store.as_ref()?.error()
    }

    /// Copie dans `out` ce qui est en mémoire ; note dans `later` ce qui est sur le disque.
    fn gather(&self, m: &Meta, out: &mut Vec<u8>, later: &mut Vec<(Arc<Slab>, usize, usize)>) -> bool {
        if self.metas.front().is_none_or(|f| m.off < f.off) {
            return false;
        }
        let (mut at, end) = (m.off, m.end());
        while at < end {
            let from = (at % self.block as u64) as usize;
            let n = (self.block - from).min((end - at) as usize);
            match &self.blocks[(at / self.block as u64 - self.base) as usize] {
                Block::Ram(b) => out.extend_from_slice(&b[from..from + n]),
                Block::Disk(s) => later.push((s.clone(), from, n)),
            }
            at += n as u64;
        }
        true
    }
}

/// Ajoute à `out` le contenu d'un paquet. Faux s'il a été écrasé entre-temps.
/// Le tampon n'est jamais bloqué pendant une lecture du disque.
pub fn read(ring: &Mutex<Ring>, m: &Meta, out: &mut Vec<u8>) -> io::Result<bool> {
    let (at, mut later) = (out.len(), Vec::new());
    if !ring.lock().unwrap().gather(m, out, &mut later) {
        return Ok(false);
    }
    if !later.is_empty() {
        // Les blocs rangés précèdent toujours celui qui se remplit encore.
        let tail = out.split_off(at);
        for (s, from, n) in later {
            s.read(from, n, out)?;
        }
        out.extend(tail);
    }
    Ok(true)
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

    /// Lecture directe, pour les tests qui gardent le tampon sans verrou.
    fn get(r: &Ring, m: &Meta, out: &mut Vec<u8>) -> bool {
        let mut later = Vec::new();
        let ok = r.gather(m, out, &mut later);
        assert!(later.is_empty());
        ok
    }

    fn check(r: &Ring) {
        let mut out = Vec::new();
        let mut prev = None;
        for m in r.metas() {
            out.clear();
            assert!(get(r, m, &mut out));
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
        assert!(!get(&r, &seen[0], &mut Vec::new()), "un paquet écrasé ne doit pas être relu");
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
    fn marge_seulement_pendant_une_sauvegarde() {
        let mut r = Ring::new(1000).slack(500);
        let fill = |r: &mut Ring, t: std::ops::Range<i64>| t.for_each(|i| r.push(i, true, &[&data(i, 10)]));
        fill(&mut r, 0..100);
        r.hold();
        fill(&mut r, 100..150);
        assert_eq!(r.metas().len(), 150);
        fill(&mut r, 150..200);
        assert_eq!(r.metas().len(), 150);
        check(&r);
        r.release();
        fill(&mut r, 200..201);
        assert_eq!(r.metas().len(), 100);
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

    #[test]
    fn apres_une_perte_attend_une_image_cle() {
        let mut r = Ring::new(100_000);
        r.exhausted = true;
        r.push(0, true, &[&[1; 10]]);
        r.exhausted = false;
        r.push(1, false, &[&[2; 10]]);
        r.push(2, true, &[&[3; 10]]);
        r.push(3, false, &[&[4; 10]]);
        assert_eq!(r.metas().map(|m| m.time).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn sur_disque_rend_les_memes_paquets() {
        let dir = std::env::temp_dir().join(format!("rec-store-{}", std::process::id()));
        let store = Store::open(&dir).unwrap();
        // Six blocs au plus, une centaine écrits en tout : les cases doivent resservir.
        let ring = Mutex::new(Ring::with_span(6 << 20, i64::MAX).on(Some(store.clone())));
        let ram = Mutex::new(Ring::with_span(6 << 20, i64::MAX));
        let mut old = None;
        for i in 0..2000i64 {
            let len = 1 + (i * 7919 % if i % 50 == 0 { 1_500_001 } else { 40_001 }) as usize;
            let d = data(i, len);
            for r in [&ring, &ram] {
                r.lock().unwrap().push(i, i % 10 == 0, &[&d[..len / 2], &d[len / 2..]]);
            }
            let first = *ring.lock().unwrap().metas().next().unwrap();
            old.get_or_insert(first);
            if i % 100 == 99 {
                if i % 200 == 199 {
                    store.settle();
                }
                let all: Vec<_> = ring.lock().unwrap().metas().copied().collect();
                assert_eq!(all.len(), ram.lock().unwrap().metas().len());
                for m in &all {
                    let (mut a, mut b) = (vec![9], vec![9]);
                    assert!(read(&ring, m, &mut a).unwrap() && read(&ram, m, &mut b).unwrap());
                    assert!(a == b && a[1..] == data(m.time, m.len as usize));
                }
            }
        }
        assert!(!read(&ring, &old.unwrap(), &mut Vec::new()).unwrap());
        store.settle();
        assert!(store.slots() < 40, "{} cases", store.slots());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        drop((ring, store));
        // Le fichier disparaît avec le tampon, dès que le fil d'écriture a fini.
        let gone = (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            std::fs::read_dir(&dir).unwrap().count() == 0
        });
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(gone, "tampon oublié sur le disque");
    }
}
