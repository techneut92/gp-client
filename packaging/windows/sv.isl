; The texts of the installer in Swedish, on top of those of Inno Setup.

[Messages]
WizardLicense=Licens för Wintun
LicenseLabel=GP Client behöver nätverksadaptern från Wintun, som inte är en del av GP Client.
LicenseLabel3=Installationsprogrammet hämtar Wintun 0.14.1 från utvecklarna på wintun.net. Det här är deras licens för Wintun. Du måste acceptera den innan du kan fortsätta.
CannotContinue=Klicka på Tillbaka för att försöka igen eller på Avbryt för att avsluta installationsprogrammet.
UninstalledAll=%1 har tagits bort.%n%nDina identiteter och inställningar finns kvar. Om du vill ta bort dem också tar du bort de här mapparna:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEn PIN-kod som GP Client har sparat finns kvar i Autentiseringshanteraren i Windows. Wintuns drivrutin finns också kvar, eftersom andra program kan använda den.
UninstalledMost=%1 har tagits bort, förutom några filer eller mappar som du kan ta bort för hand.%n%nDina identiteter och inställningar finns kvar. Om du vill ta bort dem också tar du bort de här mapparna:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEn PIN-kod som GP Client har sparat finns kvar i Autentiseringshanteraren i Windows. Wintuns drivrutin finns också kvar, eftersom andra program kan använda den.

[CustomMessages]
ReadyVersions=GP Client %1, med tjänsten gpservice %2
ReadyUpdate=En VPN-anslutning via GP Client avslutas när du klickar på Installera.%nAnslut igen efter uppdateringen.
ReadyWintun=Wintun 0.14.1 hämtas från wintun.net, eller från zip-filen i samma mapp som det här installationsprogrammet.
ReadyWebView2=Microsoft Edge WebView2 finns inte på den här datorn.%nInloggningsfönstret i GP Client behöver det. Hämta det från Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Installationsprogrammet hämtar Wintun från wintun.net.
WintunFailed=Installationsprogrammet kunde inte hämta Wintun. Inget har ändrats.%n%n%1%n%nFörsök igen, eller hämta den här filen på något annat sätt och lägg den i samma mapp som installationsprogrammet:%n%2
WintunBeside=Filen %1 i samma mapp som installationsprogrammet är inte den officiella, så den användes inte.
WintunStopped=Hämtningen av Wintun stoppades. Inget har ändrats.
SilentLicense=Wintun har en egen licens. Lägg till /AcceptWintunLicense=yes för att acceptera den vid en tyst installation.
FixedFolder=GP Client kan bara installeras i %1.
NewerThere=GP Client %1 finns på den här datorn, och det här är version %2. Om du vill gå tillbaka till den äldre versionen tar du först bort GP Client. Dina identiteter finns kvar.
ServiceStays=GP Clients tjänst går inte att stoppa, så dess filer kan inte ersättas. Starta om datorn och försök igen.
UpdateIncomplete=Uppdateringen avbröts innan den var klar, så GP Client kan nu vara en blandning av den gamla och den nya versionen. Kör det här installationsprogrammet igen. Det finns också på https://github.com/techneut92/gp-client/releases
ServiceStarts=Startar GP Clients tjänst
ServiceFailed=GP Client är installerad, men dess tjänst fungerar inte (%1). Kör det här installationsprogrammet igen. Det finns också på https://github.com/techneut92/gp-client/releases%n%nOrsaken finns i %2
StillRuns=GP Client är fortfarande öppen. Avsluta den med ikonen bredvid klockan och försök igen.
ServiceNotRemoved=GP Clients tjänst kunde inte tas bort (%1), så något från den senaste anslutningen kan finnas kvar.%n%nVill du ta bort GP Client ändå? Om du väljer Nej blir allt kvar, och du kan försöka igen efter en omstart.
