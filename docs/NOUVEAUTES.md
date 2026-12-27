- **« Copier le lien » marche** : le lien n'arrivait pas dans le presse-papiers de Windows. « Copier le chemin » avait le même défaut.
- **Ton micro se choisit dans un menu**, dans Réglages › Son. Ceux qui sont débranchés ou désactivés dans Windows y sont en gris.

Nouveau depuis la 0.5.0 :

- **Partage tes clips par un lien** : clique sur « Partager », tes amis regardent le clip dans leur navigateur ou dans Discord, sans rien installer.
- **Coupe le bon moment** depuis la page du lien, sans perte de qualité. Toi seul peux changer ou supprimer ton lien.
- Un lien que personne n'ouvre pendant 30 jours s'efface tout seul. 1 Go par clip au plus.

**AMD et Intel :** acceptés depuis la 0.4.0, mais pas encore essayés sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
