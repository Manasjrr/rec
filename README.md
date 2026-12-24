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

Il faut Windows 10 ou 11 et une carte NVIDIA (AV1 : RTX 40 ou plus récente). Les éditions N de
Windows ont aussi besoin du Media Feature Pack, gratuit chez Microsoft.

![Les réglages de rec : durée des clips, mémoire vive ou disque](docs/images/reglages.webp)

## Utilisation

1. Télécharge [rec.zip](https://github.com/Manasjrr/rec/releases/latest/download/rec.zip).
2. Clic droit dessus, « Extraire tout », dans un dossier que tu garderas, par exemple `C:\rec`.
3. Lance `rec.exe`. Si Windows affiche un avertissement, clique sur « Informations
   complémentaires », puis « Exécuter quand même » : les programmes ne sont pas signés.

Le dossier contient deux programmes, à laisser ensemble : `rec.exe` enregistre en permanence et
reste tout petit, `rec-ui.exe` est la fenêtre, ouverte seulement quand tu en as besoin.
Donne-leur un dossier à eux plutôt que Téléchargements : un fichier piégé qui s'y trouverait
pourrait être chargé à la place de ceux de Windows.

L'agent s'installe près de l'horloge : clic gauche pour les clips, clic droit pour le
menu. Les réglages (`config.json`) et le journal (`rec.log`) sont dans ce dossier.

| Commande | Effet |
|---|---|
| `rec.exe` | lance l'agent si besoin et ouvre l'interface |
| `rec.exe --agent` | agent seul |
| `rec.exe --save` | sauvegarde un clip |
| `rec.exe --short` | sauvegarde un clip court |
| `rec.exe --film` | commence un enregistrement, ou l'arrête |
| `rec.exe --pause` | met en pause, ou reprend |
| `rec.exe --quit` | arrête l'agent |

## Mise à jour

À l'ouverture de sa fenêtre, rec demande à GitHub s'il existe une version plus récente, et
l'annonce en haut. Le bouton est dans Réglages › Application. rec vérifie les fichiers reçus,
remplace les anciens et se relance ; les clips et les réglages ne bougent pas. La recherche
se coupe au même endroit.

Avant la version 0.2.0, il faut le faire une fois à la main : quitte rec, extrais `rec.zip` dans
son dossier en remplaçant les deux programmes, et garde `config.json`.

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
| `src/agent/audio.rs` | son du PC et micro |
| `src/ring.rs`, `src/store.rs` | tampon circulaire, en mémoire ou sur disque |
| `src/agent/clip.rs`, `src/mp4.rs` | sauvegarde sans réencodage |
| `src/agent/film.rs` | enregistrement du début à la fin, et sa récupération |
| `src/agent/game.rs` | détection du jeu |
| `src/agent/keys.rs` | raccourcis du clavier et de la souris |
| `src/update.rs` | recherche, vérification et installation des mises à jour |
| `src/bin/rec-ui/main.rs` | fenêtre, barre du haut, mémoire et sauvegarde |
| `src/bin/rec-ui/clips.rs`, `settings.rs` | bibliothèque et réglages |
| `src/bin/rec-ui/upgrade.rs` | mise à jour, vue de la fenêtre |
| `src/bin/rec-ui/look.rs` | couleurs, polices et commandes dessinées |

Choix techniques et mesures : [docs/ANALYSE.md](docs/ANALYSE.md).
