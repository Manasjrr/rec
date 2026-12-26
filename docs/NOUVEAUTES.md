- **Moins d'images perdues en jeu** sur NVIDIA : 1 à 2 %. Tes clips gardent la même qualité.
- Après une coupure de courant, un gros fichier caché ne peut plus rester sur le disque et empêcher rec d'enregistrer.
- Un enregistrement est mieux protégé si le courant saute juste après son arrêt, ou si tu éteins le PC pendant son écriture.
- Disque des clips absent au démarrage : rec retourne dessus dès qu'il répond.
- Les clips suivent la nouvelle taille quand tu changes la définition de l'écran.
- Deux copies de rec sur le PC : c'est la fenêtre de celle qui enregistre qui s'ouvre.
- Fenêtre : un double-clic n'ouvre plus un clip deux fois, fermer un menu ne lance plus un autre clip, le bouton pause répond tout de suite, et « Démarrer avec Windows » s'applique même si rec est arrêté.
- L'installation marche avec tous les noms de compte Windows, et quand rec tourne déjà sur un autre compte du PC.

**AMD et Intel :** acceptés depuis la 0.4.0, mais pas encore essayés sur une vraie carte de ces marques. Si rec n'enregistre pas chez toi, ouvre un [ticket](https://github.com/Manasjrr/rec/issues) avec le nom de ta carte et le contenu de `rec.log`, à côté de `rec.exe` (efface ton nom s'il apparaît dans un dossier).

**Première installation :** ouvre le menu Démarrer, tape `powershell`, appuie sur Entrée, puis colle cette ligne :

```powershell
irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
```

Tu peux aussi télécharger `rec.exe` ci-dessous et le lancer depuis un dossier à lui. Windows affiche alors un avertissement : « Informations complémentaires », puis « Exécuter quand même ».

**Déjà installé en 0.2.0 ou plus :** Réglages › Application › Mettre à jour.
