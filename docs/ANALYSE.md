# Choix du langage et de l'architecture

Objectif : garder en permanence les 2 dernières minutes d'écran et de son, avec
l'impact le plus faible possible sur les jeux.

Machine de référence : i7-9700K (8 cœurs), RTX 4070 Ti, 24 Go de RAM, deux écrans
1920x1080, Windows 10 22H2.

## 1. Où part réellement la puissance

Mesures du 23/12/2026 sur le bureau (hors jeu), avec FFmpeg : capture DXGI Desktop
Duplication, puis encodage NVENC, sortie jetée. Une mesure de 7 secondes par ligne.

| Réglage | CPU total | GPU (total du PC) | Encodeur NVENC |
|---|---:|---:|---:|
| 1080p 60 i/s H.264, 20 Mb/s | 0,03 % | 6 % | 10 % |
| 1080p 60 i/s HEVC, 15 Mb/s | 0,06 % | 7 % | 9 % |
| 1080p 144 i/s H.264, 40 Mb/s | 0,49 % | 5 % | 12 % |

La colonne GPU inclut tout ce que le PC affichait déjà (11 % relevés avant le test).

Conclusion : l'image ne doit jamais passer par le processeur. Elle reste dans la
mémoire de la carte graphique, et NVENC, un circuit dédié, l'encode. Le langage ne
fait que piloter ce circuit : il compte pour la mémoire, la régularité et la
fiabilité, beaucoup moins pour la vitesse d'encodage.

## 2. Comparaison des langages

« Mesuré » : mémoire privée d'un programme vide sur cette machine. Le reste est une
appréciation technique, pas une mesure.

| Langage | Mémoire à vide | Pauses du ramasse-miettes | Accès DXGI / NVENC / WASAPI | Sécurité mémoire | Verdict |
|---|---|---|---|---|---|
| **Rust** | très faible, sans runtime | aucune | direct | vérifiée à la compilation | **retenu** |
| C++ | très faible, sans runtime | aucune | direct, exemples officiels | manuelle | à égalité en vitesse, plus risqué |
| Assembleur | minimale | aucune | très laborieux | aucune | aucun gain : le travail est fait par le GPU |
| C# | 8,9 Mo (mesuré, .NET Framework) | oui | via interop | bonne | correct, moins régulier |
| Python | 5,5 Mo (mesuré, sans bibliothèque) | oui, plus verrou global | via modules C | bonne | trop lent par image, lourd à distribuer |
| Node.js / Electron | 14,6 Mo (mesuré, Node seul) | oui | via modules natifs | bonne | Electron ajoute un navigateur complet |
| Ruby | non mesuré | oui | quasi inexistant | bonne | inadapté |

Repère : l'overlay NVIDIA occupe 325 Mo répartis sur 5 processus au moment du test.

**Rust** est retenu : même classe de performance que le C++, aucune pause, et un
programme censé tourner toute la journée profite des garanties sur la mémoire.

## 3. Choix techniques

| Besoin | Choix | Raison |
|---|---|---|
| Capture | DXGI Desktop Duplication | Windows Graphics Capture impose une bordure jaune sur Windows 10 22H2 |
| Compatibilité anti-triche | aucune injection dans les jeux | seul l'écran composé par Windows est lu |
| Encodage | NVENC en direct, Media Foundation pour AMD et Intel (H.264, HEVC, AV1) | circuit dédié, processeur au repos |
| Son | WASAPI : son du PC ; micro en option, mélangé ou sur sa piste | natif, resynchronisé sur l'horloge de l'image |
| Tampon | paquets déjà compressés, sur disque ; en mémoire vive au choix | 160 Mo de mémoire au lieu de 650 en jeu |
| Sauvegarde | copie des paquets dans un MP4 | pas de réencodage, donc pas de perte |
| Interface | processus séparé, lancé à la demande | coût nul une fois la fenêtre fermée |

## 4. Mémoire du tampon

Débit x durée / 8, vidéo seule. Le son ajoute environ 3 Mo pour 2 minutes.

