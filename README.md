# rec

Enregistreur d'écran léger pour Windows : il garde les dernières minutes et les sauvegarde
en clip d'une simple combinaison de touches. Il enregistre aussi une partie entière.

![La bibliothèque de rec : le dernier clip en grand, les autres rangés par jeu et par jour](docs/images/clips.webp)

## Pourquoi

Je voulais des clips comme avec GeForce ou Medal, mais avec le moins de ressources
possible. D'où Rust, et une image qui ne quitte pas la carte graphique : environ 3 % d'un
cœur du processeur, mesuré hors jeu ([mesures](docs/ANALYSE.md)).

## Ce qu'il fait

- Image et son du PC, micro en option (mélangé ou sur une piste séparée)
- Clip des dernières minutes : Ctrl + F8 par défaut
- Enregistrement du début à la fin : Ctrl + F9 pour commencer, puis pour arrêter. Les clips
  restent possibles pendant ce temps, et si rec plante, l'enregistrement
  est récupéré au lancement
- Minutes gardées en mémoire vive (10 s à 20 min) ou sur le disque (jusqu'à 1 h)
- Définition, images par seconde, débit et format (H.264, HEVC, AV1) réglables
- Raccourcis au choix, au clavier ou avec les boutons de la souris : clip, clip court,
  enregistrement, pause, ouvrir rec
- Mise à jour depuis les réglages, en un clic
- Lancement au démarrage de Windows
- Clips rangés par jeu puis par date, avec miniatures

Il faut Windows 10 ou 11 et une carte graphique NVIDIA, AMD ou Intel, avec un pilote à jour.
L'AV1 demande une carte récente (RTX 40, RX 7000, Intel Arc). Les éditions N de Windows ont
aussi besoin du Media Feature Pack, gratuit chez Microsoft.

**AMD et Intel, c'est nouveau** : pas encore essayé sur une vraie carte de ces marques. Si rec
n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le
nom de ta carte et le contenu de `rec.log` (efface ton nom s'il apparaît dans un dossier).

![Les réglages de rec : durée des clips, mémoire vive ou disque](docs/images/reglages.webp)

## Utilisation

Ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

C'est tout : rec se télécharge, s'ajoute au menu Démarrer et s'ouvre. La ligne lance
[installer.ps1](installer.ps1), une page de code que tu peux lire avant.

**Sans commande :** télécharge
[rec.exe](https://github.com/Manasjrr/rec/releases/latest/download/rec.exe), mets-le dans un
dossier à lui, par exemple `C:\rec`, et lance-le. Windows affiche alors un avertissement, parce
que rec n'est pas signé et encore peu téléchargé : clique sur « Informations complémentaires »,
puis « Exécuter quand même ». Évite de le laisser dans Téléchargements : un fichier piégé qui
s'y trouverait pourrait être chargé à la place de ceux de Windows.

rec s'installe près de l'horloge : clic gauche pour les clips, clic droit pour le menu. Les
réglages (`config.json`) et le journal (`rec.log`) sont à côté de `rec.exe`, dans
`%LOCALAPPDATA%\Programs\rec` avec la commande.

| Commande | Effet |
|---|---|
| `rec.exe` | lance l'agent si besoin et ouvre la fenêtre |
| `rec.exe --agent` | agent seul |
| `rec.exe --ui` | fenêtre seule |
| `rec.exe --save` | sauvegarde un clip |
| `rec.exe --short` | sauvegarde un clip court |
| `rec.exe --film` | commence un enregistrement, ou l'arrête |
| `rec.exe --pause` | met en pause, ou reprend |
| `rec.exe --quit` | arrête l'agent |

## Mise à jour

À l'ouverture de sa fenêtre, rec demande à GitHub s'il existe une version plus récente, et
l'annonce en haut. Le bouton est dans Réglages › Application. rec vérifie le fichier reçu,
remplace l'ancien et se relance ; les clips et les réglages ne bougent pas. La recherche
se coupe au même endroit.

Avant la version 0.2.0, il faut le faire une fois à la main : quitte rec, remplace `rec.exe` dans
son dossier, et garde `config.json`. `rec-ui.exe` ne sert plus depuis la 0.3.0.

## Compilation

```
cargo build --release
cargo test
```

Pour publier une version : changer `version` dans `Cargo.toml` et `docs/NOUVEAUTES.md`, puis
envoyer l'étiquette `v` suivie du numéro. GitHub teste, compile et publie
(`.github/workflows/version.yml`).

## Organisation du code

| Fichier | Rôle |
|---|---|
| `src/agent/video.rs` | capture de l'écran, curseur, conversion sur le GPU |
| `src/nvenc/` | encodeur NVIDIA |
| `src/agent/mf.rs` | encodeur AMD et Intel, par Windows |
| `src/agent/audio.rs` | son du PC et micro |
| `src/ring.rs`, `src/store.rs` | tampon circulaire, en mémoire ou sur disque |
| `src/agent/clip.rs`, `src/mp4.rs` | sauvegarde sans réencodage |
| `src/agent/film.rs` | enregistrement du début à la fin, et sa récupération |
| `src/agent/game.rs` | détection du jeu |
| `src/agent/keys.rs` | raccourcis du clavier et de la souris |
| `src/update.rs` | recherche, vérification et installation des mises à jour |
| `src/main.rs` | choix entre l'agent, la fenêtre et les commandes |
| `src/ui/mod.rs` | fenêtre, barre du haut, mémoire et sauvegarde |
| `src/ui/clips.rs`, `settings.rs` | bibliothèque et réglages |
| `src/ui/upgrade.rs` | mise à jour, vue de la fenêtre |
| `src/ui/look.rs` | couleurs, polices et commandes dessinées |
| `installer.ps1` | première installation |

Choix techniques et mesures : [docs/ANALYSE.md](docs/ANALYSE.md).
