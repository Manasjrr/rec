- **Partage tes clips par un lien** : clique sur « Partager », le clip se met en ligne et le lien est copié. Tes amis le regardent dans leur navigateur, sans rien installer.
- **Coupe le bon moment** depuis la page du lien, sans perte de qualité. Chacun peut télécharger son passage ou en faire un nouveau lien. Toi seul peux changer ou supprimer le tien.
- Tes liens sont rangés dans Réglages › Application. Un lien que personne n'ouvre pendant 30 jours s'efface tout seul. 1 Go par clip au plus.
- Rien n'est mis en ligne sans ton clic.
- **Dans Discord**, le lien affiche le clip, à regarder dans la conversation.
- **Choisis ton micro** dans Réglages › Son : celui de Windows, ou toujours le même.
- **Ce qui a changé** s'affiche à côté des mises à jour, dans Réglages › Application.

**AMD et Intel :** acceptés depuis la 0.4.0, mais pas encore essayés sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
