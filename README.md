![rec : appuie après l'action, pas avant. rec garde tes dernières minutes de jeu, Ctrl + F8 en fait un clip.](docs/images/bandeau.webp)

**Windows 10 et 11 · gratuit et open source, sans pub ni filigrane · en français**

## Installer

Ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

C'est tout : rec s'ajoute au menu Démarrer et s'ouvre, sans avertissement de Windows. La ligne lance
[installer.ps1](installer.ps1), une page de code que tu peux lire avant.

<details>
<summary>Je préfère télécharger rec.exe moi-même</summary>

Télécharge [rec.exe](https://github.com/Manasjrr/rec/releases/latest/download/rec.exe), mets-le dans
un dossier à lui, par exemple `C:\rec`, et lance-le.

Windows affiche alors un avertissement, parce que rec n'est pas signé et encore peu téléchargé :
clique sur « Informations complémentaires », puis « Exécuter quand même ». Si le Contrôle intelligent
des applications (Smart App Control) de Windows 11 est activé, il peut bloquer rec pour la même raison.

Évite de le laisser dans Téléchargements : un fichier piégé qui s'y trouverait pourrait être chargé à
la place de ceux de Windows.

</details>

![La bibliothèque de rec : le dernier clip en grand, les autres rangés par jeu et par jour](docs/images/clips.webp)

## Face à ShadowPlay et Medal

![Tableau comparatif de rec, ShadowPlay et Medal. Le même tableau est en texte juste en dessous.](docs/images/comparatif.webp)

<details>
<summary>Le même tableau en texte, avec les sources</summary>

| | rec | ShadowPlay | Medal |
|---|---|---|---|
| Mémoire vive | **50 à 60 Mo** | 245 Mo | [100 à 400 Mo](https://medal.tv/features) |
| Taille | **6,4 Mo** | 611 Mo | 131 Mo |
| Clip le plus long | **1 h** | [20 min](https://www.digitaltrends.com/computing/use-nvidia-shadowplay-for-recording-gameplay/) | [10 min](https://medal.tv/features) |
| Où attendent tes minutes | disque ou mémoire vive | [disque](https://nlog.us/articles/is-nvidia-instant-replay-wearing-out-your-ssd) | [disque ou mémoire vive](https://support.medal.tv/support/solutions/articles/48001165759-what-is-the-recording-buffer-) |
| Images perdues en jeu | 1 à 2 % | [1 à 3 %](https://gamerhardware.org/how-to-record-gameplay-pc/) | [4 à 8 %](https://gamerhardware.org/how-to-record-gameplay-pc/) |
| Cartes graphiques | NVIDIA, AMD, Intel | NVIDIA | [NVIDIA, AMD, Intel](https://medal.tv/features) |
| Publicité, filigrane | aucun | aucun | [oui, sauf abonnement](https://medal.tv/premium) |
| Montage et partage en ligne | oui | non | oui |

Comment c'est mesuré : [docs/ANALYSE.md](docs/ANALYSE.md#7-comparatif-du-readme).

</details>

## Ce que rec sait faire

- **Un clip des dernières minutes**, de 10 s à 1 h, avec le son du PC et ta voix
  (elle se coupe dans Réglages › Son)
- **L'enregistrement d'une partie entière** : Ctrl + F9 pour commencer, puis pour arrêter. Si rec
  plante, il est récupéré au lancement
- **Le partage par un lien** : ton clip se regarde dans le navigateur ou dans Discord
- **Le montage dans le navigateur** : garde le bon moment, à l'image près et sans perte de qualité, avec
  ou sans le son
- **Des raccourcis au choix**, au clavier ou à la souris, même en jeu
- **Des clips rangés tout seuls**, par jeu puis par date
- **La qualité que tu veux** : définition, images par seconde, débit, H.264, HEVC ou AV1
- **Un PC tranquille** : 50 à 60 Mo de mémoire vive et 0,3 % du processeur. Je voulais des clips
  comme avec GeForce ou Medal avec le moins de ressources possible, d'où Rust et une image qui ne
  quitte pas la carte graphique

![Les réglages de rec : durée des clips, disque ou mémoire vive](docs/images/reglages.webp)

## Avant de commencer

Il faut une carte graphique NVIDIA, AMD ou Intel, avec un pilote à jour. L'AV1 demande une carte
récente (RTX 40, RX 7000, Intel Arc). Les éditions N de Windows ont aussi besoin du Media Feature Pack,
gratuit chez Microsoft.

**AMD et Intel, c'est nouveau** : si rec n'enregistre pas chez toi, ouvre un
[ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`
(efface ton nom s'il apparaît dans un dossier).

rec s'installe près de l'horloge : clic gauche pour les clips, clic droit pour le menu.

<details>
<summary>Partage par un lien</summary>

Aucun clip ne part de ton PC sans que tu cliques sur « Partager ». Il est alors copié sur
rec.arthurtheard.com, et toute personne qui a le lien peut le voir. Tes liens sont dans
Réglages › Application : tu peux les copier, ou les supprimer quand tu veux.

Un clip peut faire jusqu'à 1 Go. Un lien que personne n'ouvre pendant 30 jours s'efface.

</details>

<details>
<summary>Mise à jour</summary>

À l'ouverture de sa fenêtre, rec demande à GitHub s'il existe une version plus récente, et
l'annonce en haut. Le bouton est dans Réglages › Application. rec vérifie le fichier reçu,
remplace l'ancien et se relance ; les clips et les réglages ne bougent pas. La recherche
se coupe au même endroit.

Avant la version 0.2.0, il faut le faire une fois à la main : quitte rec, remplace `rec.exe` dans
son dossier, et garde `config.json`. `rec-ui.exe` ne sert plus depuis la 0.3.0.

</details>

<details>
<summary>Commandes et fichiers</summary>

Les réglages (`config.json`) et le journal (`rec.log`) sont à côté de `rec.exe`, dans
`%LOCALAPPDATA%\Programs\rec` après l'installation par la ligne.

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

</details>

<details>
<summary>Compiler et publier</summary>

```
cargo build --release
cargo test
```

Pour publier une version : changer `version` dans `Cargo.toml` et `docs/NOUVEAUTES.md`, puis
envoyer l'étiquette `v` suivie du numéro. GitHub teste, compile et publie
(`.github/workflows/version.yml`).

</details>

<details>
<summary>Organisation du code</summary>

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
| `src/share.rs`, `src/ui/share.rs` | partage d'un clip par un lien |
| `src/http.rs` | échanges avec GitHub et le site de partage |
| `src/main.rs` | choix entre l'agent, la fenêtre et les commandes |
| `src/ui/mod.rs` | fenêtre, barre du haut, mémoire et sauvegarde |
| `src/ui/clips.rs`, `settings.rs` | bibliothèque et réglages |
| `src/ui/upgrade.rs` | mise à jour, vue de la fenêtre |
| `src/ui/look.rs` | couleurs, polices et commandes dessinées |
| `installer.ps1` | première installation |

Choix techniques et mesures : [docs/ANALYSE.md](docs/ANALYSE.md).

</details>

## Licence

[MIT](LICENSE) : tu peux réutiliser ce code en gardant le nom de son auteur. Le code et les polices venus
d'ailleurs gardent leur licence : [THIRD_PARTY.md](THIRD_PARTY.md).
