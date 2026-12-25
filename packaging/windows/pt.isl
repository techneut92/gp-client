; The texts of the installer in Portuguese (Portugal), on top of those of Inno Setup.

[Messages]
WizardLicense=Licença do Wintun
LicenseLabel=O GP Client precisa do adaptador de rede do Wintun, que não faz parte do GP Client.
LicenseLabel3=O Assistente de Instalação obtém o Wintun 0.14.1 junto dos seus criadores, em wintun.net. Esta é a licença deles para o Wintun. Tem de a aceitar para poder continuar.
CannotContinue=Clique em Anterior para tentar novamente, ou em Cancelar para sair da instalação.
UninstalledAll=O %1 foi removido.%n%nAs suas identidades e definições continuam guardadas. Para as remover também, elimine estas pastas:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nUm PIN que o GP Client tenha memorizado está no Gestor de Credenciais do Windows. O controlador do Wintun também fica, porque outros programas podem usá-lo.
UninstalledMost=O %1 foi removido, exceto alguns ficheiros ou pastas que pode eliminar manualmente.%n%nAs suas identidades e definições continuam guardadas. Para as remover também, elimine estas pastas:%n%n%%APPDATA%%\gp-client%n%%LOCALAPPDATA%%\io.github.techneut92.GPClient%n%nUm PIN que o GP Client tenha memorizado está no Gestor de Credenciais do Windows. O controlador do Wintun também fica, porque outros programas podem usá-lo.

[CustomMessages]
ReadyVersions=GP Client %1, com o serviço gpservice %2
ReadyUpdate=Uma ligação VPN através do GP Client termina quando clicar em Instalar.%nVolte a ligar-se depois da atualização.
ReadyWintun=O Wintun 0.14.1 vem de wintun.net, ou do respetivo ficheiro zip ao lado deste instalador.
ReadyWebView2=O Microsoft Edge WebView2 não está neste computador.%nA janela de início de sessão do GP Client precisa dele. Obtenha-o na Microsoft:%nhttps://developer.microsoft.com/microsoft-edge/webview2/
DownloadDescription=O Assistente de Instalação obtém o Wintun em wintun.net.
WintunFailed=O Assistente de Instalação não conseguiu obter o Wintun. Nada foi alterado.%n%n%1%n%nTente novamente, ou obtenha este ficheiro de outra forma e coloque-o ao lado do instalador:%n%2
WintunBeside=O ficheiro %1 ao lado do instalador não é o oficial, por isso o Assistente de Instalação não o usou.
WintunStopped=A transferência do Wintun foi interrompida. Nada foi alterado.
SilentLicense=O Wintun tem uma licença própria. Para a aceitar numa instalação silenciosa, adicione /AcceptWintunLicense=yes.
FixedFolder=O GP Client só pode ser instalado em %1.
NewerThere=O GP Client %1 está neste computador, e esta é a versão %2. Para voltar à versão mais antiga, remova primeiro o GP Client. As suas identidades mantêm-se.
ServiceStays=O serviço do GP Client não para, por isso não é possível substituir os ficheiros dele. Reinicie o computador e tente novamente.
UpdateIncomplete=A atualização parou antes de terminar, por isso o GP Client pode agora ser uma mistura da versão antiga e da nova. Execute novamente este instalador. Também está em https://github.com/techneut92/gp-client/releases
ServiceStarts=A iniciar o serviço do GP Client
ServiceFailed=O GP Client está instalado, mas o serviço não funciona (%1). Execute novamente este instalador. Também está em https://github.com/techneut92/gp-client/releases%n%nO motivo está em %2
StillRuns=O GP Client ainda está aberto. Feche-o com o ícone junto ao relógio e tente novamente.
ServiceNotRemoved=Não foi possível remover o serviço do GP Client (%1), por isso ainda pode restar algo da última ligação.%n%nRemover o GP Client mesmo assim? Se escolher Não, fica tudo como está e pode tentar novamente depois de reiniciar o computador.
