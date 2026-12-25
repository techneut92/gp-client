; The texts of the installer in Finnish, on top of those of Inno Setup.

[Messages]
WizardLicense=Wintunin käyttöoikeussopimus
LicenseLabel=GP Client tarvitsee Wintunin verkkosovittimen, joka ei ole osa GP Clientia.
LicenseLabel3=Asennus hakee Wintunin version 0.14.1 sen tekijöiltä osoitteesta wintun.net. Tämä on tekijöiden käyttöoikeussopimus. Sinun täytyy hyväksyä se, ennen kuin voit jatkaa.
CannotContinue=Valitse Takaisin yrittääksesi uudelleen tai Peruuta poistuaksesi Asennuksesta.
UninstalledAll=%1 poistettiin.%n%nIdentiteetit ja asetukset ovat yhä tallella. Jos haluat poistaa nekin, poista nämä kansiot:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nJos GP Client on tallentanut PIN-koodin, se on Windowsin tunnistetietojen hallinnassa. Myös Wintunin ohjain jää koneelle, koska muut ohjelmat voivat käyttää sitä.
UninstalledMost=%1 poistettiin muutamaa tiedostoa tai kansiota lukuun ottamatta. Voit poistaa ne itse.%n%nIdentiteetit ja asetukset ovat yhä tallella. Jos haluat poistaa nekin, poista nämä kansiot:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nJos GP Client on tallentanut PIN-koodin, se on Windowsin tunnistetietojen hallinnassa. Myös Wintunin ohjain jää koneelle, koska muut ohjelmat voivat käyttää sitä.

[CustomMessages]
ReadyVersions=GP Client %1 ja palvelu gpservice %2
ReadyUpdate=GP Clientin VPN-yhteys katkeaa, kun valitset Asenna.%nYhdistä uudelleen päivityksen jälkeen.
ReadyWintun=Wintun 0.14.1 haetaan osoitteesta wintun.net tai asennusohjelman kansiossa olevasta Wintunin zip-tiedostosta.
ReadyWebView2=Microsoft Edge WebView2 puuttuu tältä tietokoneelta.%nGP Clientin kirjautumisikkuna tarvitsee sen. Hae se Microsoftilta:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Asennus hakee Wintunin osoitteesta wintun.net.
WintunFailed=Asennus ei voinut hakea Wintunia. Mitään ei muutettu.%n%n%1%n%nYritä uudelleen tai hanki seuraava tiedosto muulla tavalla ja siirrä se asennusohjelman kansioon:%n%2
WintunBeside=Asennusohjelman kansiossa oleva tiedosto %1 ei ole virallinen, joten Asennus ei käyttänyt sitä.
WintunStopped=Wintunin lataus pysäytettiin. Mitään ei muutettu.
SilentLicense=Wintunilla on oma käyttöoikeussopimus. Hyväksy se hiljaisessa asennuksessa lisäämällä /AcceptWintunLicense=yes.
FixedFolder=GP Client voidaan asentaa vain kansioon %1.
NewerThere=Tällä tietokoneella on GP Client %1, ja tämä on versio %2. Jos haluat palata vanhempaan versioon, poista ensin GP Client. Identiteetit säilyvät.
ServiceStays=GP Clientin palvelu ei pysähdy, joten sen tiedostoja ei voida korvata. Käynnistä tietokone uudelleen ja yritä sitten uudelleen.
UpdateIncomplete=Päivitys keskeytyi ennen valmistumistaan, joten GP Clientissa voi nyt olla sekaisin vanhaa ja uutta versiota. Suorita tämä asennusohjelma uudelleen. Se on myös osoitteessa https://github.com/techneut92/gp-client/releases
ServiceStarts=Käynnistetään GP Clientin palvelua
ServiceFailed=GP Client on asennettu, mutta sen palvelu ei toimi (%1). Suorita tämä asennusohjelma uudelleen. Se on myös osoitteessa https://github.com/techneut92/gp-client/releases%n%nSyy on tiedostossa %2
StillRuns=GP Client on yhä auki. Lopeta se kellon vieressä olevasta kuvakkeesta ja yritä uudelleen.
ServiceNotRemoved=GP Clientin palvelua ei voitu poistaa (%1), joten viimeisimmästä yhteydestä voi olla vielä jotakin jäljellä.%n%nPoistetaanko GP Client silti? Jos valitset Ei, kaikki säilyy ja voit yrittää uudelleen, kun kone on käynnistetty uudelleen.
