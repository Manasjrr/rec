- Les raccourcis marchent aussi dans les jeux qui coupent ceux des autres logiciels.
- rec garde bien toute la durée choisie pendant les parties très animées. Avant, il pouvait n'en rester que les trois quarts. Il prend pour ça un peu plus de mémoire, seulement quand l'image bouge beaucoup.
- Réglages : le poids maximal d'un clip et la mémoire annoncée tiennent compte de ces parties.

**AMD et Intel :** acceptés depuis la 0.4.0, mais pas encore essayés sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