| Débit | 30 s | 1 min | 2 min | 5 min |
|---|---:|---:|---:|---:|
| 15 Mb/s | 56 Mo | 113 Mo | 225 Mo | 563 Mo |
| 20 Mb/s | 75 Mo | 150 Mo | 300 Mo | 750 Mo |
| 40 Mb/s | 150 Mo | 300 Mo | 600 Mo | 1 500 Mo |

C'est le tampon, et non le langage, qui domine la mémoire. L'application s'autorise
la moitié de plus : un jeu très animé reste au débit maximal de l'encodeur, 1,5 fois le débit
moyen, et la durée doit tenir quand même. S'y ajoutent 6 secondes, pour l'image clé qui précède
le clip. C'est un plafond : la mémoire est prise au besoin, et ce qui dépasse la durée choisie de plus de
2 secondes est rendu à Windows. Pendant une sauvegarde, rien ne s'efface : le tampon peut
alors grandir de 20 secondes, le temps qu'un disque endormi se réveille.

Réglage par défaut : H.264 1080p 60 i/s à 20 Mb/s sur 2 minutes. HEVC est plus
efficace, mais Windows ne le lit pas sans extension ; il reste proposé en option,
comme AV1.

### Tampon sur disque

C'est le réglage d'origine. Les paquets vont dans un fichier temporaire, sur le disque des clips. Un fil
séparé écrit des blocs de 1 Mo : la capture n'attend jamais le disque. Windows efface le
fichier dès que l'agent s'arrête, même brutalement. La durée peut alors monter à 1 heure.

En contrepartie, le disque écrit sans arrêt : au plus 14,9 Go par heure à 22 Mb/s. À 4 heures
par jour, cela fait 3,6 % par an des 600 To garantis pour un SSD courant de 1 To.

Si le disque est plein ou débranché, les minutes restent en mémoire vive, tant qu'elles
prennent moins du quart de celle du PC : mieux vaut ça que ne rien enregistrer. rec réessaie toutes
les 30 s et retourne sur le disque dès qu'il répond, sauf si les minutes gardées montrent un jeu :
elles seraient perdues.

### Enregistrement du début à la fin

Il recopie les paquets du tampon au fur et à mesure, sans second encodage. L'index du
MP4 s'écrit à la fin. Un journal à côté du fichier permet de le reconstruire après un
plantage ou une coupure de courant ; ce qui n'était pas arrivé jusqu'au disque est écarté.
L'enregistrement s'arrête de lui-même s'il reste moins de 1 Go sur le disque.

### Son et image ensemble

L'horloge d'une carte son n'avance pas exactement comme celle du PC. L'écart, mesuré en
continu, est rattrapé un échantillon à la fois, là où le son est le plus plat : ni coupure ni
décalage, même après des heures.

### Cartes AMD et Intel

L'encodeur est celui de la carte qui affiche l'écran, pour que l'image n'en change jamais : sur
un portable, c'est souvent la puce du processeur, même avec une carte NVIDIA à côté. NVIDIA
passe par NVENC, les autres par l'encodeur que leur pilote confie à Media Foundation, avec les
mêmes réglages.

Aucune carte AMD ou Intel n'était disponible pour l'essayer. Le pilote NVIDIA offre lui aussi un
encodeur à Media Foundation : c'est avec lui que ce chemin a été mesuré, sur une RTX 4070 Ti, à
côté de NVENC (1080p 60 i/s, 22 Mb/s). Processeur : bureau presque immobile. Débit et
ressemblance : image animée, comparée à un enregistrement à 100 Mb/s fait au même moment.

| | NVENC | Media Foundation |
|---|---|---|
| Processeur | 2,0 % d'un cœur | 2,4 % d'un cœur |
| Débit obtenu, H.264 | 22,4 Mb/s | 22,4 Mb/s |
| Ressemblance (SSIM), H.264 | 0,983 | 0,974 |

### Conversion des couleurs

