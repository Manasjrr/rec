- rec tient dans un seul fichier, `rec.exe`. Il n'y a plus de `rec-ui.exe`.
- Première installation en une ligne, sans l'avertissement de Windows.
- Deux clips demandés au même instant ne peuvent plus se gêner : il arrivait que l'un des deux soit perdu.

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour. L'ancien `rec-ui.exe` s'efface tout seul.

**Version plus ancienne que 0.2.0 :** quitte rec (clic droit sur son icône près de l'horloge), puis remplace `rec.exe` dans son dossier. Garde `config.json` : ce sont tes réglages.
