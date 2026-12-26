//! Tampon sur disque : un fichier temporaire découpé en cases, écrit par un fil à part.
//!
//! La capture dépose un bloc plein et repart aussitôt ; elle n'attend jamais le disque.
//! Une case redevient libre quand plus personne ne lit son bloc.
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_FLAG_DELETE_ON_CLOSE, FILE_GENERIC_READ, FILE_GENERIC_WRITE};

/// Taille d'un bloc, et d'une case du fichier.
pub const BLOCK: usize = 1 << 20;
/// Blocs en attente d'écriture au-delà desquels le disque est jugé trop lent.
const BACKLOG: usize = 256;
const PREFIX: &str = "rec-tampon-";

struct Shelf {
    file: File,
    /// Cases rendues, puis première case jamais utilisée.
    free: Mutex<(Vec<u32>, u32)>,
    spare: Mutex<Vec<Vec<u8>>>,
    waiting: AtomicUsize,
    error: OnceLock<String>,
}

/// Bloc rangé dans une case ; il reste aussi en mémoire tant qu'il n'est pas écrit.
pub struct Slab {
    shelf: Arc<Shelf>,
    slot: u32,
    data: Mutex<Option<Arc<Vec<u8>>>>,
}

impl Slab {
    pub fn read(&self, from: usize, n: usize, out: &mut Vec<u8>) -> io::Result<()> {
        let waiting = self.data.lock().unwrap().clone();
        if let Some(d) = waiting {
            out.extend_from_slice(&d[from..from + n]);
            return Ok(());
        }
        let at = out.len();
        out.resize(at + n, 0);
        let (mut done, base) = (0, self.slot as u64 * BLOCK as u64 + from as u64);
        while done < n {
            match self.shelf.file.seek_read(&mut out[at + done..], base + done as u64)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                k => done += k,
            }
        }
        Ok(())
    }
}

impl Drop for Slab {
    fn drop(&mut self) {
        self.shelf.free.lock().unwrap().0.push(self.slot);
    }
}

/// Efface les tampons laissés par une coupure de courant. Un tampon encore ouvert refuse
/// d'être effacé.
pub fn sweep(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = f.file_name();
        if n.to_str().is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".tmp")) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[derive(Clone)]
pub struct Store {
    shelf: Arc<Shelf>,
    queue: Sender<Arc<Slab>>,
}

impl Store {
    /// Ouvre un tampon neuf dans `dir`. Windows l'efface à la fermeture, même après un plantage.
    pub fn open(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        sweep(dir);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE).0)
            .share_mode(0)
            .attributes(FILE_ATTRIBUTE_HIDDEN.0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(dir.join(format!("{PREFIX}{}-{}.tmp", std::process::id(), crate::win::now())))?;
        let shelf = Arc::new(Shelf {
            file,
            free: Default::default(),
            spare: Default::default(),
            waiting: AtomicUsize::new(0),
            error: OnceLock::new(),
        });
        let (queue, jobs) = channel::<Arc<Slab>>();
        std::thread::Builder::new().name("tampon".into()).spawn(move || {
            for s in jobs {
                let Some(d) = s.data.lock().unwrap().clone() else { continue };
                // Plus personne n'attend ce bloc : inutile de l'écrire.
                if Arc::strong_count(&s) > 1 {
                    let (mut done, base) = (0, s.slot as u64 * BLOCK as u64);
                    while done < d.len() {
                        match s.shelf.file.seek_write(&d[done..], base + done as u64) {
                            Ok(k) if k > 0 => done += k,
                            r => {
                                let e = r.err().map_or("écriture refusée".into(), |e| e.to_string());
                                let _ = s.shelf.error.set(e);
                                break;
                            }
                        }
                    }
                    if done == d.len() {
                        *s.data.lock().unwrap() = None;
                    }
                }
                s.shelf.waiting.fetch_sub(1, Relaxed);
                if let Ok(mut b) = Arc::try_unwrap(d) {
                    b.clear();
                    let mut spare = s.shelf.spare.lock().unwrap();
                    if spare.len() < 4 {
                        spare.push(b);
                    }
                }
            }
        })?;
        Ok(Self { shelf, queue })
    }

    /// Bloc vide, recyclé si possible. Rien si le disque ne suit plus.
    pub fn buffer(&self) -> Option<Vec<u8>> {
        if self.shelf.waiting.load(Relaxed) >= BACKLOG || self.shelf.error.get().is_some() {
            return None;
        }
        self.shelf.spare.lock().unwrap().pop().or_else(|| {
            let mut b = Vec::new();
            b.try_reserve_exact(BLOCK).ok()?;
            Some(b)
        })
    }

    /// Confie un bloc plein au fil d'écriture.
    pub fn put(&self, b: Vec<u8>) -> Arc<Slab> {
        let slot = {
            let mut f = self.shelf.free.lock().unwrap();
            f.0.pop().unwrap_or_else(|| {
                f.1 += 1;
                f.1 - 1
            })
        };
        let s = Arc::new(Slab { shelf: self.shelf.clone(), slot, data: Mutex::new(Some(Arc::new(b))) });
        self.shelf.waiting.fetch_add(1, Relaxed);
        let _ = self.queue.send(s.clone());
        s
    }

    /// Première erreur d'écriture : le tampon n'est alors plus utilisable.
    pub fn error(&self) -> Option<&str> {
        self.shelf.error.get().map(String::as_str)
    }

    #[cfg(test)]
    pub fn slots(&self) -> u32 {
        self.shelf.free.lock().unwrap().1
    }

    #[cfg(test)]
    pub fn settle(&self) {
        while self.shelf.waiting.load(Relaxed) > 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une coupure de courant laisse un tampon caché : il s'efface, jamais celui en service.
    #[test]
    fn vieux_tampon_efface() {
        let dir = std::env::temp_dir().join(format!("rec-balai-{}", std::process::id()));
        let s = Store::open(&dir).unwrap();
        s.put(vec![7; BLOCK]);
        s.settle();
        std::fs::write(dir.join(format!("{PREFIX}1-1.tmp")), b"x").unwrap();
        std::fs::write(dir.join("autre.tmp"), b"x").unwrap();
        let names = || {
            let mut v: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        assert_eq!(names().len(), 3);
        sweep(&dir);
        assert!(names().len() == 2 && names()[0] == "autre.tmp" && !names()[1].ends_with("-1-1.tmp"));
        drop(s);
        std::fs::remove_file(dir.join("autre.tmp")).unwrap();
        // Le fil d'écriture ferme le fichier juste après.
        assert!((0..100).any(|_| { std::thread::sleep(std::time::Duration::from_millis(20)); std::fs::remove_dir(&dir).is_ok() }));
    }
}
