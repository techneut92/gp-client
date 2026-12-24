; The texts of the installer in English, on top of those of Inno Setup.

[Messages]
WizardLicense=License of Wintun
LicenseLabel=GP Client needs the network adapter of Wintun, which is not a part of GP Client.
LicenseLabel3=Setup gets Wintun 0.14.1 from wintun.net, its makers. This is their license for it. You must accept it before you can continue.
CannotContinue=Click Back to try again, or Cancel to exit Setup.
UninstalledAll=%1 was removed.%n%nYour identities and settings are still there. To remove them too, delete these folders:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nA PIN that GP Client remembered is in the Credential Manager of Windows. The driver of Wintun stays too, since other programs can use it.
UninstalledMost=%1 was removed, but for a few files or folders that you can delete by hand.%n%nYour identities and settings are still there. To remove them too, delete these folders:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nA PIN that GP Client remembered is in the Credential Manager of Windows. The driver of Wintun stays too, since other programs can use it.

[CustomMessages]
AgreedCaption=Before you install
AgreedDescription=What GP Client changes on this computer
AgreedText=GP Client connects to a GlobalProtect VPN without the official client. It installs a service that runs with all rights on this computer, and a network adapter.%n%nDoes an organization manage this computer? Then its security team has to know about GP Client, and agree, before you install it. Security software can report or stop it, and Setup does nothing to avoid that.
AgreedBox=This computer is &mine alone, or the security team knows and agrees
AgreedNeeded=First check with the security team of your organization, and then tick the box.
OthersCaption=Another program uses Wintun
OthersDescription=GP Client can break its connection
OthersText=GP Client uses the network adapter of Wintun, and something else on this computer does so too:%n%n%1%n%nWhen Wintun starts for GP Client, it removes adapters of an old version and those that are switched off, and it can replace an older driver. Another VPN can stop working by that.%n%nWhen you do not know what this is, cancel the installation.
OtherDriver=an older driver of Wintun, version %1
ReadyVersions=GP Client %1, with the service gpservice %2
ReadyUpdate=A VPN connection through GP Client ends when you click Install.%nConnect again after the update.
ReadyWintun=Wintun 0.14.1 comes from wintun.net, or from its zip file beside this installer.
ReadyWebView2=Microsoft Edge WebView2 is not on this computer.%nThe sign-in window of GP Client needs it. Get it from Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=Setup gets Wintun from wintun.net.
WintunFailed=Setup could not get Wintun. Nothing was changed.%n%n%1%n%nTry again, or get this file in another way and put it beside the installer:%n%2
WintunBeside=The file %1 beside the installer is not the official one, so Setup did not use it.
WintunStopped=The download of Wintun was stopped. Nothing was changed.
SilentLicense=Wintun has a license of its own. To accept it in a silent installation, add /AcceptWintunLicense=yes.
FixedFolder=GP Client can only be installed in %1.
NewerThere=GP Client %1 is on this computer, and this is version %2. To go back to the older version, first remove GP Client. Your identities stay.
ServiceStays=The service of GP Client does not stop, so its files cannot be replaced. Restart the computer and try again.
ServiceStarts=Starting the service of GP Client
ServiceFailed=GP Client is installed, but its service does not work (%1). Run this installer again.%n%nThe reason is in %2
StillRuns=GP Client is still open. Quit it with the icon beside the clock, and try again.
ServiceNotRemoved=The service of GP Client could not be removed (%1), so something of the last connection can still be there.%n%nRemove GP Client all the same? With No everything stays, and you can try again after a restart.
