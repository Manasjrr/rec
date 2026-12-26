# Installe rec pour l'utilisateur en cours, sans droits d'administrateur :
#   irm https://raw.githubusercontent.com/Manasjrr/rec/main/installer.ps1 | iex
# Télécharge rec.exe depuis la dernière version publiée, vérifie son empreinte, le range dans
# un dossier à lui, l'ajoute au menu Démarrer et le lance.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $api = 'https://api.github.com/repos/Manasjrr/rec/releases/latest'
    $dossier = Join-Path $env:LOCALAPPDATA 'Programs\rec'
    $menu = [Environment]::GetFolderPath('Programs')

    # Un autre compte ouvert sur ce PC peut avoir le sien : il ne compte pas.
    $session = (Get-Process -Id $PID).SessionId
    if (Get-Process rec -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session }) {
        Write-Host 'rec est déjà ouvert. Pour le mettre à jour : Réglages, Application, Mettre à jour.'
        return
    }
    try {
        $version = Invoke-RestMethod $api -UseBasicParsing
    } catch {
        throw 'GitHub ne répond pas ou a reçu trop de demandes depuis ta connexion. Réessaie dans une heure.'
    }
    $fichier = $version.assets | Where-Object { $_.name -eq 'rec.exe' }
    if (-not $fichier -or $fichier.digest -notmatch '^sha256:[0-9a-f]{64}$') { throw 'Version incomplète sur GitHub, réessaie dans quelques minutes.' }

    Write-Host "Téléchargement de rec $($version.tag_name)..."
    [void](New-Item -ItemType Directory -Force $dossier)
    $exe = Join-Path $dossier 'rec.exe'
    $neuf = "$exe.nouveau"
    Invoke-WebRequest $fichier.browser_download_url -OutFile $neuf -UseBasicParsing
    if ('sha256:' + (Get-FileHash $neuf -Algorithm SHA256).Hash -ne $fichier.digest) {
        Remove-Item $neuf
        throw 'Le fichier reçu est abîmé. Rien n''a été installé, réessaie.'
    }
    Move-Item $neuf $exe -Force

    $qui = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if ($qui.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        # Par l'explorateur, rec garde des droits normaux : sa fenêtre et lui se parlent.
        Start-Process explorer.exe "`"$exe`""
    } else {
        Start-Process $exe
    }
    try {
        $lien = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $menu 'rec.lnk'))
        $lien.TargetPath = $exe
        $lien.WorkingDirectory = $dossier
        $lien.Save()
        Write-Host "rec est installé dans $dossier. Tu le retrouves dans le menu Démarrer."
    } catch {
        # Le nom du compte contient des lettres que cet outil de Windows refuse.
        Write-Host "rec est installé dans $dossier, sans raccourci dans le menu Démarrer."
    }
}
