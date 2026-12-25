; The texts of the installer in Norwegian Bokmål, on top of those of Inno Setup.

[Messages]
WizardLicense=Lisens for Wintun
LicenseLabel=GP Client trenger nettverksadapteren fra Wintun, som ikke er en del av GP Client.
LicenseLabel3=Installasjonsprogrammet henter Wintun 0.14.1 hos utviklerne på wintun.net. Dette er lisensen deres. Du må godta den før du kan fortsette.
CannotContinue=Klikk på Tilbake for å prøve igjen, eller på Avbryt for å avslutte installasjonen.
UninstalledAll=%1 er fjernet.%n%nIdentitetene og innstillingene dine finnes fortsatt. Hvis du vil fjerne dem også, kan du slette disse mappene:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEn PIN-kode som GP Client har husket, ligger i Legitimasjonsbehandling i Windows. Driveren til Wintun blir også værende, siden andre programmer kan bruke den.
UninstalledMost=%1 er fjernet, bortsett fra noen få filer eller mapper som du kan slette selv.%n%nIdentitetene og innstillingene dine finnes fortsatt. Hvis du vil fjerne dem også, kan du slette disse mappene:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEn PIN-kode som GP Client har husket, ligger i Legitimasjonsbehandling i Windows. Driveren til Wintun blir også værende, siden andre programmer kan bruke den.

[CustomMessages]
ReadyVersions=GP Client %1, med tjenesten gpservice %2
ReadyUpdate=En VPN-tilkobling via GP Client avsluttes når du klikker på Installer.%nKoble til på nytt etter oppdateringen.
ReadyWintun=Wintun 0.14.1 kommer fra wintun.net, eller fra zip-filen i samme mappe som dette installasjonsprogrammet.
ReadyWebView2=Microsoft Edge WebView2 finnes ikke på denne datamaskinen.%nPåloggingsvinduet i GP Client trenger det. Hent det hos Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Installasjonsprogrammet henter Wintun fra wintun.net.
WintunFailed=Installasjonsprogrammet kunne ikke hente Wintun. Ingenting er endret.%n%n%1%n%nPrøv igjen, eller hent denne filen på en annen måte og legg den i samme mappe som installasjonsprogrammet:%n%2
WintunBeside=Filen %1 i samme mappe som installasjonsprogrammet er ikke den offisielle, så den ble ikke brukt.
WintunStopped=Nedlastingen av Wintun ble stoppet. Ingenting er endret.
SilentLicense=Wintun har sin egen lisens. Legg til /AcceptWintunLicense=yes for å godta den i en stille installasjon.
FixedFolder=GP Client kan bare installeres i %1.
NewerThere=GP Client %1 finnes på denne datamaskinen, og dette er versjon %2. Hvis du vil tilbake til den eldre versjonen, må du først fjerne GP Client. Identitetene dine beholdes.
ServiceStays=GP Client-tjenesten stopper ikke, så filene kan ikke erstattes. Start datamaskinen på nytt, og prøv igjen.
UpdateIncomplete=Oppdateringen stoppet før den var ferdig, så GP Client kan nå være en blanding av den gamle og den nye versjonen. Kjør dette installasjonsprogrammet på nytt. Det finnes også på https://github.com/techneut92/gp-client/releases
ServiceStarts=Starter GP Client-tjenesten
ServiceFailed=GP Client er installert, men tjenesten virker ikke (%1). Kjør dette installasjonsprogrammet på nytt. Det finnes også på https://github.com/techneut92/gp-client/releases%n%nÅrsaken står i %2
StillRuns=GP Client er fortsatt åpen. Avslutt den med ikonet ved siden av klokken, og prøv igjen.
ServiceNotRemoved=GP Client-tjenesten kunne ikke fjernes (%1), så noe fra den siste tilkoblingen kan fortsatt være der.%n%nVil du fjerne GP Client likevel? Hvis du velger Nei, beholdes alt, og du kan prøve igjen etter en omstart.