L'encodeur attend du NV12, le bureau est en BGRA. Sur NVIDIA, rec le convertit par deux dessins
(`convert.hlsl`) au lieu du processeur vidéo de Windows, qui prenait à lui seul près de la moitié des
images perdues en jeu. Un test compare les deux sur des pixels au hasard : jamais plus d'un
niveau d'écart sur 255. Le processeur vidéo reste utilisé quand il faut réduire ou redresser l'image, et sur
AMD et Intel, faute de carte pour vérifier.

### Écrans particuliers

Un écran pivoté est redressé par la carte graphique. En H.264, les cartes graphiques s'arrêtent à
4096 pixels : un écran plus large est réduit à cette taille, HEVC le garde entier. Une définition
changée dans Windows depuis 10 s relance la capture à la nouvelle taille ; celle qu'un jeu impose le
temps d'une partie ne compte pas.

### Raccourcis

Ceux du clavier sont réservés auprès de Windows, mais un jeu peut couper ces annonces tant qu'il
est devant (`RIDEV_NOHOTKEYS`), et Windows ne permet pas de réserver un bouton de souris. Un
filtre sur les messages ajouterait un délai à chaque mouvement et peut déplaire aux
anti-triches : rec lit donc aussi l'état des touches de ses raccourcis, 33 fois par seconde, ou
60 si l'un d'eux est à la souris (0,2 à 0,3 % d'un cœur). Un appui vu des deux côtés compte une
fois.

### Mise à jour

La fenêtre, jamais l'agent, interroge GitHub par HTTPS. Le programme n'est accepté que s'il
vient du dépôt de rec, avec la taille et l'empreinte SHA-256 annoncées. L'ancien est renommé,
puis remis en place si une étape échoue. rec n'étant pas signé, la confiance repose sur le
compte GitHub qui publie.

Jusqu'à la 0.2.2, la fenêtre était un second programme, `rec-ui.exe`, que ces versions
réclament encore pour se mettre à jour. Chaque version publiée en garde donc une copie de
`rec.exe` sous ce nom ; elle passe la main à `rec.exe`, puis est effacée.

## 5. Rangement des clips

```
Clips\
  <Jeu>\
    <AAAA-MM-JJ>\
      <Jeu>_<AAAA-MM-JJ>_<HH-MM-SS>.mp4
```

## 6. Résultats de l'application

Mesures du 23/12/2026 sur la machine de référence, réglage par défaut, bureau avec
une vidéo en lecture.

| Mesure | Résultat |
|---|---:|
| Processeur (cycles réels, 15 s) | 0,42 % du total, soit 3,3 % d'un cœur |
| Mémoire vive, tampon plein | 360 Mo, dont environ 300 Mo de vidéo |
| Mémoire vidéo | 98 Mo |
| GPU, partie 3D | 3 % |
| Encodeur NVENC | 19 % |
| Taille de l'agent | 0,9 Mo |

| Vérification | Résultat |
|---|---|
| Clip de 2 min, 1080p 60 i/s | 7 278 images, aucune perdue |
| 1080p 144 i/s HEVC, second écran, micro séparé | 1 692 images, aucune perdue |
| Carte graphique chargée à 96 % par un calcul | 349 images, aucune perdue ; charge ralentie de moins de 3 %, dans la marge d'erreur |
| H.264, HEVC, AV1 | décodés sans erreur par FFmpeg |

Allègement du même jour, avant et après, à 22 Mb/s avec le micro mélangé :

| Mesure | Avant | Après |
|---|---:|---:|
| Processeur, moyenne de 2 passages alternés | 3,7 % d'un cœur | 2,8 % d'un cœur |
| Mémoire privée, tampon plein (varie avec l'image) | 547 Mo | 534 Mo |
| Mémoire vidéo | 98 Mo | 87 Mo |
| Fils d'exécution | 36 | 18 |
| Images perdues, GPU à 80 % puis processeur saturé, 20 s | 0 | 0 |

Tampon sur disque et enregistrement, le 24/12/2026, 1080p 60 i/s à 22 Mb/s, bureau. Chaque valeur vient
d'un seul passage de 4 à 6 s :

| Mesure | Mémoire vive | Disque |
|---|---:|---:|
| Processeur, sans enregistrement | 3,0 % d'un cœur | 2,9 % d'un cœur |
| Processeur, avec enregistrement | 3,1 % d'un cœur | 3,2 % d'un cœur |
| Mémoire privée, tampon plein | 534 Mo (2 min) | 158 Mo (15 s) |
| Écriture, sans enregistrement | 0 | 2,8 Mo/s |
| Écriture, avec enregistrement | 2,6 Mo/s | 5,3 Mo/s |

| Vérification | Résultat |
|---|---|
| Clip pendant un enregistrement, dans les deux modes | aucune image perdue, décodés sans erreur |
| Tampon disque de 15 s ayant fait plusieurs tours, processeur saturé et écriture intense | clip et enregistrement HEVC, micro séparé : aucune image perdue |
| Agent tué pendant un enregistrement | enregistrement de 5,4 s récupéré au lancement suivant |
| Enregistrement pendant la pause, fermeture de session | fichiers complets |

Les deux modes côte à côte, le 24/12/2026, 2 min en 1080p 60 i/s à 22 Mb/s, image très animée,
28 s de mesure :

| Mesure | Disque | Mémoire vive |
|---|---:|---:|
| Processeur | 2,7 % d'un cœur | 2,7 % d'un cœur |
| Mémoire privée (réservée) | 159 Mo | 650 Mo, tampon plein, relevés dans League of Legends |
| Gestionnaire des tâches, sur le bureau à 35 Mb/s, fenêtre fermée | 45 Mo | non relevé |
| Écriture | 2,7 Mo/s | 0 |
| Mémoire vidéo | 87 Mo | 87 Mo |
| Encodeur NVENC | 13 % | 13 % |

Images perdues, le 24/12/2026 : un faux jeu en 1080p, sans limite d'images, garde la carte graphique
à fond pendant que rec s'allume et s'éteint, quatre fois par version, dans un ordre mélangé. PC au
repos, autres logiciels fermés. La nouvelle conversion a été mesurée sur une version d'essai.

| Faux jeu | Sans rec | Conversion de Windows (0.4.2) | Nouvelle conversion |
|---|---:|---:|---:|
| Léger | 218,5 i/s | 213,0 i/s (-2,5 %) | 215,0 i/s (-1,6 %) |
| Lourd | 86,1 i/s | 84,7 i/s (-1,7 %) | 85,0 i/s (-1,3 %) |

Étape par étape, avec la conversion de Windows : ouvrir la capture 0 à 0,3 %, copier l'image environ
0,5 %, convertir 1,1 %, encoder 0,1 à 0,8 %. Baisser la priorité de rec sur la carte graphique n'y
change rien.

Un clip d'une minute (168 Mo) se sauvegarde en 0,4 s sur un SSD.

Limite : la charge GPU est synthétique. L'effet sur un jeu réel reste à mesurer.

## 7. Comparatif du README

Décembre 2026, 1080p à 60 images par seconde, clips de 2 min, i7-9700K et RTX 4070 Ti.

- **Mémoire vive de rec et de ShadowPlay** : comptée comme dans le Gestionnaire des tâches, les deux
  enregistrant en même temps le bureau, 2 min gardées, fenêtres non comptées. Dix relevés en 100 s :
  46 Mo pour rec, tampon sur disque ; 245 Mo pour ShadowPlay, soit les 7 programmes qu'il lance
  (l'overlay 188, ses services 57). En mémoire réservée : 160 Mo pour rec, 360 Mo pour l'overlay seul.
  Avec son tampon en mémoire vive, rec réserve 650 Mo.
- **Medal** : pas mesuré. Mémoire annoncée par son site, taille de son installateur. En qualité maximale,
  réglé sur Mémoire, il [demande 3 Go libres](https://support.medal.tv/support/solutions/articles/48001165759-what-is-the-recording-buffer-).
- **Taille de ShadowPlay** : toute l'application NVIDIA, dont il fait partie.
- **Images perdues** : les méthodes diffèrent. Pour rec, le faux jeu ci-dessus ; pour les deux autres, un
  site qui ne précise pas la sienne.
- **AMD et Intel** : rec n'a pas encore été essayé sur une vraie carte de ces marques.
