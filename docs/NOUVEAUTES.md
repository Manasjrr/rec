- rec garde maintenant tes dernières minutes sur le disque, et non plus en mémoire vive : environ 160 Mo de mémoire au lieu de 650 en jeu. Tes clips sont identiques. Si tes réglages ont déjà été enregistrés avec Mémoire vive, ils ne changent pas : choisis Disque dans Réglages › Clip.
- En échange, rec écrit sans arrêt sur le disque des clips. Pour l'éviter, choisis Mémoire vive au même endroit.
- Si ce disque est plein ou débranché, rec se sert de la mémoire vive au lieu de ne rien enregistrer.
- Réglages › Clip explique mieux la différence entre Disque et Mémoire vive, avec ShadowPlay et Medal comme repères.

**AMD et Intel :** acceptés depuis la 0.4.0, mais pas encore essayés sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
