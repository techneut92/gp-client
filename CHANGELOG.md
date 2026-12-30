# Changelog

All notable changes to GP Client are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Releases up to and including **1.4.0** were published as the *gpgui* build of GP
Client, where the GUI and the `gpservice` backend were released in lockstep. From
**1.5.0** onward GP Client is a standalone application in its own repository and
versions **independently** of the backend (which the GUI updates from
[GlobalProtect-Service](https://github.com/techneut92/GlobalProtect-Service)).

## [2.3.0] - 2026-12-30

### Added
- **The size of the interface is yours to choose**, from 80 to 200 %, in the settings under
  General or with Ctrl and +, - or 0 in every window. All windows follow at once, and GP
  Client keeps the size. When the screen has no room for a size it is not offered, and on a
  smaller screen GP Client uses the largest one that fits until there is room again. As
  before, 100 % is the usual size
  ([#72](https://github.com/techneut92/gp-client/issues/72)).

### Changed
- GP Client looks for a new version of itself and of the backend every half hour while it runs.
  It did so when it started and in About only
  ([#73](https://github.com/techneut92/gp-client/issues/73)).
- On Windows the app is as large as on Linux. Its windows and texts were smaller
  ([#72](https://github.com/techneut92/gp-client/issues/72)).
- The installer for Windows brings backend 1.9.2.

### Security
- The libraries for portals, the keyring and screen readers have the fix for
  [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724) too, with zbus 5.19.2.
  Another program of the same user could end their connection with D-Bus.

## [2.2.1] - 2026-12-28

This release is for Windows 11. On Linux only the library for D-Bus changes.

### Added
- **Updates of the backend on Windows.** The About tab says when there is a newer backend,
  and "Update all" installs it without a new installer of GP Client, as on Linux. That
  works from backend 1.9.1 on. The update ends every VPN connection of GP Client on the
  computer, also one of another user, so the button asks for a second click
  ([#67](https://github.com/techneut92/gp-client/issues/67)).

### Changed
- The installer for Windows brings backend 1.9.1.
- The installer for Windows leaves a newer backend that runs as it is, and says which
  version will be there
  ([#67](https://github.com/techneut92/gp-client/issues/67)).

### Security
- On Linux another program could end the connection of GP Client with the backend, the tray
  and the notifications with one D-Bus message
  ([RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724)). zbus 6.9.0
  ignores such a message. The libraries for portals, the keyring and screen readers still
  use zbus 5.19, which has no fix yet: only programs of the same user reach those.

## [2.2.0] - 2026-12-26

GP Client now runs on Windows 11 too. The installer `gp-client-2.2.0-x64-setup.exe`
brings the app and backend 1.9.0, and the
[README](https://github.com/techneut92/gp-client#windows-11) says how to install it.

On Linux backend 1.7.0 is still the oldest one that works, and a proxy and the Rekey
menu need 1.8.0 or newer.
[Backend 1.9.0](https://github.com/techneut92/GlobalProtect-Service/releases/tag/v1.9.0)
is worth the update there. Programs with an open connection no longer wait when the VPN
goes on or off, though some in a container still can. A disconnect from a gateway far
away gives the network back at once, which has run in tests only.

Backend 1.9.0 has only its own tunnel engine. When that cannot serve your gateway, stay
on 1.8.0 and put the line `engine = openconnect` in `/etc/gpservice/tunnel.conf`. Make
that file when it is not there. GP Client itself no longer asks for openconnect, also not
for an identity that had chosen it (see Removed).

### Added
- **GP Client on Windows 11.** One installer brings the app and the backend, which runs
  as a service of Windows, and nothing else has to be installed first. The tray icon and
  the notifications are those of Windows. GP Client starts when you sign in to Windows,
  until you switch that off in the settings, and the PIN that it remembers is in the
  Credential Manager. A second start shows the window of the first. When the service is
  missing or too old, the window says so, and gets the installer or opens the page with
  the releases. The log is
  `%LOCALAPPDATA%\io.github.techneut92.GPClient\logs\gp-client.log`
  ([#53](https://github.com/techneut92/gp-client/issues/53)).
- **An installer for Windows 11 on x64.** It has no signature, so Windows warns when you
  start it: compare it with the `SHA256SUMS` of the release first. It speaks the
  languages of the app that Inno Setup has texts for: English, Danish, Dutch, Finnish,
  German, Norwegian Bokmål, Portuguese, Spanish and Swedish. It downloads the network
  adapter Wintun from its makers, after you accept their licence, and takes the official
  zip beside it when there is no internet. An update closes the app and ends a VPN
  connection. The app opens again at the end, always without the rights of an
  administrator and not after a silent update, and you connect again yourself. The
  removal leaves your identities and says where they are.
- **GP Client updates itself on Windows.** The About tab says when there is a newer
  release. "Update" downloads its installer, compares it with the `SHA256SUMS` of the
  release and opens it, and that updates the app and the service. Windows asks for the
  rights of an administrator, and nothing changes when you stop there. A release without
  an installer for Windows is not offered.
- **The built-in sign-in window on Windows.** It shows the page of the identity
  provider with WebView2, which is a part of Windows 11, and does what the one on
  Linux does: it opens only when the page needs you, always names the server,
  remembers the session of the identity provider for the next sign-in, and refuses
  downloads, permissions and links to other apps. Windows decides which
  certificates are good.
  - The page loads through the proxy of the identity or not at all. WebView2 cannot log
    in to a SOCKS5 proxy: for an identity with one, GP Client says so and advises the
    system browser, or another proxy when the portal does not allow the browser.
  - The window never uses the account of Windows: a server or a proxy that asks for it,
    with NTLM or Kerberos, gets no answer.
  - When the window cannot open, the message names WebView2, and the diagnostics give
    its version.
- **A sign-in with the default browser on Windows** brings you back to GP Client at its
  end. Windows gives it the `globalprotectcallback:` links while such a sign-in waits,
  and not longer. When another program has them, such as the official GlobalProtect
  client, it keeps them, and the window asks you to paste the link of the last page.
- **The certificates of a smart card on Windows.** The editor and the question for
  the PIN list the certificates of the smart cards that are in a reader, so there
  is no module to choose. Two certificates with one name show who issued them and
  until when they are valid, and also the end of their serial number when those
  are the same. The service signs in with the card, so the card stays in while you are
  connected.
  - When the certificate of an identity is not there, because its card is out or the
    identity was made on Linux, GP Client says so, and the identity keeps its own. While
    its card is out, no other certificate is chosen for you, so your PIN does not go to
    another card.
  - Over remote desktop the list also has certificates whose card is out, since Windows
    does not show the readers of the PC there.
- **A question before another VPN on Windows can stop working.** When connecting
  can remove or stop the network adapter of another program, GP Client names it and
  asks first. It asks once for each adapter, and Cancel leaves everything as it is.
- **A check of the service on Windows.** Before GP Client sends anything, it checks that
  it talks to its own service. When another program has taken the name of the service, the
  window says so and what to do, and that program gets nothing.
- **What an identity reports on Windows.** Every identity reports this Windows and its
  version to the gateway, also one that was made on Linux, so the editor does not show the
  reported system there. It also leaves out the VPNC script and the advice about the DNS
  of Chrome, which are for Linux.
- **For developers on Windows:** the program `demo` shows every screen with false data and
  without a service, and a development build takes `--pipe <name>` for a service that an
  administrator runs in a console. The installer has neither.
- **Twelve more languages.** GP Client now also speaks Danish, Finnish, German, Irish,
  Norwegian Bokmål and Nynorsk, Portuguese, Scots, Scottish Gaelic, Spanish, Swedish and
  Welsh, and so does its entry in the menu and the software centre of Linux. It follows
  the system language: a Norwegian system gets Bokmål unless it asks for Nynorsk, and
  one in the Portuguese of Brazil gets Portuguese. The language menus list each language
  by its own name, in alphabetical order. Their search finds "espanol" and "Spanish"
  too, and they stay whole in a low window
  ([#54](https://github.com/techneut92/gp-client/issues/54)).

### Changed
- **A smaller and more readable design.** On Linux the windows, the distances and
  the icons are seven eighths of their size in 2.1.0, and on Windows three quarters.
  Texts shrink less, so the smallest ones stay readable, and the greys of the texts
  are lighter: each of them now has the contrast that WCAG asks for. The editor, the
  settings and their side menu are a little larger in proportion, for the texts. In
  the list of identities a sign-in with a username and password is called "Password",
  which fits.
- **One message for a gateway that the tunnel engine cannot serve.** It gives
  the reason and no longer advises the openconnect engine. The line above the
  button now shows what the backend advises to do next
  ([#51](https://github.com/techneut92/gp-client/issues/51)).
- **The example in the VPNC script field** is the path of the script that comes
  with the backend, `/usr/libexec/gpclient/vpnc-script`
  ([#51](https://github.com/techneut92/gp-client/issues/51)).
- **A release candidate says that it is one.** `--version`, the settings, the
  diagnostics and the log name it `X.Y.Z-rc.N`, and it is offered `X.Y.Z` as an
  update when that is released. The one of 2.0.0 called itself 2.0.0, so it was not
  offered the release. As before, no version is offered a release candidate.
- **Newer versions of the packages that GP Client is built from.** It works and
  looks the same. For packagers: Rust 1.100 is still enough, and the Flatpak is built
  with the Rust extension of Flathub again, not with a toolchain of its own
  ([#57](https://github.com/techneut92/gp-client/issues/57)).

### Removed
- **The choice of a tunnel engine.** Which engine runs is up to the backend. An
  identity that had chosen openconnect now uses the backend's own engine, also
  with a proxy, which 2.1.0 refused
  ([#51](https://github.com/techneut92/gp-client/issues/51)).
  - That includes a 1.8 backend. There only its own settings file,
    `/etc/gpservice/tunnel.conf`, can still ask for openconnect (`engine = openconnect`
    or `native = off`). An identity that had chosen Native keeps it, also when that file
    has `engine = openconnect`.
  - The Rekey menu stays, and a policy that an identity had beside openconnect now
    counts.
  - The stored choice is kept, so 2.1.0 finds it again after a downgrade.
- **The engine in the main window.** The connection details no longer name the
  engine, and the notice that advised another one is gone. The diagnostics
  still name the engine that runs
  ([#51](https://github.com/techneut92/gp-client/issues/51)).
- **The switch "Remember sign-in" of an identity.** It connected with a sign-in that
  the portal had given before, and the gateway then counted the session from that
  first sign-in, so it ended sooner after every new connection.
  - A new connection now signs in again with the single sign-on session that GP Client
    keeps while it runs: no page to fill in as long as the identity provider accepts it,
    and a session of the full length. A gateway that asks for a code asks for it at each
    connection.
  - What the switch had stored, the cookies of the portal too, goes out of the file with
    your identities the first time you unlock it.
  - "Forget sign-in" stays, for a sign-in with another account, and is now there for an
    identity that connects straight to a gateway too.

### Fixed
- **A PIN that the smart card refused is forgotten.** GP Client gave a remembered
  PIN to the card at every connection and every "Detect", also when it was wrong,
  and a card locks after a few wrong ones. Now the next connection asks for one,
  also when you cancelled before the card had answered. An incorrect PIN does not go
  to a card again until you restart GP Client. After a card that was locked, or that
  rejected the PIN for another reason, you can type the same one again.
- **An edit of an identity no longer ends its single sign-on session.** Every save
  dropped the session of the identity provider, so the next connection asked for
  the whole sign-in again. It now goes only when the portal, the user, the method
  or the certificate changes, also when you edit the identity while its sign-in
  window is open. When you give it another name then, "Forget sign-in" is there
  under the new one too.
- **Undo stays within one identity.** On X11 the window of the editor stays while you go
  to another identity, and Ctrl+Z in an empty field could bring back what you had cleared
  there in the identity before, also a password or a PIN
  ([#63](https://github.com/techneut92/gp-client/issues/63)).
- **The remembered PIN with KWallet.** About once in 256 times KWallet refused the
  connection to it, with "Client public key size is invalid", so GP Client could
  not read or store the PIN
  ([#57](https://github.com/techneut92/gp-client/issues/57)).
- **The tray icon comes after an error of the panel too.** When the panel answered
  with an error while GP Client or the panel itself started, there was no icon until
  the next start of one of the two. Now GP Client tries again until the panel takes it
  ([#57](https://github.com/techneut92/gp-client/issues/57),
  [#59](https://github.com/techneut92/gp-client/issues/59)).
- **A desktop without a panel for tray icons.** On Linux, a desktop that takes tray
  icons but says that no panel shows them counts as one without a tray. Closing the
  main window quits GP Client there, and a start in the background opens the window.
  Before, GP Client went on without a window and without an icon
  ([#59](https://github.com/techneut92/gp-client/issues/59)).
- **The window stays under the pointer on COSMIC.** It jumped to the left when you
  started to drag it by its header, because COSMIC counted a title bar of its own
  that the window does not have
  ([#61](https://github.com/techneut92/gp-client/issues/61)).
- **The close button stays in the main window.** In Dutch and Frisian the text
  "Disconnecting" in the header is so long that it pushed the button out. The
  header has a word of its own now ("Verbreken", "Ferbrekke"), and any text that
  is too long is cut there and stays clear of the name of the app.
- **"Reconnecting" is whole in the header.** The Dutch text was cut there. The header
  says "Herverbinden" now, and the tray, the tooltip and the title keep the longer
  text.
- **The drawing of the connection state.** The pulse around the dot is round, where it was
  a square with round corners, and no loose dots show any more beside the ring that turns
  while GP Client connects.
- **Clearer Dutch texts.** What happens when a certificate or PIN is not stored
  reads as a sentence now, and the setup screen says "hoofd-PIN" everywhere.
- **Frisian spelling.** "Ûntskoattelje" and "Út" had lost their accent in five
  texts.

## [2.1.0] - 2026-12-24

The choice of a tunnel engine, the rekey policy and the proxy need backend
1.8.0. Everything else works with 1.7.0 and newer, as before.

### Added
- **Tunnel engine and rekey policy per identity.** With a backend that offers
  the choice, the Connection tab of an identity has two more menus: the engine
  that runs the tunnel (Native or openconnect) and when the native engine
  renews the tunnel's keys: at the interval the gateway gives, at the
  session's lifetime, every so many minutes or never. "Default" leaves both to
  the backend. With an older backend the tab stays as it was and a stored
  choice is kept
  ([#47](https://github.com/techneut92/gp-client/issues/47)).
- **The engine in the connection details.** The details name the engine that
  runs the tunnel. The diagnostics add the engine, the rekey policy and the
  features the backend lists
  ([#47](https://github.com/techneut92/gp-client/issues/47)).
- **A clear message when the native engine cannot serve a gateway.** The
  window and the notification give the reason and advise the openconnect
  engine, except for an identity with a proxy, which openconnect cannot use.
  GP Client never switches engines by itself. When automatic selection skipped
  such a gateway and connected to another one, the main window says so once per
  connection and the details give the reason
  ([#47](https://github.com/techneut92/gp-client/issues/47)).
- **HTTP and SOCKS5 proxy per identity.** With a backend that supports it, the
  Connection tab of an identity has a Proxy field, and a username and password
  once it is filled in. The portal and gateway calls, the tunnel and the
  built-in sign-in window go through the proxy. Only the native engine can use
  one, so the editor does not save a proxy for an identity that asks for
  openconnect. An identity with a proxy never connects without it: with
  openconnect, or with a backend that does not support a proxy, the connect
  ends with a message that says what to change. The diagnostics name only the
  kind of proxy
  ([#47](https://github.com/techneut92/gp-client/issues/47)).

### Deprecated
- **The openconnect engine.** The backend is going to remove it. When the
  backend says so for a connection that still runs on openconnect, the main
  window advises the native engine until you close the notice, once per
  connection. The Connection tab says it at the engine of an identity that
  asks for openconnect. GP Client does not switch by itself: choose Native as
  the tunnel engine of the identity, and report it if that does not work
  ([#47](https://github.com/techneut92/gp-client/issues/47)).

### Changed
- **The backend repository is now `techneut92/GlobalProtect-Service`.** The
  update check, the install steps and the links use the new name. GitHub
  still redirects the old name, so 2.0.1 keeps finding backend releases.

### Fixed
- **Notifications show text from a server literally.** On desktops that read
  markup in notifications, a message from a portal or gateway could change
  how the notification looked, or lose characters such as `<` and `&`.
- **A longer status text is centred.** A text under the status title that
  takes more than one line was aligned to the left, below a centred title.

## [2.0.1] - 2026-12-21

### Fixed
- **A sign-in window that crashes no longer ends the connect at once.** GP
  Client opens it once more by itself. When it crashes again and the Flatpak
  or its runtime was updated since GP Client started, the main window offers a
  restart. The last lines the window wrote before the crash are now in the
  log, without addresses, callbacks and other long values that could hold
  sign-in data ([#40](https://github.com/techneut92/gp-client/issues/40)).
- **Connecting again no longer asks for the full sign-in every time.** Since
  2.0.0 each sign-in runs in a process of its own, and the identity provider's
  session cookies ended with it. GP Client now keeps them in memory per
  identity until it quits and hands them to the next sign-in window, as 1.6.1
  did in effect. They are never written to disk or to the log. Forget sign-in,
  saving or deleting the identity and a rejected sign-in drop them, and a
  sign-in that ignores certificate errors neither gets nor returns them
  ([#41](https://github.com/techneut92/gp-client/issues/41)).

## [2.0.0] - 2026-12-11

### Added
- **One parser for sign-in data.** The `gp-sso` crate holds the contract
  between GP Client and its sign-in helper and the parsers for the sign-in
  callback, the sign-in page and its response headers, so the sign-in window
  and the browser sign-in accept exactly the same data. Beyond what 1.6.1
  read, it accepts the CAS callback form, plain or URL-encoded, base64
  callbacks in the URL-safe alphabet or without padding, a `/` after the
  callback scheme, and completion found in the page or in its response
  headers. The CAS form is read as a web form, so a `+` in it is a space; the
  1.6.1 query form is read as before, with raw values and the last pair of a
  key winning. A `saml-auth-status` other than 1 is reported as a rejected
  sign-in instead of being ignored. A callback over 1 MiB, a username or
  cookie over 8 KiB, a CAS token over 64 KiB, and a value with a control
  character are refused; the error names the part and, for a size, its
  length. Parsed values are never shown in errors or debug output, only their
  lengths.
- **Core of GP Client 2.0.** The `gp-client-core` crate reads and writes the
  1.6.1 `config.json`, the identity vault and the remembered unlock PIN as they
  are, so an upgrade keeps every identity and setting and a downgrade to 1.6.1
  reads what 2.0 wrote. Settings 1.6.1 does not know are written only when set
  and are ignored by 1.6.1. It also holds the app state the windows and the
  tray show, the single-instance guard, the autostart entry and the float
  rules for tiling desktops.
- **COSMIC float rule.** On COSMIC, GP Client adds a tiling exception for its
  window, so it opens floating at its fixed size. The rule has the layout of
  COSMIC's own list of exceptions, and a list GP Client cannot read is left as
  it is.
- **Mock backend for tests and development.** The `gp-mock-service` crate
  serves both backend interfaces, protocol 5 as the 1.6.x backend does and
  protocol 6, on a session bus from scenario files, decodes every request with
  the real protocol types and records every call and signal. A scenario whose
  data the protocol types would silently drop does not load, nor one with a
  request pattern that could never match or an override of a variable it does
  not declare, and a timestamp the backend sends again keeps one value for the
  whole run. It ships a scenario for each sign-in, gateway, cancel, session
  and compatibility case of the 2.0 test plan, including a cancel while a
  saved sign-in is in use and a fresh SAML request for every helper relaunch,
  and `gp-fake-sso`, a scripted stand-in for the sign-in helper. Tests can stop
  one mock and start the next on the same bus at once; a mock never takes the
  bus name from another owner, and the service exits when it loses the bus,
  also when a restart cannot claim the name again. A reader that stops
  reading its records no longer stalls the service, the gateway that never
  answers is a local address, so its timeout does not depend on the network,
  a scripted helper that ignores the end of its input still ends with the
  test that started it, and a GUI that leaves the bus while its sign-in
  request waits for a delayed answer is still reported as a lost controller.
  The scenario format is described in its README.
- **App shell of GP Client 2.0.** The new app opens its main window at the
  1.6.1 size, gives all three windows the 1.6.1 colours, gradients, shadows and
  motion, and bundles Adwaita Sans and Adwaita Mono, so text looks the same on
  every desktop, Frisian letters included. Closing the main window keeps GP
  Client in the tray while the tray runs and quits otherwise. Showing a window
  that is minimized or behind another one opens it in front, also on COSMIC;
  on X11 it comes forward where it was left, also past KDE Plasma's
  focus-stealing prevention. Starting GP
  Client again, or clicking the tray twice, while its window is still
  appearing no longer opens the window a second time. On X11 every window
  keeps its fixed size, as in 1.6.1, so it cannot be maximized and tiling
  window managers float it, and the main window is a dialog; window managers
  such as i3 and Openbox add no title bar or border of their own, and task
  lists and window switchers show the GP Client icon. Hovered support buttons
  brighten as in 1.6.1. A language change re-renders the open windows in
  place, so nothing typed or selected is lost. A window that is opened again
  keeps what was typed, selected or scrolled, including the chosen
  certificate, gateway, gateway username and system type; typed codes, PINs
  and pasted sign-in links are wiped once their prompt or screen is done. When
  a gateway refuses the password, the sign-in is asked again with the username
  that was typed, and only the password is wiped. A
  sign-in prompt or a failed connect opens the main window when it is closed.
  Started hidden without a tray, GP Client opens its window after a few
  seconds instead of staying invisible. Opening another identity while the
  editor has unsaved changes warns first; opening it again within 5 seconds
  discards them. As in 1.6.1, only http and https links open in the browser;
  a link of any other kind is ignored.
- **Sign-in window of GP Client 2.0.** The `gp-client-sso` helper shows the
  identity provider's page in a process of its own: it reads one request,
  answers with one result and ends at once when GP Client closes its input or
  quits. A sign-in that completes by itself, through the callback, the
  response headers or the page, never shows a window; a page that waits for
  the user appears one second after it settles, and after 10 seconds at the
  latest; one that asks for a password or shows a dialog appears at once. Once
  shown, it comes to the front again only when the sign-in needs a decision.
  Sign-in data in the page counts when the response headers announce a sign-in
  without usable data. A rejected sign-in, a page that cannot be loaded and a
  certificate problem are shown in a status row above the page with Cancel,
  and Try again where it helps; an expired, not yet valid, untrusted or
  mismatched certificate is named as such. A temporarily unavailable or
  unreachable page is tried once more with a fresh request before the window
  shows it; a first page that is slow to answer is waited for. The second try
  shows the failure when its first page has not answered within 30 seconds,
  also for a sign-in that starts with a posted form, and that page then stops
  loading, so a late answer cannot change the page or the address behind the
  failure. A page that asks for a password has answered, so that limit never
  ends a sign-in while its password prompt is open, and Try again after a
  failed secure connection on the second try gets the same 30 seconds instead
  of loading without end. Try again after a rejected sign-in reports the sites
  of that sign-in, so GP Client can start it over; after a page that could not
  be loaded it reports none, as the identity provider rejected nothing. While
  the status row blocks the page, the page can no longer open another page or
  ask for a password or a client certificate. A sign-in that ignores
  certificate errors keeps no cookies, cache or other website data, so nothing
  it loaded can reach a later sign-in that checks certificates; it signs in
  afresh each time, and forgetting a sign-in still clears what earlier
  sign-ins kept. A certificate signed by a CA in the listed CA files is accepted after one
  check; the sign-in request is then loaded again, so a form the identity
  provider posts is posted again instead of being lost. Pop-ups open in the
  same window, and a form posted to a new window is posted there with its
  fields. Okta FastPass links open Okta Verify, links to other apps such as
  `mailto:` and `tel:` do nothing instead of ending the sign-in, a page that
  asks for a client certificate ends the sign-in with that reason, and
  downloads, full screen and permission requests are refused. The address bar
  shows the server apart from the path, so a long path never hides the end of
  the server name, and it names the page shown, never one still loading, so a
  link that opens a new window cannot put another server's name over the
  current page; while a certificate problem or a failed load blocks the page,
  it names the server that failed. Pages always run in WebKit's sandbox and
  without a remote inspector, also when
  `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS`,
  `WEBKIT_INSPECTOR_SERVER` or `WEBKIT_INSPECTOR_HTTP_SERVER` is set. Cookies
  that outlast the browser session stay in the cookie file 1.6.1 used, so an
  identity provider session kept in one signs in silently after the upgrade,
  and the folder that holds them, the one 1.6.1 left included, is made private
  to the user on every start. Forgetting a sign-in removes the website data of
  its own sites only, and a sign-in that passes through very many sites still
  ends with its result. `--version` prints the GTK and WebKitGTK versions.
- **Backend install and updates in GP Client 2.0.** The backend screen lists
  the install steps for rpm-ostree, dnf, apt, pacman, zypper and apk systems,
  and its install button runs the same commands for the chosen system through
  pkexec. The last step restarts the VPN service, so a 1.6.x process that is
  still running after an upgrade makes way for the installed backend; when it
  still holds a connection, the install reports that a restart is pending
  instead of success. Update checks for GP Client and the backend run in the
  background and are reused for 15 minutes; a failed check is reported as a
  failure, never as up to date. The backend offered is the newest 1.x release
  from 1.7.0 on, also when newer releases of another major or release
  candidates came out after it. A release counts once its packages and
  `SHA256SUMS` are uploaded, so an update is never offered before its
  download exists. After an install that put the backend in place, GP Client
  checks the backend again on its own.
- **Copy diagnostics.** A plain-text report for support: the GP Client
  version and how it is installed, the OS, the desktop session, the backend
  version, protocol and compatibility, the connection state, the code and
  server of the last failure, the sign-in graphics mode and the WebKitGTK and
  GTK versions. It never holds identity names, usernames, portal paths,
  passwords, cookies, PINs, sign-in data, tunnel addresses or logs.
- **Connection session of GP Client 2.0.** `gp-client-core` now runs the whole
  connection: it checks that the backend speaks protocol 6 before anything
  else and says whether the backend is missing, too old or too new; it asks
  for the smart-card PIN, reads certificate files, checks the portal, signs in
  through the sign-in window or the browser and follows the backend through
  MFA, gateway choice, a gateway's own sign-in, reconnects and the session
  timer. A cancel stops whatever runs at that moment, also the sign-in window
  and a request already on its way to the backend, and ends quietly. The
  gateway list shows each gateway's response time as it arrives, "Always use
  this gateway" is remembered, a remembered sign-in that connects through
  another gateway remembers that gateway, and one the gateway refuses is
  forgotten and replaced by a single new sign-in. A sign-in window that crashes
  on the graphics driver is restarted once with safer graphics, which are then
  kept. Browser sign-in serves the sign-in page from a private local address
  that answers one request, which also makes POST-binding portals work in the
  browser. The session reports connects, ends, the session-expiry warning and
  extension results once per connection, and shows them as desktop
  notifications with the app's icon and an Extend button. One D-Bus connection
  serves the whole session, and no password, PIN, cookie, MFA code or SAML
  request reaches a log, a state broadcast, the debug output or the app's own
  output. The backend check runs again when a backend appears, without
  starting one, on Connect, and on Re-check, which after installing or updating
  the backend leaves the "Backend missing" and "Backend update required"
  screens without a restart of the app; a backend that leaves or crashes is
  never started again because it left. The backend's version and protocol
  range and the sign-in window's last exit code are part of the app state for
  the diagnostics and the backend update check, and the tunnel statistics are
  part of the connection state.
  A slow system authentication dialog is waited for however long it stays
  open. A cancel given while a request to the backend fails still ends the
  connection quietly as cancelled, a cancel while a certificate file hangs
  ends at once, and Detect gives up on such a file after 10 seconds. A
  connection another program starts right after a failed one shows neither
  the identity nor the failure of the one before. A disconnect the backend
  refuses leaves the connection as it was, says so and can be tried again. The session-expiry warning keeps
  time across suspend, and quitting waits at most 3 seconds, also while a
  request to the backend still waits for its answer and while the system bus
  does not answer yet. A connection another
  program started is shown but never answered, extended, announced or stopped
  on quit; only Disconnect stops it. A backend that stops during a connection
  ends it as stopped, and GP Client does not start it again on its own. State
  messages from anyone but the backend are ignored, and only the system bus
  itself can report that the backend left or changed. Forget sign-in now also
  holds when the sign-in window crashes, a sign-in result counts while a
  process the window left behind still runs, and a step that fails after a
  cancel ends quietly. A connection another program starts while GP Client
  prepares its own is shown once that one ends, also when the backend refuses
  it as busy, and the state the backend reports when it appears is not undone
  by older messages. Losing the connection to the system bus ends the
  connection as stopped instead of showing it as connected. The tunnel
  statistics skip the reads they missed instead of catching up in a burst. A
  sign-in issued while the identity's sign-in method or certificate was
  changed is not remembered, and requests that carry secrets leave fewer
  copies of them in memory. A cancel given while GP Client reads what a
  gateway's own sign-in asks for sends no saved password and opens no sign-in
  window. A new sign-in window waits until the one before it has closed, so two
  never share the sign-in data. Messages the sign-in window writes in another
  encoding than UTF-8 no longer stop GP Client from reading the ones after
  them, so a graphics crash is still recognised. A state the backend reports
  just before an older answer to a state request is no longer lost.
- **Controls of GP Client 2.0.** Buttons, text fields, dropdowns, switches,
  tooltips, cards, the settings tab rail and the gateway list are drawn by the
  app itself in the 1.6.1 look. Every control works from the keyboard: Tab
  moves the focus and shows a focus ring, and Enter and Space press. Up or
  Down opens a dropdown. In its list and in a text field's menu, Up, Down,
  Home, End, Page Up and Page Down move, Enter picks (Space too, in a list
  without a search field), and Escape or Tab closes the list without a change.
  In the settings tab rail and the gateway list, Up, Down, Home and End select
  the previous, next, first or last entry. A dropdown opens above its field
  when there is no room below, stays open while its own list scrolls, and
  closes on any other scroll or when its field moves or goes away; a disabled
  dropdown does not open. The language list can be searched and shows each
  language in its own name. Delete asks for a second click within three
  seconds, and files are picked through the desktop's file dialog, also in the
  Flatpak.
- **Screenshot and contrast tests for GP Client 2.0.** The `capture` tool
  (built with the `capture` feature) draws each 2.0 window without a display,
  from fixed app states, and the golden test compares every capture with GP
  Client 1.6.1 or with a reviewed 2.0 capture and writes
  `target/capture/report.html` with both side by side. A case with neither
  fails, unless it is marked as waiting for the owner's review: the report
  lists it under "Pending owner review", and a release check fails while any
  case waits. The 1.6.1 references are re-shot at the real window sizes by
  `scripts/reshoot-1.6.1.sh`, which drives the installed 1.6.1 on a headless
  compositor and stops if anything in its real app data changes. Every
  case is also drawn in Dutch and Frisian, and text cut off by its box fails
  the test unless the case accepts that cut with a reason. A contrast test
  checks every text colour against its background by WCAG; the pairs that keep
  the 1.6.1 look are listed with their ratio and may not get lower.
- **Tray of GP Client 2.0.** The tray icon shows the connection state in the
  chosen shield or ring art, animates while connecting, disconnecting or
  reconnecting, and its tooltip names the state. Its menu opens GP Client,
  shows the status, connects with an identity, disconnects and quits, in the
  language of the app. A left click opens the main window. Inside the Flatpak
  the tray works under the sandbox's bus rules, as in 1.6.1.
- **Main window of GP Client 2.0.** The main window shows every screen of
  1.6.1 in its look: setting up and unlocking the vault, the import from
  gpgui, the backend install, the identity card and the connection status
  with its prompts. A connection in progress shows the step it is on, a
  session the gateway ended shows a neutral "Session ended" instead of an
  error, and an identity whose VPNC script was refused says so on its card.
  The gateway picker lists "Automatic" first and shows how fast each gateway
  answers. A connected session shows its details (tunnel, DNS, routes and
  traffic) and can be extended from the window; it says so when the backend
  listed fewer routes than are in use. The MFA prompt shows the gateway's
  message in full, takes a free text answer and sends it once per prompt.
  "Always use this gateway" cannot be ticked for "Automatic", which keeps no
  gateway. The backend install screen lists the steps for the detected system
  type, and Re-check reads the backend again. When the backend is newer than
  GP Client, the window offers the app update. An install, an update, a sent
  MFA answer and a Re-check carry on in a window that is opened again. A
  prompt opens the main window when it is closed.
- **Identity editor of GP Client 2.0.** The editor opens on Details with the
  name, the portal and "Connect directly as gateway". Detect sends the whole
  form, so the identity's TLS and client settings apply to the probe, shows
  that it is busy, and asks for a portal first when there is none. New per
  identity: Remember sign-in with Forget sign-in, the gateway to use, the
  gateway address family, Send HIP report and Extend sessions automatically.
  MTU, reconnect and DPD take digits only within their ranges, and a VPNC
  script must be one the backend allows, which Save checks with the backend
  again; a stored value outside these rules is shown from the first look at
  the identity, and Save waits until it is fixed, with the reason in the
  footer on every tab. A smart-card certificate shows its slot and expiry: an
  expired one in red, one that expires within 30 days in yellow.
- **Settings window of GP Client 2.0.** Identities, General, Support and
  About look and work as in 1.6.1, and Escape closes the window. The About
  tab shows the app and backend versions, how GP Client runs, the Flatpak
  runtime, the install type and the operating system, updates the backend
  and the app with "Update all" and then offers the restart or reboot the
  update needs; a backend update GP Client cannot install on the system
  points to its release page. An update keeps running when the window is
  closed and shows where it is when the window opens again. "Copy
  diagnostics" under the system details copies the support report. How GP
  Client runs and the result of every update now show in the language of the
  app.
- **Packages of GP Client 2.0.** Every release carries a Flatpak bundle per
  architecture, `io.github.techneut92.GPClient-x86_64.flatpak` and
  `-aarch64.flatpak`, on the GNOME 51 runtime, and the x86_64 bundle once more
  as `io.github.techneut92.GPClient.flatpak`, the file a GP Client 1.6.1
  bundle install updates itself from; a deb for Debian 13 and Ubuntu 24.04 or
  newer; an rpm; an Arch Linux package; and `SHA256SUMS`. COPR builds for
  Fedora, and Alpine 3.25 gets a package once the musl build passes every
  test. Each package installs the sign-in helper beside the app, at
  `/usr/libexec/gp-client/gp-client-sso` (`/app/libexec/gp-client/` in the
  Flatpak), and native packages now also install the software center entry.
  Every package and the Flatpak carry the licence of the embedded Adwaita
  fonts, `OFL.txt`, beside the GPL. A release candidate has its rc in every
  package version, such as `2.0.0~rc.1` (`2.0.0rc1` for Arch, `2.0.0_rc1` for
  Alpine), so the release that follows replaces it. It is published as a
  pre-release on the release page, so neither GP Client 1.6.1 nor 2.0 offers
  it as an update.
- **`gp-client --version`** prints the version and exits, without reaching a
  GP Client that is already running.

### Changed
- **gp-protocol 1.7.0 from crates.io.** GP Client takes the wire protocol
  crate from crates.io, so a build, the Flatpak included, needs no git source.
- **The repository is now a Cargo workspace for GP Client 2.0.** The app, its
  core library, the sign-in helper, the sign-in contract crate shared by both,
  and a mock backend service for tests each get their own crate under
  `crates/`. A lint workflow checks formatting,
  clippy, `cargo deny` and the dependency rules of the new stack, a CI
  workflow runs the workspace tests and the headless captures, and
  `scripts/cargo-serial` runs one cargo build at a time on a workstation.
- **Single instance.** A second start still hands its window request or
  browser sign-in callback to the running GP Client, and 1.6.1 starts still
  work. The running app now answers whether it accepted the message; a browser
  sign-in callback counts as accepted only when a sign-in waits for it and can
  read it. The app reads at most 1 MiB within 5 seconds and accepts only
  `globalprotectcallback:` URLs.
- **The import from gpgui stays.** The screen that imports identities and
  settings from the predecessor app is kept; its expired removal note is gone.
- **The 2.0 message catalogs live in `i18n/`** and are compiled into the app;
  `i18n/project.inlang` points inlang's editors at them.
  The build fails when a language lacks a key or a placeholder of another, a
  text has an unbalanced brace, or a catalog is not sorted by key or repeats
  one, and warns about texts still in English or
  far longer than the English. It also fails when no code calls a key that
  `i18n/pending-keys.txt` does not list, or when code calls a key it lists,
  so every unused text is named. Texts new in 2.0 are English in Dutch and
  Frisian until they are translated, and texts of removed 1.6.1 screens are
  gone.
- **The sign-in options of an identity are on the Authentication tab.** The
  method, Detect, each method's fields and the single sign-on note moved there
  from Details, above the SSO method; existing identities load as before.
- **Every text of 2.0 is in Dutch and Frisian.** The new screens, errors,
  connection steps, sign-in window, tray menu and notifications follow the
  chosen language instead of showing English, and the 1.6.1 texts that 2.0
  rewords follow too. Texts that stay English on purpose, such as product,
  protocol and distribution names, are listed with their reason in
  `i18n/same-as-english.txt`; the build warns only about texts still in
  English that are not listed, and fails when a listed text has since been
  translated.
- **GP Client 2.0 needs backend 1.7.0 or a newer 1.x release.** With an older
  backend it opens on the backend screen, whose button installs the update.
- **The language follows the system again after the upgrade,** until you
  choose one in Settings, and a smart-card certificate picked when
  connecting is asked for once more.
- **The deb and rpm from the release page use the desktop entry
  `io.github.techneut92.GPClient.desktop`,** as the Flatpak and the COPR and
  Arch packages already did, instead of `gp-client.desktop`. A dock favourite
  pinned under the old entry must be pinned again.
- **VPNC scripts are accepted only from the backend's trusted folders:**
  `/etc/vpnc`, `/usr/share/vpnc-scripts`, `/usr/libexec/vpnc-scripts`,
  `/etc/gpservice/scripts` and `/usr/libexec/gpclient`, with the script and
  every folder above it owned by root and not writable by group or others.
  An identity with another script shows "Not allowed" after unlocking and in
  the editor, and its connects fail until the script is moved or the field
  is cleared.
- **MTU, reconnect timeout and DPD interval have ranges.** A stored value
  outside them is shown as invalid in the editor and is still sent as before
  until it is changed, but other changes to that identity can be saved only
  after it is fixed.
- **Downgrading the deb or rpm from the release page to 1.6.1** needs the
  browser sign-in handler registered again, because the default handler then
  names the 2.0 desktop entry, which those 1.6.1 packages do not install:
  `xdg-mime default gp-client.desktop x-scheme-handler/globalprotectcallback`.
  The COPR and Arch packages of 1.6.1 install
  `io.github.techneut92.GPClient.desktop` and need nothing.
- **The deb and rpm have new names,** `gp-client_<version>-1_<arch>.deb` and
  `gp-client-<version>-1.<arch>.rpm`, instead of the `GP.Client` names of 1.x.
- **The settings and identity editor windows are larger than in 1.6.1.**
  Settings opens at 640x720 instead of 560x620, and the identity editor (the
  connection manager) at 690x740 instead of 600x640, so fields, lists and
  descriptions get more room and less of each tab needs scrolling. The main
  window keeps its 460x822.

### Removed
- **The Tauri and Svelte app of 1.x.** `src-tauri/` and `ui/` are gone, and
  with them Node, pnpm and the web frontend build.
- **The AppImage.** GP Client 2.0 ships none; use the Flatpak bundle or a
  native package instead.

### Fixed
- **A damaged `config.json` no longer resets every setting.** GP Client runs
  on the defaults and leaves the file alone until a setting is changed; that
  save keeps the old file as `config.json.invalid`, also when it belongs to
  another user, and a failed save leaves the old file in place. The identity
  picked in the main window still changes meanwhile and is saved with that
  first setting. A damaged file no longer makes a later unlock
  overwrite the connection settings of every identity with defaults, as it
  did in 1.6.1.
- **A vault that opens but cannot be read is no longer shown as empty.** 1.6.1
  showed no identities and its next save erased them all; now the vault is
  reported unreadable, never written, and only a reset removes it.
- **The Pop Shell float rule matches the window.** The `gp-client` entry, which
  never matched, is replaced by one for `io.github.techneut92.GPClient`.
- **Float rules are written only for a tiling desktop in use.** The 1.6.1
  Flatpak created a Pop Shell config file on every desktop, because its file
  access creates the folder. GP Client now adds the Pop Shell rule only to a
  config file Pop Shell made itself, and the COSMIC rule only in a COSMIC
  session. A rule file that is a symlink, as dotfiles managers make, gets the
  rule at its target and stays a link.
- **GP Client's windows keep their size on Linux.** Each window gives its own
  size as both its smallest and its largest size, also on Wayland, so tiling
  desktops that float fixed-size windows, such as COSMIC, float them as they
  floated 1.6.1. On Wayland a window also keeps its size when the desktop
  proposes another one, including on COSMIC, which marks floating windows as
  tiled; only a maximized or fullscreen window takes the desktop's size.
  Until now a window on Wayland allowed any size up to the graphics card's
  limit.
- **The autostart entry shows the app icon.** It now names
  `io.github.techneut92.GPClient` instead of `gp-client`. An entry that is a
  symlink, as dotfiles managers make, is updated at its target and stays a
  link, as in 1.6.1, also when the target file is missing. A settings save
  changes the entry only when Run at startup or Start minimized changed.
- **A leftover temporary file can no longer widen file permissions.** The
  vault and config are written through a newly created private temporary
  file every time.
- **Checking for a system keyring no longer opens it.** 1.6.1 read the stored
  unlock PIN to see whether a keyring was there, which could ask to unlock a
  locked keyring. GP Client now only asks the session bus whether a Secret
  Service runs, and asks again after a vault reset.
- **The app starts as fast without a network.** Nothing on the way to the
  first screen waits for the update check, which gives up after 5 seconds
  without a connection and 10 seconds in all; until it answers, the install
  steps name backend 1.7.0.
- **A backend update is offered only when it is newer than the running
  service.** 1.6.1 also offered one whenever it could not read the installed
  version, which reinstalled an up-to-date backend; GP Client 2.0 does that
  only for a 1.6.x service, which reports no version. A backend that GP
  Client has just installed is not offered again while the old service still
  runs.
- **The backend install waits for a busy package manager.** apt-get and
  zypper wait up to two minutes for a lock that another program holds, such
  as automatic updates after login, instead of failing at once; the manual
  steps use the same commands.
- **A failed update check no longer makes the install name an older
  backend.** 1.6.1 then installed 1.4.0. GP Client keeps the release an
  earlier check found, asks once more when the install starts without one,
  and only then names 1.7.0. When a newer backend is already installed, the
  install keeps it and only restarts the VPN service, so apt no longer
  refuses the install and pacman and apk no longer downgrade the backend.
- **Updating a layered backend on an image-based system takes one step.**
  The new package replaces the old layer in one rpm-ostree transaction, so a
  failed update leaves the old backend in place; 1.6.1 removed it first and
  could leave the next boot without one. The manual steps use the same
  command, which 1.6.1's steps lacked while an older backend was layered.
- **The install button works on openSUSE.** zypper now takes the unsigned
  release RPM, whose download is checked against `SHA256SUMS`, instead of
  aborting without a prompt, and a repository it could not refresh no longer
  turns a finished install into a failure.
- **The backend install brings curl where it is missing,** as on a stock
  Alpine or a minimal Debian system, in the install button and the manual
  steps alike, and so does the command to update the Flatpak bundle by hand.
  The Flatpak self-update, which cannot install it, says that curl is missing
  instead of failing with a shell error.
- **The backend install downloads through the proxy the app uses.** pkexec
  dropped the proxy, so behind a mandatory proxy the update check worked and
  the download failed. The Flatpak self-update passes it to the host as well.
- **A stalled download fails instead of hanging.** The install and the
  self-update give up on a server that does not connect within 10 seconds or
  sends less than 1 KiB/s for 30 seconds.
- **The Flatpak self-update installs the bundle for this machine's
  architecture into the installation the app runs from,** the user or the
  system one, instead of adding a user install beside a system one. Only an
  install from the GitHub bundle updates itself: a Flathub install, or one
  whose origin cannot be read, never does, and GP Client points to
  `flatpak update` or the software center instead. Flathub is recognized by
  the `flathub` remote the app came from, also when that remote points at a
  mirror, and by Flathub's address under another name, so an install from
  Flathub's website that kept no `flathub` remote never gets the bundle
  beside it either. A restart after the update starts the same installation.
  The command to update by hand downloads the same release as the update
  button, not the one GitHub marks as latest. The origin is read again right
  before each update, so an app that was reinstalled from Flathub while it
  ran no longer puts the bundle back.
- **"Update GP Client" no longer shows a package manager command that finds
  nothing.** Only COPR carries GP Client, so dnf and rpm-ostree show their
  upgrade command only when the package manager says GP Client came from a
  repository. A package installed from a release asset, the rpm included, is
  updated from the release page instead, as on apt, pacman, zypper and apk
  systems; on an image-based system `rpm-ostree upgrade` updated the system
  and left GP Client as it was.
- **The system type is detected the same way in the Flatpak and natively.**
  Both now read the host's os-release, so an Ubuntu host with dnf installed
  is no longer taken for a dnf system inside the Flatpak.
- **A release candidate counts as older than its release** when versions are
  compared for updates.
- **The tray appears when the panel starts after GP Client.** 1.6.1 showed no
  tray for the rest of the session when no panel was there at its start; now
  the tray also starts then and shows once the panel or the GNOME
  AppIndicator extension comes up.
- **Closing the main window follows the tray as it comes and goes.** 1.6.1
  decided once at start whether closing hides the window, so after the panel
  or the AppIndicator extension stopped, closing left GP Client running with
  no window and no tray icon.
- **The tray menu says why it lists no identities.** With an unlocked vault
  that holds none it says "No identities yet" instead of asking to unlock the
  app, and identity names with an underscore show in full instead of
  underlining the next letter.
- **Disconnecting no longer looks like connecting.** 1.6.1 showed
  "Connecting" and a Cancel button while a connection closed; the main window
  now says it is disconnecting, and its button is disabled until it is done.
- **The status pill and the connection steps follow the app language.** In
  1.6.1 the pill and the step lines in the footer stayed English in Dutch and
  Frisian.
- **"Session expires" shows the time left alone,** such as "11h 59m",
  instead of "expires in 11h 59m".
- **A refused connect says why.** 1.6.1 showed only "Error" in the footer and
  dropped the message; the footer now shows the failure's detail.
- **"Add identity" on the empty card is as wide as its label,** as the 1.6.1
  style meant it to be, instead of the full width of the card.
- **The connected time counts from the start of the tunnel,** not from when
  the window first saw the connection.
- **The smart-card chips are read again after a PIN prompt, once connected
  and when the window opens,** so a certificate's expiry and a token that was
  inserted meanwhile are current. 1.6.1 read them only when an identity was
  picked, the vault unlocked or the identities changed.
- **The identity editor keeps what it shows.** A saved certificate the card
  does not list stays saved and shows as "Not present". A name already in use
  is refused under the name field. Delete asks for a second click. Clear on a
  new identity resets the whole form, the PKCS#11 module included, and a
  detection or certificate scan still running no longer fills it afterwards.
  Choosing the PKCS#11 module that is already selected keeps the saved
  certificate. Only the chosen method's credentials are saved. A portal that
  asks for a certificate selects the certificate file when the identity has
  one, else the smart card with its certificate list shown. An empty
  User-Agent shows the default. The title follows the portal while there is
  no name. Opening another identity with unsaved edits warns first and takes a
  second open within five seconds. A revealed row scrolls into view instead of
  the end of the form. A rename is one write, so a failed save keeps the old
  name. Certificate scans and the file dialog no longer freeze the window.
- **A failed update check no longer reads "Up to date".** Settings says that
  the check failed and why, and shows no state for what it could not check.
- **A missing backend reads "not installed"** in the update box, as in the
  details below it, without an "Up to date" pill.
- **"Updated" and the restart follow only an app that updated itself.** When
  the update opens the release page or fails, Settings says so and offers no
  restart.
- **"Update all" goes away after a backend update that needs no reboot,** and
  after a failed backend update the app reads "Skipped" instead of staying
  "Queued".
- **"Saved" shows only once the settings were written.** A failed save shows
  its error, and the message stays in view when the tab is scrolled.
- **The identities list in Settings follows the vault.** A locked vault shows
  that it is locked instead of "No identities yet", and Add identity waits
  for the unlock.
- **Remember unlock is off and disabled without a system keyring,** with a
  line that says why.
- **Each settings tab keeps its own scroll position,** and "Check again" waits
  for the check that is running.
- **The support QR codes keep their shape** instead of being stretched.
- **Settings opens on General,** as it has since 1.6.0; the 1.6.0 notes said
  it opens on Identities.
- **A sign-in window that stays blank on the graphics driver recovers.** When
  WebKit cannot create its GBM buffers, as with some NVIDIA drivers, the
  window stayed blank and the safer graphics never applied, because only a
  crash of the window counted. GP Client now reads WebKit's message about it,
  closes the blank window itself and opens it once more with shared-memory
  rendering, also when the window crashed or was closed first; after a
  sign-in that works, the setting is kept. A window closed without that
  message still ends the sign-in as cancelled.
- **`manifest-for-commit.sh` builds the commit it names.** It takes the
  Flatpak manifest and `cargo-sources.json` from that commit, not from the
  working tree.

### Security
- **A second start talks only to a GP Client of the same user.** Before it
  hands over a window request or a browser sign-in callback, a second start
  checks that the running instance belongs to the same user. When another
  user holds the name, or its holder takes no connection within 5 seconds, a
  plain start opens on its own instead of exiting or waiting forever. A start
  that carries a browser sign-in callback never opens the app: when no GP
  Client of the same user takes the callback, also when none runs, it exits,
  so the callback never stays in the command line of a running app.
- **Saving the vault no longer leaves copies of saved passwords in freed
  memory.** The identities are encoded into one buffer of the exact size,
  which is wiped after the save, and the key derivation from the master PIN
  wipes its intermediate values, from which the vault key could be computed.
  Unlocking still leaves such a copy of a saved secret that contains a quote,
  a backslash or a control character, as 1.6.1 did: the JSON decoder
  unescapes it in a buffer it does not wipe.
- **The remembered unlock PIN is removed whenever Remember unlock is off.**
  Every settings save with it off removes the PIN again, so a removal that
  failed on a locked keyring is retried. A new vault stores the PIN only when
  Remember unlock is on and saved, and otherwise removes a PIN left by an
  older vault. While `config.json` is damaged the PIN stays, because its
  setting is unknown; the first change of any setting, the language included,
  writes a new file, and when that file has Remember unlock off the PIN is
  removed too.
- **The log never shows vault content.** A vault that opens but cannot be
  read is logged with the kind and position of the error only.
- **Downloads are checked before they are installed.** The backend install
  and the Flatpak self-update download the release's `SHA256SUMS` and stop
  before installing anything when the package is not listed there or does
  not match. Both download over HTTPS only, also when a server redirects, and
  no other user can change the downloaded file between the check and the
  install. The download reads no curlrc, so an `insecure` line in the user's
  own can no longer turn off the certificate check, the one proof that the
  package and `SHA256SUMS` come from GitHub. The update check follows no
  redirect to plain HTTP either.
- **The backend install starts pkexec and its shell by their paths,** so a
  program named `pkexec` or `sh` earlier on the user's `PATH` can no longer
  run as root or show its own password dialog. The password dialog's details
  show the install commands, while proxy credentials reach the shell on its
  input and never show in the process list.
- **The backend install on Alpine accepts no unsigned repository index.** apk
  turns its signature checks off for everything in the transaction that
  installs the unsigned release package. In 1.6.1 a stale repository index
  refreshed during that install was therefore taken unsigned too, so a
  hostile mirror or anyone on the network path could add a dependency that
  ran as root. The package's dependencies now go in first with the checks
  on, and the package itself installs with the network off, in the install
  button and the manual steps alike.

## [1.6.1] - 2026-10-01

### Fixed
- **The window no longer glitches on WebKitGTK 2.54.** The Flatpak's GNOME 50
  runtime and current distributions moved to WebKitGTK 2.54, which composites
  with Skia. GP Client switched WebKit's DMA-BUF renderer off everywhere, a
  workaround for a Wayland crash on older WebKitGTK, and on 2.54 that is
  exactly what makes the window glitch or paint incompletely. The app now
  decides at startup from the WebKitGTK version it loads: the renderer is only
  switched off below 2.54, and a `WEBKIT_DISABLE_DMABUF_RENDERER` already set in
  the environment still wins. The Flatpak no longer sets the variable, and the
  autostart entry no longer forces it.

## [1.6.0] - 2026-08-09

### Fixed
- **Flatpak sign-in no longer fails with "Unacceptable TLS certificate".** On
  hosts running p11-kit 0.26+ (e.g. Fedora 44), the GNOME runtime's trust
  bridge to the host can't speak the newer RPC protocol, so the sandbox's trust
  store comes up empty and every certificate — public or corporate — is
  rejected, blocking browser SSO entirely. The sign-in webview now falls back
  to verifying the server certificate against the CA bundle the runtime already
  ships (preferring the host's bundle, which also carries private/corporate CA
  anchors, via a read-only `host-etc` mount) and only proceeds if it genuinely
  validates — a bad certificate is still rejected. When the trust bridge works,
  this stays completely dormant (GH #23).
- **The window no longer stays pinned above everything after being revealed
  from the tray.** Raising the window uses a brief always-on-top toggle to beat
  Wayland focus-stealing prevention, but clearing it on the very next line raced
  the compositor still applying the raise, and on some compositors (KDE/Plasma,
  Mutter) the two coalesced and left the window permanently on top. The un-pin
  is now deferred until just after the raise has settled, so the window comes
  forward and then behaves like a normal window.

### Changed
- **A smart card removed mid-session is now reported by the backend, not
  guessed by the GUI.** When the tunnel drops because the smart card was pulled,
  the backend (1.6.0) classifies it and the GUI shows "Smart card not found —
  re-insert your card and reconnect" directly, instead of scanning the reader
  itself after the fact (GPS-2). Requires backend wire-protocol v5; a mismatched
  older backend shows the usual "update" prompt.

## [1.5.2] - 2026-07-20

### Fixed
- **Updating the backend no longer fails with a curl 404 when the app and the
  backend are on different versions.** The backend update step downloaded the
  rpm/deb at the *app's* latest version number; since the two now release
  independently, that URL usually doesn't exist. The backend step (and its
  status text) now uses the backend's own latest release (GPC-59).
- **"Update all" no longer crashes with `ReferenceError: Can't find variable: which`.**
  A helper in the About tab was silently miscompiled by the build toolchain (an
  inline-generic arrow function lost its entire parameter list), which broke the
  combined app + backend update in the released 1.5.1 build (GPC-58).
- **Flatpak bundles no longer report a stale version in software centers.** The
  flatpak manifest installed a trimmed duplicate of the appstream metainfo that
  never received new release entries (1.5.1 bundles showed "Version: 1.5.0");
  the manifest now installs the single flathub metainfo, and the duplicate is
  removed.

## [1.5.1] - 2026-07-20

### Changed
- **New identities default to portal mode** (previously gateway mode). Editing an
  existing identity is unaffected — it keeps its saved mode. Most GlobalProtect
  deployments front their gateways with a portal, so this is the better default;
  the gateway/portal toggle in the identity editor is unchanged.
- **Portal mode is no longer experimental.** The full portal flow — portal login,
  gateway picker, gateway login, tunnel — has now been verified end-to-end against
  a live GlobalProtect portal with a PKCS#11 smart-card identity. Smart-card
  portal connects need backend **1.5.1** (it fixes a PKCS#11 sign-in bug and a
  dropped tunnel-start after the gateway pick); the in-app updater will offer it.

## [1.5.0] - 2026-07-19

### Added
- GP Client is now a standalone application with its own release line, continuing
  from the earlier gpgui builds and versioning independently of the `gpservice`
  backend.
- **Store certificate / Store PIN, per smart-card identity** (Details tab, GPC-50).
  A smart-card identity can now choose *not* to store its certificate and/or PIN:
  *Store certificate* off picks the cert at connect; when on, a *Store PIN* toggle
  appears, and off enters the PIN at connect. Revealed rows slide in and the editor
  smoothly scrolls to keep them in view. Existing identities are unchanged (cert +
  PIN stored as before). At connect the smart-card block is a **certificate picker**:
  it scans the token and lists the certs whenever the PIN isn't stored, pre-selecting
  the stored cert / your last pick (remembered per identity) / the first cert; the
  chosen cert is threaded through `submit_pin` so the connection re-targets to it —
  so *Store certificate off* now picks at connect instead of failing.
- **Smart-card-removed detection** (GPC-37 / GPS-2): when a smart-card session
  ends unexpectedly (e.g. the hourly HIP recheck can't find the card because it
  was removed, and the portal logs the session out), the disconnect
  notification and status line now say "Smart card not found — re-insert your
  card and reconnect" instead of a bare "connection ended". User-initiated
  disconnects are unaffected.
- **Scoped DNS per identity** (GPC-35): the identity editor has a new *DNS
  domains* list. When set, only those domains resolve through the VPN's DNS
  servers; everything else stays on your normal resolvers. Requires a
  1.5-or-newer backend (older backends ignore the setting and keep routing all
  DNS through the tunnel).
- **Portal mode, experimental** (GPC-36): the identity's *Connect directly as
  gateway* toggle now works when turned off — the backend runs the portal flow
  (portal login, gateway list, gateway login with the portal cookie). Needs a
  1.5-or-newer backend. Interactive MFA/token challenges are answered in portal
  mode too — the portal's RSA/OTP challenge opens the same inline MFA card as a
  gateway challenge. Portal mode has not been verified against a live portal.
- **Connect-time gateway picker** (GPC-36): when the portal offers more than one
  gateway, the connecting window pauses on a picker — each row shows the
  gateway's name, address and a live latency estimate (a TCP handshake to its
  TLS port, color-coded), with the backend's region-preferred gateway
  pre-selected so *Continue* keeps the old automatic behavior. Needs a backend
  with the `GatewaySelect`/`select_gateway` handshake (1.5-or-newer); single-
  gateway portals and direct-gateway identities never see the prompt.
- **Inline connect-time challenges (UI ready, dormant).** The connecting window
  can now show an **MFA challenge** — a 6-digit code for TOTP/SMS/RSA-token, plus
  a **push / tap-to-confirm** "Waiting for approval" variant — and a **smart-card
  PIN prompt** that names the card in use (e.g. "Unlock your Yubico smart card to
  authenticate") and shows a **smart-card block** — a card row with the token
  label and the PKCS#11 module beneath it (GPC-43) — with the hero orb shrinking
  to make room. They're wired to `submit_mfa` / `resend_mfa` / `submit_pin`; push
  tap-to-confirm stays dormant until a backend surfaces it (GPS-17).
- **"Update GP Client" screen for a too-new backend** (GPC-42 / GPS-18): the
  inverse of the backend-install screen. When the host's `gpservice` speaks a
  newer wire protocol than this app understands, GP Client now shows an update
  screen — the two app/backend versions side by side, an **Update GP Client**
  button, and a manual command **matched to how the app was installed** (Flatpak
  installs the `.flatpak` bundle straight from the latest GitHub release with
  `curl`, since there's no Flatpak remote yet; native uses the package manager) —
  instead of failing to connect. Detection reads
  the backend's advertised protocol range (`gpservice --protocol`); backends too
  old to advertise one are treated as compatible.
- **Create-vault now confirms your master PIN.** First-run setup has a second
  "Re-enter your PIN" field and rejects a mismatch or a PIN under 4 characters —
  the master PIN can't be recovered, so this guards against a typo locking you out.
- Licensed under the GNU General Public License v3.0-or-later (see `LICENSE`).
- Multi-language interface: English, Dutch (Nederlands) and Frisian (Frysk),
  including the localized desktop entry.
- One-time import of settings from the previous gpgui app on first run, with an
  optional prompt to remove the old app after a confirmed switch.

### Changed
- **First-run vault screen tidied.** The *New master PIN* and *Confirm PIN* fields
  now have proper labels and breathing room between them (was a cramped pair of
  boxes), and the language picker is pinned to the bottom of the window behind a
  divider. The "unlock automatically on this device" option is unchanged.
- **Connection settings and the SSO method are now per-identity.** Reported OS,
  user-agent, client version, MTU, reconnect timeout, force-DPD, VPNC script,
  local hostname, the IPv6 / DTLS / XML-POST / ignore-TLS toggles, and the SSO
  method (embedded webview vs. system browser) moved off the global settings
  window onto each identity, so different portals can carry different tuning. Your
  existing global values are migrated onto every saved identity automatically on
  the first unlock after updating — nothing is lost.
- **Settings reorganised.** The settings window now opens on an **Identities**
  list at the top of the sidebar (above General · Support · About); the old
  Authentication and Connection tabs are gone — those options live inside each
  identity now. Adding or opening an identity opens a dedicated editor window.
  The main window's **Manage identities** now opens Settings → Identities (the
  standalone manager window is retired).
- The main-window identity block is now a compact **portal · auth · gateway**
  summary — the DNS-scope row moved into the identity editor (Connection tab)
  where it's edited — and the window is back to **822 px** tall, which the
  trimmed block fits without scrolling.
- **Every language picker is now searchable** — the Settings › General row and
  the picker on the setup / lock / backend screens — and lists each language by
  its native name with the English name beneath it (e.g. *Nederlands · Dutch*),
  so it stays findable whatever language the interface is in (GPC-46). The
  underlying dropdown component gained optional search + a "no matches" state.
- The identity editor's **DNS domains** field now carries a short caveat that
  Chrome's built-in "Async DNS" resolver can cause intermittent timeouts on VPN
  DNS, with a *Learn more* link to [`docs/scoped-dns.md`](docs/scoped-dns.md) —
  which documents the scoped-DNS feature and how to disable Chrome's async
  resolver (flag or the `BuiltInDnsClientEnabled` policy). Firefox and other
  glibc-based apps are unaffected.
- Trimmed the "Requires backend 1.5 or newer" sentence from the identity editor's
  scoped-DNS hint; the main window already flags the backend requirement where it
  matters.
- Backend compatibility now enforces a real minimum backend version (**1.3.1**,
  the first backend that can run the authentication handoff) instead of comparing
  the GUI's version against the backend's `major.minor`. That comparison assumed
  the two shared a version line and reported a spurious mismatch once they drifted
  apart (e.g. GUI 1.5.0 against backend 1.4.0). A backend older than the minimum
  is now treated like a missing backend and routes to the install/upgrade screen.

### Fixed
- The install version used when GitHub's release API is unreachable or
  rate-limited now points at 1.4.0 (was a stale 1.3.0, below the minimum the
  client can connect through). The package download itself still requires a
  connection — this only covers the API lookup.
- Widened the spacing between the language picker's globe icon/label and the
  dropdown on the backend-install, setup, lock and import screens — the tight
  gap read as if they were touching (GPC-34).
- The outdated-backend screen's action button reads "Update backend" again — a
  duplicated translation key had replaced it with the status text "Backend
  update available".
- **Flatpak: the smart-card cert picker works again** (GPC-52). The bundled
  `libpcsclite` was installing to `/app/lib64`, which isn't on the Flatpak
  loader path, so the in-sandbox token scan failed (`CKR_GENERAL_ERROR`) and the
  connect-time picker showed an empty "Smart card" row. Forcing the pcsc-lite
  build to `--libdir=lib` pins it where the loader looks, independent of the
  SDK's meson default. Stored-cert connections were unaffected.

## [1.4.0] - 2026-07-14

### Changed
- The client reaches the privileged backend exclusively over the D-Bus system
  service; the loopback WebSocket transport has been removed. Requires the 1.4.0
  backend.

### Fixed
- Reconnecting after resume from sleep is fast and leak-proof: the gateway's host
  route is re-pinned to the physical interface before reconnecting (the NIC flap
  drops it), so the tunnel returns in seconds instead of stalling on a dead route
  for minutes, and nothing leaks while it is down since the tunnel is never torn
  down.

## [1.3.1] - 2026-07-12

### Added
- Backend groundwork for the independent GUI: `gpservice` can now run
  authentication itself (prelogin, smart-card mTLS, SAML and gateway login),
  driven over the wire protocol. No change to how the app connects.

## [1.3.0] - 2026-07-12

### Added
- Reconnect immediately on resume from sleep (reusing the existing session) with
  an honest "Reconnecting…" state instead of claiming Connected while the tunnel
  is dead.
- Ported upstream 2.6.x improvements: host-id is sent so gateway SAML gets its
  authentication-override cookie, a portal-cookie cache lets CLI reconnects skip
  SAML, more robust external-browser sign-in, and Microsoft Defender detection in
  the HIP report.

### Fixed
- Fixed the remaining daily SSO crash (the sign-in window was created and revealed
  off the GTK main thread).

## [1.2.11] - 2026-07-12

### Fixed
- Fixed an intermittent crash when the window was revealed from the tray or by a
  second launch (the window was shown from a background thread, which GTK
  disallows).

## [1.2.10] - 2026-07-12

### Fixed
- Fixed the window not coming to the front when opened from the tray icon or menu
  — it now reliably raises and takes focus, including on Wayland compositors like
  COSMIC.

## [1.2.9] - 2026-07-08

### Fixed
- Fixed smart-card reconnects failing with "data not available" on Flatpak (the
  backend now restarts cleanly between sessions for a fresh card read).
- Disabled accidental zoom (Ctrl+scroll / pinch) in the fixed-size windows.

## [1.2.8] - 2026-07-07

### Fixed
- Fixed "Start minimized" being ignored at login — with the option off, the app
  now shows its window when it autostarts instead of always starting hidden.

## [1.2.7] - 2026-07-07

### Fixed
- Fixed "Update all" so it moves the backend to the latest version too, instead of
  re-installing the current one and leaving the backend behind.

## [1.2.6] - 2026-07-07

### Fixed
- Fixed the relaunch-from-tray crash on Flatpak (the 1.2.4 fix didn't work inside
  the sandbox).
- The VPN tunnel is now torn down if the app quits or crashes while connected, so
  `tun0` is never left dangling.

## [1.2.5] - 2026-07-07

### Fixed
- Fixed smart-card (PKCS#11 / YubiKey) connections failing with "data not
  available" after a card re-seat, pcscd restart, or suspend/resume — the backend
  now recovers automatically without a service restart.

## [1.2.4] - 2026-07-07

### Fixed
- Fixed a crash when relaunching the app from the launcher while it was still
  running in the tray — it now reveals the existing window instead.

## [1.2.3] - 2026-06-28

### Changed
- One "Update all" button (replacing the separate app/backend buttons) that
  narrates each step and offers a Restart/Reboot button to apply the update.

## [1.2.2] - 2026-06-28

### Fixed
- Under Flatpak, the About screen now reads the backend version and install type
  from the host (they showed "?" / "Flatpak" before).

## [1.2.1] - 2026-06-28

### Fixed
- Fixed the main-screen connection timer (was stuck at 00:00:00) and stopped the
  tray menu from showing long error text.

## [1.2.0] - 2026-06-28

### Changed
- Webkit-free backend: the SAML SSO webview now runs in-process in the GUI, so the
  backend package no longer needs libwebkit2gtk. SSO is remembered across
  reconnects within a session.

## [1.1.2] - 2026-06-28

### Fixed
- Fixed the main-screen Update banner button (it did nothing); the main window is
  slightly taller so the banner no longer makes the content scroll.

## [1.1.1] - 2026-06-27

### Added
- Update-available badge (app and backend) with a startup check; redesigned About
  showing app and backend side by side.

### Fixed
- Fixed "Update backend" on atomic/rpm-ostree systems.

## [1.1.0] - 2026-06-27

### Added
- Shared `gp-protocol` wire crate with negotiated version ranges so the GUI and
  backend can't drift, with clearer update/downgrade guidance on mismatch.

### Changed
- Quieter `gpservice` journal.

## [1.0.5] - 2026-06-27

### Added
- Ubuntu 26.04 apt repository (openSUSE Build Service); per-distro install docs.

### Changed
- A deb install smoketest now gates releases.

## [1.0.4] - 2026-06-27

### Added
- Fedora COPR now also builds for Enterprise Linux 10 (RHEL / AlmaLinux / Rocky).

### Changed
- COPR publish is gated on the RPM install test.

## [1.0.3] - 2026-06-27

### Added
- Fedora COPR packaging; Nix flake builds from source; store screenshots.

### Changed
- Patch-tolerant backend compatibility warning.

## [1.0.2] - 2026-06-26

### Changed
- In-app update downloads and reinstalls the new Flatpak; tidier update UI.

## [1.0.1] - 2026-06-26

### Changed
- Flatpak: run the bundled gpauth for SSO; clearer backend-install progress.

## [1.0.0] - 2026-06-24

### Added
- Initial fork release: smart-card prelogin, Tauri GUI, tray client.
