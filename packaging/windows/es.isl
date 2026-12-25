; The texts of the installer in Spanish, on top of those of Inno Setup.

[Messages]
WizardLicense=Licencia de Wintun
LicenseLabel=GP Client necesita el adaptador de red de Wintun, que no forma parte de GP Client.
LicenseLabel3=El programa de instalación obtiene Wintun 0.14.1 de wintun.net, la web de sus creadores. Esta es su licencia. Hay que aceptarla para poder continuar.
CannotContinue=Con Atrás se puede volver a intentar; con Cancelar se sale de la instalación.
UninstalledAll=%1 se ha desinstalado.%n%nLas identidades y la configuración siguen ahí. Para eliminarlas también, hay que borrar estas carpetas:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nSi GP Client recordaba un PIN, está en el Administrador de credenciales de Windows. El controlador de Wintun también se queda, ya que otros programas pueden usarlo.
UninstalledMost=%1 se ha desinstalado, salvo algunos archivos o carpetas que se pueden borrar a mano.%n%nLas identidades y la configuración siguen ahí. Para eliminarlas también, hay que borrar estas carpetas:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nSi GP Client recordaba un PIN, está en el Administrador de credenciales de Windows. El controlador de Wintun también se queda, ya que otros programas pueden usarlo.

[CustomMessages]
ReadyVersions=GP Client %1, con el servicio gpservice %2
ReadyUpdate=Al hacer clic en Instalar, finaliza cualquier conexión VPN de GP Client.%nDespués de la actualización hay que conectarse de nuevo.
ReadyWintun=Wintun 0.14.1 procede de wintun.net o de su archivo zip, si está junto a este instalador.
ReadyWebView2=Microsoft Edge WebView2 no está en este equipo.%nLa ventana de inicio de sesión de GP Client lo necesita. Se puede obtener de Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=El programa de instalación obtiene Wintun de wintun.net.
WintunFailed=El programa de instalación no pudo obtener Wintun. No se ha cambiado nada.%n%n%1%n%nSe puede volver a intentar, o bien obtener este archivo de otra forma y ponerlo junto al instalador:%n%2
WintunBeside=El archivo %1 que está junto al instalador no es el oficial, así que el programa de instalación no lo ha usado.
WintunStopped=La descarga de Wintun se ha detenido. No se ha cambiado nada.
SilentLicense=Wintun tiene su propia licencia. Para aceptarla en una instalación silenciosa, hay que añadir /AcceptWintunLicense=yes.
FixedFolder=GP Client solo se puede instalar en %1.
NewerThere=Este equipo ya tiene GP Client %1, y esta es la versión %2. Para volver a la versión más antigua, primero hay que desinstalar GP Client. Las identidades se conservan.
ServiceStays=El servicio de GP Client no se detiene, así que no se pueden reemplazar sus archivos. Hay que reiniciar el equipo y volver a intentarlo.
UpdateIncomplete=La actualización se detuvo antes de terminar, así que ahora GP Client puede ser una mezcla de la versión antigua y la nueva. Hay que volver a ejecutar este instalador. También está en https://github.com/techneut92/gp-client/releases
ServiceStarts=Iniciando el servicio de GP Client
ServiceFailed=GP Client está instalado, pero su servicio no funciona (%1). Hay que volver a ejecutar este instalador. También está en https://github.com/techneut92/gp-client/releases%n%nEl motivo está en %2
StillRuns=GP Client sigue abierto. Hay que salir de él con el icono que está junto al reloj y volver a intentarlo.
ServiceNotRemoved=No se pudo eliminar el servicio de GP Client (%1), así que puede quedar algo de la última conexión.%n%n¿Desinstalar GP Client de todos modos? Con No, todo se queda como está y se puede volver a intentar después de reiniciar.
