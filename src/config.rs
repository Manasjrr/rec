//! Réglages, enregistrés dans `config.json` à côté de l'exécutable.
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mic {
    Off,
    /// Voix mélangée au son du PC.
    Mixed,
    /// Voix sur une seconde piste, pratique au montage.
    Separate,
}

/// Où attendent les dernières minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Buffer {
    Memory,
    /// Fichier temporaire, sur le disque des clips.
    Disk,
}

impl Buffer {
    /// Durée la plus longue qu'on peut garder, en secondes.
    pub fn longest(self) -> u32 {
        if self == Buffer::Disk { 3600 } else { 1200 }
    }
}

/// Raccourci global : modificateurs `MOD_*` et code de touche virtuelle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

impl Hotkey {
    pub const NONE: Self = Self { mods: 0, vk: 0 };

    pub fn is_set(self) -> bool {
        self.vk != 0
    }
    /// Molette ou bouton de côté.
    pub fn is_mouse(self) -> bool {
        matches!(self.vk, 4..=6)
    }
}

/// Ce qu'un raccourci peut déclencher. L'ordre sert de numéro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Save,
    Short,
    Film,
    Pause,
    Open,
}

impl Action {
    pub const ALL: [Self; 5] = [Self::Save, Self::Short, Self::Film, Self::Pause, Self::Open];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub duration_s: u32,
    pub buffer: Buffer,
    /// Hauteur de sortie ; 0 garde celle de l'écran.
    pub height: u32,
    pub fps: u32,
    pub codec: Codec,
    pub bitrate_mbps: u32,
    /// Nom DXGI de l'écran (`\\.\DISPLAY1`) ; vide pour l'écran principal.
    pub monitor: String,
    pub cursor: bool,
    pub desktop_audio: bool,
    pub mic: Mic,
    /// Micro choisi, et son nom pour l'annoncer s'il est débranché ; vides pour celui de Windows.
    pub mic_id: String,
    pub mic_name: String,
    pub hotkey: Hotkey,
    /// Commence ou arrête un film.
    pub film_hotkey: Hotkey,
    /// Clip court : les `short_s` dernières secondes.
    pub short_hotkey: Hotkey,
    pub short_s: u32,
    pub pause_hotkey: Hotkey,
    pub open_hotkey: Hotkey,
    pub clips_dir: PathBuf,
    pub autostart: bool,
    pub sound: bool,
    /// Demander à GitHub s'il existe une version plus récente, à l'ouverture de la fenêtre.
    pub updates: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            duration_s: 120,
            buffer: Buffer::Disk,
            height: 0,
            fps: 60,
            codec: Codec::H264,
            bitrate_mbps: 20,
            monitor: String::new(),
            cursor: true,
            desktop_audio: true,
            mic: Mic::Mixed,
            mic_id: String::new(),
            mic_name: String::new(),
            hotkey: Hotkey { mods: 0x0002, vk: 0x77 }, // Ctrl+F8
            film_hotkey: Hotkey { mods: 0x0002, vk: 0x78 }, // Ctrl+F9
            short_hotkey: Hotkey::NONE,
            short_s: 30,
            pause_hotkey: Hotkey::NONE,
            open_hotkey: Hotkey::NONE,
            clips_dir: PathBuf::new(),
            autostart: true,
            sound: true,
            updates: true,
        }
    }
}

