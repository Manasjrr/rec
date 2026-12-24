- rec accepte maintenant les cartes graphiques AMD et Intel, et les portables dont l'écran passe par la puce du processeur. Rien ne change avec une carte NVIDIA.

**AMD et Intel, c'est nouveau :** pas encore essayé sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
