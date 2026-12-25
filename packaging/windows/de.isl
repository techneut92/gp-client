; The texts of the installer in German, on top of those of Inno Setup.

[Messages]
WizardLicense=Lizenz von Wintun
LicenseLabel=GP Client benötigt den Netzwerkadapter von Wintun, der nicht zu GP Client gehört.
LicenseLabel3=Das Setup lädt Wintun 0.14.1 von wintun.net herunter, der Website der Entwickler. Dies ist deren Lizenz. Um fortzufahren, müssen Sie diese Lizenz akzeptieren.
CannotContinue=Klicken Sie auf "Zurück", um es erneut zu versuchen, oder auf "Abbrechen", um das Setup zu beenden.
UninstalledAll=%1 wurde entfernt.%n%nIhre Identitäten und Einstellungen sind noch vorhanden. Wenn Sie auch diese entfernen möchten, löschen Sie die folgenden Ordner:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEine PIN, die GP Client gespeichert hat, befindet sich in der Windows-Anmeldeinformationsverwaltung. Der Treiber von Wintun bleibt ebenfalls erhalten, da andere Programme ihn verwenden können.
UninstalledMost=%1 wurde entfernt, bis auf einige Dateien oder Ordner, die Sie von Hand löschen können.%n%nIhre Identitäten und Einstellungen sind noch vorhanden. Wenn Sie auch diese entfernen möchten, löschen Sie die folgenden Ordner:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEine PIN, die GP Client gespeichert hat, befindet sich in der Windows-Anmeldeinformationsverwaltung. Der Treiber von Wintun bleibt ebenfalls erhalten, da andere Programme ihn verwenden können.

[CustomMessages]
ReadyVersions=GP Client %1, mit dem Dienst gpservice %2
ReadyUpdate=Eine VPN-Verbindung über GP Client wird beendet, wenn Sie auf "Installieren" klicken.%nVerbinden Sie sich nach dem Update erneut.
ReadyWintun=Wintun 0.14.1 stammt von wintun.net oder aus der zugehörigen ZIP-Datei neben diesem Installationsprogramm.
ReadyWebView2=Microsoft Edge WebView2 ist auf diesem Computer nicht vorhanden.%nDas Anmeldefenster von GP Client benötigt es. Laden Sie es bei Microsoft herunter:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Das Setup lädt Wintun von wintun.net herunter.
WintunFailed=Das Setup konnte Wintun nicht herunterladen. Es wurde nichts geändert.%n%n%1%n%nVersuchen Sie es erneut, oder besorgen Sie diese Datei auf anderem Weg und legen Sie sie neben das Installationsprogramm:%n%2
WintunBeside=Die Datei %1 neben dem Installationsprogramm ist nicht die offizielle. Das Setup hat sie deshalb nicht verwendet.
WintunStopped=Der Download von Wintun wurde abgebrochen. Es wurde nichts geändert.
SilentLicense=Wintun hat eine eigene Lizenz. Um sie bei einer stillen Installation zu akzeptieren, fügen Sie /AcceptWintunLicense=yes hinzu.
FixedFolder=GP Client kann nur in %1 installiert werden.
NewerThere=Auf diesem Computer ist GP Client %1 installiert, und dies ist Version %2. Um zur älteren Version zurückzukehren, entfernen Sie zuerst GP Client. Ihre Identitäten bleiben erhalten.
ServiceStays=Der Dienst von GP Client lässt sich nicht beenden, daher können seine Dateien nicht ersetzt werden. Starten Sie den Computer neu und versuchen Sie es erneut.
UpdateIncomplete=Das Update wurde vorzeitig beendet. GP Client kann jetzt eine Mischung aus der alten und der neuen Version sein. Führen Sie dieses Installationsprogramm erneut aus. Sie finden es auch auf https://github.com/techneut92/gp-client/releases
ServiceStarts=Der Dienst von GP Client wird gestartet
ServiceFailed=GP Client ist installiert, aber sein Dienst funktioniert nicht (%1). Führen Sie dieses Installationsprogramm erneut aus. Sie finden es auch auf https://github.com/techneut92/gp-client/releases%n%nDen Grund finden Sie in %2
StillRuns=GP Client ist noch geöffnet. Beenden Sie das Programm über das Symbol neben der Uhr und versuchen Sie es erneut.
ServiceNotRemoved=Der Dienst von GP Client konnte nicht entfernt werden (%1). Daher kann noch etwas von der letzten Verbindung vorhanden sein.%n%nGP Client trotzdem entfernen? Mit "Nein" bleibt alles erhalten, und Sie können es nach einem Neustart erneut versuchen.
