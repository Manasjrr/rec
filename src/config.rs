//! Réglages, enregistrés dans `config.json` à côté de l'exécutable.
use serde::{Deserialize, Serialize};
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
    pub hotkey: Hotkey,
    /// Commence ou arrête un film.
    pub film_hotkey: Hotkey,
    pub clips_dir: PathBuf,
    pub autostart: bool,
    pub sound: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            duration_s: 120,
            buffer: Buffer::Memory,
            height: 0,
            fps: 60,
            codec: Codec::H264,
            bitrate_mbps: 20,
            monitor: String::new(),
            cursor: true,
            desktop_audio: true,
            mic: Mic::Off,
            hotkey: Hotkey { mods: 0x0002, vk: 0x77 }, // Ctrl+F8
            film_hotkey: Hotkey { mods: 0x0002, vk: 0x78 }, // Ctrl+F9
            clips_dir: PathBuf::new(),
            autostart: true,
            sound: true,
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

    pub fn load() -> Self {
        let mut c: Config = std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        c.sanitize();
        c
    }

    /// Écrit dans un fichier temporaire puis renomme : jamais de réglages tronqués.
    pub fn save(&self) -> std::io::Result<()> {
        let tmp = home().join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, Self::path())
    }

    pub fn sanitize(&mut self) {
        self.duration_s = self.duration_s.clamp(10, self.buffer.longest());
        self.fps = self.fps.clamp(15, 240);
        self.bitrate_mbps = self.bitrate_mbps.clamp(2, 150);
        if self.height != 0 {
            self.height = self.height.clamp(360, 4320) & !1;
        }
        if self.clips_dir.as_os_str().is_empty() {
            self.clips_dir = crate::win::default_clips_dir();
        }
    }

    /// Poids d'une durée de vidéo, sans le son.
    pub fn video_bytes(&self, seconds: u32) -> u64 {
        self.bitrate_mbps as u64 * 1_000_000 / 8 * seconds as u64
    }

    /// Capacité du tampon vidéo. La marge couvre les pics du débit variable et
    /// l'écart jusqu'à l'image clé précédente.
    pub fn video_ring_bytes(&self) -> usize {
        self.video_bytes(self.duration_s + 6) as usize * 11 / 10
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
    }
}
