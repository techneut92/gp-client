; The texts of the installer in Dutch, on top of those of Inno Setup.

[Messages]
WizardLicense=Licentie van Wintun
LicenseLabel=GP Client heeft de netwerkadapter van Wintun nodig. Die hoort niet bij GP Client.
LicenseLabel3=Setup haalt Wintun 0.14.1 op bij de makers, op wintun.net. Dit is hun licentie. U kunt pas verder als u die accepteert.
CannotContinue=Klik op Vorige om het opnieuw te proberen, of op Annuleren om Setup af te sluiten.
UninstalledAll=%1 is verwijderd.%n%nUw identiteiten en instellingen staan er nog. Wilt u die ook weg hebben, verwijder dan deze mappen:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEen pincode die GP Client heeft onthouden staat in Referentiebeheer van Windows. Het stuurprogramma van Wintun blijft ook, want andere programma's kunnen het gebruiken.
UninstalledMost=%1 is verwijderd, op een paar bestanden of mappen na. Die kunt u zelf verwijderen.%n%nUw identiteiten en instellingen staan er nog. Wilt u die ook weg hebben, verwijder dan deze mappen:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nEen pincode die GP Client heeft onthouden staat in Referentiebeheer van Windows. Het stuurprogramma van Wintun blijft ook, want andere programma's kunnen het gebruiken.

[CustomMessages]
AgreedCaption=Voordat u installeert
AgreedDescription=Wat GP Client op deze computer verandert
AgreedText=GP Client maakt verbinding met een GlobalProtect-VPN zonder de officiële client. Het installeert een service die alle rechten op deze computer heeft, en een netwerkadapter.%n%nBeheert een organisatie deze computer? Dan moet het securityteam GP Client kennen en akkoord zijn voordat u het installeert. Beveiligingssoftware kan het melden of tegenhouden, en Setup doet niets om dat te omzeilen.
AgreedBox=Deze computer is alleen van &mij, of het securityteam weet ervan en is akkoord
AgreedNeeded=Overleg eerst met het securityteam van uw organisatie en zet dan het vinkje.
OthersCaption=Een ander programma gebruikt Wintun
OthersDescription=GP Client kan de verbinding daarvan verbreken
OthersText=GP Client gebruikt de netwerkadapter van Wintun, en iets anders op deze computer doet dat ook:%n%n%1%n%nAls Wintun voor GP Client start, verwijdert het adapters van een oude versie en adapters die uitgeschakeld zijn. Ook kan het een ouder stuurprogramma vervangen. Een andere VPN kan daardoor stoppen met werken.%n%nWeet u niet wat dit is, breek de installatie dan af.
OtherDriver=een ouder stuurprogramma van Wintun, versie %1
ReadyVersions=GP Client %1, met de service gpservice %2
ReadyUpdate=Een VPN-verbinding via GP Client stopt als u op Installeren klikt.%nMaak na de update opnieuw verbinding.
ReadyWintun=Wintun 0.14.1 komt van wintun.net, of uit het zipbestand ervan naast deze installer.
ReadyWebView2=Microsoft Edge WebView2 staat niet op deze computer.%nHet inlogvenster van GP Client heeft het nodig. Haal het op bij Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Setup haalt Wintun op van wintun.net.
WintunFailed=Setup kon Wintun niet ophalen. Er is niets veranderd.%n%n%1%n%nProbeer het opnieuw, of haal dit bestand op een andere manier op en zet het naast de installer:%n%2
WintunBeside=Het bestand %1 naast de installer is niet het officiële, dus Setup heeft het niet gebruikt.
WintunStopped=Het downloaden van Wintun is gestopt. Er is niets veranderd.
SilentLicense=Wintun heeft een eigen licentie. Accepteer die bij een stille installatie met /AcceptWintunLicense=yes.
FixedFolder=GP Client kan alleen in %1 worden geïnstalleerd.
NewerThere=GP Client %1 staat op deze computer, en dit is versie %2. Verwijder eerst GP Client als u terug wilt naar de oudere versie. Uw identiteiten blijven staan.
ServiceStays=De service van GP Client stopt niet, dus de bestanden kunnen niet worden vervangen. Start de computer opnieuw op en probeer het nog eens.
ServiceStarts=De service van GP Client wordt gestart
ServiceFailed=GP Client is geïnstalleerd, maar de service werkt niet (%1). Voer deze installer opnieuw uit.%n%nDe reden staat in %2
StillRuns=GP Client is nog open. Sluit het af met het pictogram naast de klok en probeer het opnieuw.
ServiceNotRemoved=De service van GP Client kon niet worden verwijderd (%1). Er kan dus nog iets van de laatste verbinding zijn.%n%nToch GP Client verwijderen? Met Nee blijft alles staan en kunt u het na een herstart opnieuw proberen.