/// Dossier des réglages et du journal. `REC_HOME` permet de tester à part.
pub fn home() -> PathBuf {
    if let Some(p) = std::env::var_os("REC_HOME") {
        return p.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

impl Config {
    fn path() -> PathBuf {
        home().join("config.json")
    }

    /// Réglages enregistrés, ou ceux d'origine au premier lancement. Rien si un autre
    /// programme (antivirus, sauvegarde) tient le fichier plus de deux secondes : repartir
    /// de ceux d'origine ferait perdre les vrais au prochain enregistrement.
    pub fn load() -> Option<Self> {
        let mut c = Self::read(&Self::path())?;
        c.sanitize();
        Some(c)
    }

    /// Le fichier des réglages peut être lu en ce moment.
    pub fn reachable() -> bool {
        std::fs::File::open(Self::path()).is_ok()
    }

    fn read(path: &Path) -> Option<Self> {
        let bytes = (0..40).find_map(|_| match std::fs::read(path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
                None
            }
        })?;
        if bytes.is_empty() {
            return Some(Self::default());
        }
        // Certains éditeurs ajoutent cette marque au début du fichier.
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        Some(serde_json::from_slice(text).unwrap_or_else(|e| {
            // Gardé à côté : le prochain enregistrement des réglages l'écraserait.
            let _ = std::fs::write(path.with_extension("json.illisible"), &bytes);
            crate::win::log(format!("réglages en partie illisibles, ceux d'origine les remplacent : {e}"));
            Self::salvage(text)
        }))
    }

    /// Garde chaque réglage lisible : une valeur inconnue ne fait pas oublier les autres.
    fn salvage(text: &[u8]) -> Self {
        let mut good = serde_json::Map::new();
        if let Ok(serde_json::Value::Object(all)) = serde_json::from_slice(text) {
            for (k, v) in all {
                let one = serde_json::Map::from_iter([(k.clone(), v.clone())]);
                if serde_json::from_value::<Self>(one.into()).is_ok() {
                    good.insert(k, v);
                }
            }
        }
        serde_json::from_value(good.into()).unwrap_or_default()
    }

    /// Écrit dans un fichier temporaire puis renomme : jamais de réglages tronqués, même si
    /// le courant est coupé juste après.
    pub fn save(&self) -> std::io::Result<()> {
        let tmp = home().join("config.json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(tmp, Self::path())
    }

    pub fn sanitize(&mut self) {
        self.duration_s = self.duration_s.clamp(10, self.buffer.longest());
        self.short_s = self.short_s.clamp(5, 300);
        self.fps = self.fps.clamp(15, 240);
        self.bitrate_mbps = self.bitrate_mbps.clamp(2, 150);
        if self.height != 0 {
            self.height = self.height.clamp(360, 4320) & !1;
        }
        if self.clips_dir.as_os_str().is_empty() {
            self.clips_dir = crate::win::default_clips_dir();
        }
        // Un raccourci ne sert qu'à une action : la première le garde.
        for (i, a) in Action::ALL.into_iter().enumerate() {
            if Action::ALL[..i].iter().any(|b| self.key(*b) == self.key(a)) {
                *self.key_mut(a) = Hotkey::NONE;
            }
        }
    }

    pub fn key(&self, a: Action) -> Hotkey {
        match a {
            Action::Save => self.hotkey,
            Action::Short => self.short_hotkey,
            Action::Film => self.film_hotkey,
            Action::Pause => self.pause_hotkey,
            Action::Open => self.open_hotkey,
        }
    }

    pub fn key_mut(&mut self, a: Action) -> &mut Hotkey {
        match a {
            Action::Save => &mut self.hotkey,
            Action::Short => &mut self.short_hotkey,
            Action::Film => &mut self.film_hotkey,
            Action::Pause => &mut self.pause_hotkey,
            Action::Open => &mut self.open_hotkey,
        }
    }

    /// Poids maximal d'une durée de vidéo, sans le son. Un jeu très animé reste au plafond de
    /// l'encodeur, 1,5 fois le débit moyen.
    pub fn video_bytes(&self, seconds: u32) -> u64 {
        self.bitrate_mbps as u64 * 1_000_000 / 8 * 3 / 2 * seconds as u64
    }

    /// Capacité du tampon vidéo, prise seulement au besoin : la durée et l'écart jusqu'à
    /// l'image clé précédente, même au débit maximal.
    pub fn video_ring_bytes(&self) -> usize {
        self.video_bytes(self.duration_s + 6) as usize
    }

    /// Ce qui impose de relancer la capture (et donc de vider le tampon).
    pub fn same_capture(&self, o: &Config) -> bool {
        self.duration_s == o.duration_s
            && self.buffer == o.buffer
            && (self.buffer == Buffer::Memory || self.clips_dir == o.clips_dir)
            && self.height == o.height
            && self.fps == o.fps
            && self.codec == o.codec
            && self.bitrate_mbps == o.bitrate_mbps
            && self.monitor == o.monitor
            && self.cursor == o.cursor
            && self.desktop_audio == o.desktop_audio
            && self.mic == o.mic
            && (self.mic == Mic::Off || self.mic_id == o.mic_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anciens_reglages_et_raccourcis_en_double() {
        // Écrit par une version sans les nouveaux raccourcis, avec celui des films déjà pris.
        let mut c: Config = serde_json::from_str(r#"{"hotkey":{"mods":2,"vk":120},"clips_dir":"X"}"#).unwrap();
        c.sanitize();
        assert_eq!(c.hotkey, Hotkey { mods: 2, vk: 120 });
        assert!(!c.film_hotkey.is_set() && !c.short_hotkey.is_set());
        assert!(c.updates && c.short_s == 30);
    }

    /// Changer de micro ne vide la mémoire que s'il est enregistré.
    #[test]
    fn micro_choisi() {
        let a = Config { mic: Mic::Mixed, ..Config::default() };
        assert!(!a.same_capture(&Config { mic_id: "x".into(), ..a.clone() }));
        let a = Config { mic: Mic::Off, ..Config::default() };
        assert!(a.same_capture(&Config { mic_id: "x".into(), ..a.clone() }));
    }

    /// Sans choix enregistré, le mode le plus léger en mémoire. Un choix fait est gardé.
    #[test]
    fn disque_par_defaut() {
        let read = |t: &str| serde_json::from_str::<Config>(t).unwrap().buffer;
        assert!(read(r#"{"duration_s":120}"#) == Buffer::Disk);
        assert!(read(r#"{"buffer":"Memory"}"#) == Buffer::Memory);
    }

    /// Une première installation garde la voix et démarre avec Windows ; un choix fait est gardé.
    #[test]
    fn voix_et_demarrage_par_defaut() {
        let c = Config::default();
        assert!(c.mic == Mic::Mixed && c.autostart);
        let c: Config = serde_json::from_str(r#"{"mic":"Off","autostart":false}"#).unwrap();
        assert!(c.mic == Mic::Off && !c.autostart);
    }

    /// Une partie très animée, au débit maximal d'un bout à l'autre, garde toute la durée.
    #[test]
    fn duree_tenue_au_debit_maximal() {
        let c = Config { duration_s: 120, fps: 60, bitrate_mbps: 22, ..Config::default() };
        let mut r = crate::ring::Ring::with_span(c.video_ring_bytes(), (c.duration_s as i64 + 2) * 60);
        let frame = vec![0u8; 22_000_000 / 8 * 3 / 2 / 60];
        for i in 0..60 * 200i64 {
            r.push(i, i % 120 == 0, &[&frame]);
        }
        let held = r.metas().next_back().unwrap().time - r.metas().next().unwrap().time;
        assert!(held >= 120 * 60, "{} s", held / 60);
    }

    #[test]
    fn reglages_illisibles_gardes_a_cote() {
        let dir = std::env::temp_dir().join(format!("rec-reglages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        assert!(Config::read(&p) == Some(Config::default()));
        std::fs::write(&p, "{ coupé").unwrap();
        assert!(Config::read(&p) == Some(Config::default()));
        assert_eq!(std::fs::read(dir.join("config.json.illisible")).unwrap(), std::fs::read(&p).unwrap());
        // Une valeur d'une autre version ne fait perdre qu'elle.
        std::fs::write(&p, "\u{feff}{\"codec\":\"Vvc\",\"fps\":-1,\"clips_dir\":\"X\",\"autostart\":false,\"neuf\":1}").unwrap();
        let wanted = Config { clips_dir: "X".into(), autostart: false, ..Config::default() };
        assert!(Config::read(&p) == Some(wanted));
        // Fichier tenu par un autre programme : surtout pas les réglages d'origine.
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::File::options().write(true).share_mode(0).open(&p).unwrap();
        assert!(Config::read(&p).is_none());
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
