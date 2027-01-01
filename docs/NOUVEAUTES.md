- **Le son du clip part dès ton appui**, sans attendre la fin de l'écriture sur le disque. Si le clip échoue, tu entends une note plus grave.

Nouveau depuis la 0.5.1 :

- **Nouveau montage** sur la page du lien : déplace tout le passage, zoome, règle image par image, annule un geste, enlève le son.
- **Bouton « Couper »** sur chaque clip. La page s'ouvre dans ton navigateur une fois le clip en ligne.
- **« Ce qui a changé »**, dans Réglages › Application : les nouveautés de toutes les versions, celles que tu as sautées en premier.
- **Plus clair** : « Activer les clips » pour garder tes dernières minutes, « Démarrer un enregistrement » pour une partie entière, un message à chaque clip sauvegardé, et rec te prévient si ton raccourci est pris par un autre logiciel.
- Partage : « Annuler l'envoi » réagit tout de suite, et rec te dit quand un lien a expiré.
- Mise à jour : si un antivirus bloque la nouvelle version, l'ancienne revient toute seule.
- Un enregistrement en cours ne peut plus être effacé par erreur, et un clip au chemin trop long n'est plus effacé pour de bon à la place de la corbeille.
- Micro occupé ou bloqué par Windows : tu peux quand même en choisir un autre.
- Première installation : ta voix est dans les clips dès le départ. Elle se coupe dans Réglages › Son. Déjà installé, ton choix ne change pas.

**AMD et Intel :** acceptés depuis la 0.4.0, mais pas encore essayés sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
