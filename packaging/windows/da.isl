; The texts of the installer in Danish, on top of those of Inno Setup.

[Messages]
WizardLicense=Licens til Wintun
LicenseLabel=GP Client har brug for netværksadapteren fra Wintun, som ikke er en del af GP Client.
LicenseLabel3=Installationsprogrammet henter Wintun 0.14.1 hos udviklerne på wintun.net. Dette er deres licens til den. Du skal acceptere den, før du kan fortsætte.
CannotContinue=Klik på Tilbage for at prøve igen, eller på Annuller for at afslutte installationsprogrammet.
UninstalledAll=%1 er fjernet.%n%nDine identiteter og indstillinger er der stadig. Hvis du også vil fjerne dem, skal du slette disse mapper:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEn pinkode, som GP Client har husket, ligger i Legitimationsstyring i Windows. Driveren til Wintun bliver også på computeren, da andre programmer kan bruge den.
UninstalledMost=%1 er fjernet, bortset fra nogle få filer eller mapper, som du selv kan slette.%n%nDine identiteter og indstillinger er der stadig. Hvis du også vil fjerne dem, skal du slette disse mapper:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEn pinkode, som GP Client har husket, ligger i Legitimationsstyring i Windows. Driveren til Wintun bliver også på computeren, da andre programmer kan bruge den.

[CustomMessages]
ReadyVersions=GP Client %1 med tjenesten gpservice %2
ReadyUpdate=En VPN-forbindelse via GP Client afbrydes, når du klikker på Installer.%nForbind igen efter opdateringen.
ReadyWintun=Wintun 0.14.1 kommer fra wintun.net eller fra zipfilen i samme mappe som dette installationsprogram.
ReadyWebView2=Microsoft Edge WebView2 findes ikke på denne computer.%nLoginvinduet i GP Client har brug for det. Hent det hos Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Installationsprogrammet henter Wintun fra wintun.net.
WintunFailed=Installationsprogrammet kunne ikke hente Wintun. Intet er ændret.%n%n%1%n%nPrøv igen, eller hent denne fil på en anden måde, og læg den i samme mappe som installationsprogrammet:%n%2
WintunBeside=Filen %1 i samme mappe som installationsprogrammet er ikke den officielle, så den blev ikke brugt.
WintunStopped=Hentningen af Wintun blev stoppet. Intet er ændret.
SilentLicense=Wintun har sin egen licens. Tilføj /AcceptWintunLicense=yes for at acceptere den ved en lydløs installation.
FixedFolder=GP Client kan kun installeres i %1.
NewerThere=GP Client %1 findes på denne computer, og dette er version %2. Fjern først GP Client, hvis du vil tilbage til den ældre version. Dine identiteter bevares.
ServiceStays=GP Client-tjenesten stopper ikke, så dens filer kan ikke udskiftes. Genstart computeren, og prøv igen.
UpdateIncomplete=Opdateringen stoppede, før den var færdig, så GP Client kan nu være en blanding af den gamle og den nye version. Kør dette installationsprogram igen. Det findes også på https://github.com/techneut92/gp-client/releases
ServiceStarts=Starter GP Client-tjenesten
ServiceFailed=GP Client er installeret, men tjenesten virker ikke (%1). Kør dette installationsprogram igen. Det findes også på https://github.com/techneut92/gp-client/releases%n%nÅrsagen står i %2
StillRuns=GP Client er stadig åben. Afslut den med ikonet ved siden af uret, og prøv igen.
ServiceNotRemoved=GP Client-tjenesten kunne ikke fjernes (%1), så der kan stadig være rester af den seneste forbindelse.%n%nVil du fjerne GP Client alligevel? Hvis du vælger Nej, bevares alt, og du kan prøve igen efter en genstart.
