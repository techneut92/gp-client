# GP Client

[![Release](https://img.shields.io/github/v/release/techneut92/gp-client?label=release&color=brightgreen&cacheSeconds=300)](https://github.com/techneut92/gp-client/releases/latest)
[![Copr build status](https://copr.fedorainfracloud.org/coprs/techneut92/gp-client/package/gp-client/status_image/last_build.png?refresh=1)](https://copr.fedorainfracloud.org/coprs/techneut92/gp-client/package/gp-client/)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0--or--later-blue.svg)](./LICENSE)
[![Downloads](https://img.shields.io/github/downloads/techneut92/gp-client/total?label=downloads&color=blue&cacheSeconds=300)](https://github.com/techneut92/gp-client/releases)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-support-FF5E5B?logo=ko-fi&logoColor=white)](https://ko-fi.com/techneut92)

A GlobalProtect-compatible VPN client for Linux and Windows 11. Sign in with a
**smart card** (such as a YubiKey PIV), **single sign-on** (SAML, in a sign-in
window or your browser), a **certificate file** or a **password**; keep your
connections in an encrypted vault; and run the tunnel from the tray.

GP Client 2.0 is a native Rust app drawn with [GPUI](https://www.gpui.rs/). It
keeps the settings and the vault of 1.6, so an upgrade keeps every identity. The
tunnel itself runs in the separate `gpservice` backend of
[GlobalProtect-Service](https://github.com/techneut92/GlobalProtect-Service).

> **GlobalProtect** is a trademark of Palo Alto Networks. This is an independent,
> compatible client and is not affiliated with or endorsed by Palo Alto Networks.

<p align="center">
  <img width="406" src="docs/screenshots/main_disconnected.png" alt="GP Client, ready to connect">
</p>

## Contents

- [Features](#features)
- [How it fits together](#how-it-fits-together)
- [Install](#install)
- [The backend](#the-backend)
- [The sign-in window](#the-sign-in-window)
- [Proxy](#proxy)
- [Translations](#translations)
- [Building](#building)
- [Support](#support)
- [License](#license)

## Features

- **Identities in an encrypted vault.** Every saved connection, its secrets
  included, lives in a ChaCha20-Poly1305 encrypted file under a key derived
  from your master PIN (Argon2id). The PIN can be remembered in the desktop
  keyring, or the Credential Manager of Windows, so the app unlocks on its own.
- **Smart card and PKCS#11.** Client-certificate sign-in with OpenSC, YubiKey
  ykcs11, SoftHSM or p11-kit modules, with the certificates on the card listed
  live, their slot and expiry shown, and a PIN that is stored encrypted or
  asked for at each connect. On Windows the certificates are those that Windows
  lists, without a module.
- **Single sign-on.** A sign-in window that completes on its own while your
  identity provider session is valid, or your browser for identity providers
  that block embedded views. GP Client keeps that session while it runs, so the
  next connect usually has no page to fill in.
- **Certificate file or password**, stored encrypted, and **Detect**, which
  asks the portal which method it wants.
- **Portals and gateways.** MFA prompts, a gateway list with response times,
  a gateway to always use, HIP reports, session extension and a warning
  before the session expires.
- **HTTP or SOCKS5 proxy per identity**, for networks without a direct way to
  the gateway; see [Proxy](#proxy).
- **Scoped DNS per identity**, so only the listed domains resolve through the
  VPN; see [`docs/scoped-dns.md`](docs/scoped-dns.md).
- **Desktop integration.** A tray icon with a connect menu, close to tray,
  start minimized, run at startup, desktop notifications, and float rules for
  Pop Shell and COSMIC. Works on Wayland and X11.
- **Backend install and updates** from inside the app, for dnf, rpm-ostree,
  apt, pacman, zypper and apk systems, and update checks for GP Client itself.
  On Windows one installer brings both, and the app updates each of them.
- **The size you choose**, from 80 to 200 %, for texts and windows: under
  Settings, General, or with Ctrl and +, - or 0 in every window. A size that
  the screen has no room for is not offered.
- **Fifteen languages**, from English, German and Spanish to Frisian and Welsh;
  see [Translations](#translations).

## How it fits together

```
gp-client (this repository)              gpservice (GlobalProtect-Service)
  the app: windows, tray, vault    <---->  runs as root: the tunnel
  unprivileged                     D-Bus system bus, polkit, gp-protocol
     |
     | one sign-in, JSON over stdin and stdout
     v
gp-client-sso
  the sign-in window: GTK 4 and WebKitGTK 6, or WebView2 on Windows
```

- **`gp-client`** is the unprivileged app. It holds the vault, the settings,
  the tray and the connection flow, and links no GPL-licensed code.
- **`gp-client-sso`** shows the identity provider's page for one sign-in and
  then exits. See [the sign-in window](#the-sign-in-window).
- **`gpservice`** owns the tunnel. It is a separate host package because a VPN
  tunnel cannot run in a sandbox, and GP Client reaches it over
  [`gp-protocol`](https://github.com/techneut92/gp-protocol) on the system bus.
  On Windows it is a service that the installer brings, reached over a named
  pipe.

## Install

On Linux, install GP Client and [the backend](#the-backend). On
[Windows 11](#windows-11) one installer brings both. The packages and the
installer are attached to the
[newest release](https://github.com/techneut92/gp-client/releases/latest).

### Flatpak (any distribution)

```bash
curl -fLO "https://github.com/techneut92/gp-client/releases/latest/download/io.github.techneut92.GPClient-$(uname -m).flatpak"
flatpak install --user --or-update "io.github.techneut92.GPClient-$(uname -m).flatpak"
```

The bundles are built for x86_64 and aarch64 on the GNOME 51 runtime, which
Flatpak installs from Flathub. A Flatpak installed this way updates itself from
the release; a Flathub listing is in preparation.

### Fedora

```bash
sudo dnf copr enable techneut92/gp-client
sudo dnf install gp-client
```

On an image-based Fedora (Silverblue, Kinoite, Bazzite, Bluefin), add the
repository file and layer the package:

```bash
sudo curl -Ls -o /etc/yum.repos.d/techneut92-gp-client.repo \
  "https://copr.fedorainfracloud.org/coprs/techneut92/gp-client/repo/fedora-$(rpm -E %fedora)/techneut92-gp-client-fedora-$(rpm -E %fedora).repo"
rpm-ostree install gp-client && systemctl reboot
```

The release also carries `gp-client-<version>-1.x86_64.rpm` and
`gp-client-<version>-1.aarch64.rpm` for an install without COPR.

COPR also builds GP Client for Enterprise Linux 10 (RHEL, AlmaLinux, Rocky),
where WebKitGTK 6 comes from EPEL. The checks of a release install the rpm on
Fedora only.

### Debian and Ubuntu

Debian 13 and Ubuntu 24.04 or newer:

```bash
sudo apt install ./gp-client_<version>-1_amd64.deb    # or _arm64.deb
```

### Arch Linux

```bash
sudo pacman -U gp-client-<version>-1-x86_64.pkg.tar.zst
```

or build the checkout with `makepkg -si` in `packaging/arch`.

### Alpine Linux

Alpine 3.25 or newer: the release carries an `.apk` for x86_64 and aarch64
when the musl build passed every test. Install it with
`sudo apk add --allow-untrusted ./gp-client-<version>-r0-<arch>.apk`, or build
it with `abuild -r` in `packaging/alpine`.

### Windows 11

Download `gp-client-<version>-x64-setup.exe` from the
[newest release](https://github.com/techneut92/gp-client/releases/latest). It installs GP Client and the backend.

> **Does an organization manage the computer?** Then its security team has to know about GP Client, and agree, before
> you install it. GP Client installs a service that runs with all rights and a network adapter, and it connects without
> the official client. Security software can report or stop that, and nothing in GP Client gets around it.

You need Windows 11 on x64 and the rights of an administrator. The sign-in window needs WebView2, which is a part of
Windows 11; Setup says so when it is missing.

1. Compare the SHA-256 of the file with the one in `SHA256SUMS` of the same release. In PowerShell:
   `Get-FileHash gp-client-<version>-x64-setup.exe`. The installer has no signature, so this is the only way to see that
   it is the right file.
2. Double-click it. Because it has no signature, Windows warns with "Windows protected your PC": choose "More info" and
   then "Run anyway". When
   [Smart App Control](https://support.microsoft.com/windows/smart-app-control-faq-285ea03d-fa88-4d56-882e-6698afdb7003)
   is on, Windows can block the installer, and has no exception for one app.
3. Windows asks for the rights of an administrator by itself, so do not choose "Run as administrator": Setup then knows
   less well who you are when it starts GP Client at the end.
4. Accept the licence of [Wintun](https://www.wintun.net), the network adapter. It is not a part of GP Client: Setup
   downloads version 0.14.1 from its makers and checks it. Without internet, or behind a proxy that Setup cannot use,
   get [wintun-0.14.1.zip](https://www.wintun.net/builds/wintun-0.14.1.zip) in another way and put it beside the
   installer.

Another VPN can use Wintun too. When connecting can remove or stop its network adapter, GP Client names that adapter and
asks first. It asks once for each adapter.

**To update**, choose "Update all" in the About tab of the settings when there is a newer release of GP Client or of the
backend, or run the newer installer yourself. Windows asks for the rights of an administrator, for each of the two. A VPN
connection ends, and you connect again afterwards. An older version of GP Client does not go over a newer one: remove GP
Client first. A backend that is newer than the one in the installer stays.

**To install without questions:** `/VERYSILENT /SUPPRESSMSGBOXES /AcceptWintunLicense=yes`. This closes GP Client and
does not start it again. [`docs/packaging.md`](docs/packaging.md#windows) has the exit codes.

**To remove it**, use the list of apps in the settings of Windows. That takes the programs, the service with what it
made, and for every user who is signed in the start at sign-in and the link of the browser sign-in. For another user
those two stay behind and point at nothing. These stay too, so that a later installation finds them:

| What | Where |
|---|---|
| Your identities and settings | `%APPDATA%\gp-client` |
| Cookies of the sign-in window and the log of the app | `%LOCALAPPDATA%\io.github.techneut92.GPClient` |
| A PIN that GP Client remembered | the Credential Manager, as `vault-master-pin.io.github.techneut92.GPClient` |
| The driver of Wintun, which other programs can use | Windows |

### What a native package installs

| Path | |
|---|---|
| `/usr/bin/gp-client` | the app |
| `/usr/libexec/gp-client/gp-client-sso` | the sign-in window |
| `/usr/share/applications/io.github.techneut92.GPClient.desktop` | the desktop entry, which also handles `globalprotectcallback:` links for the browser sign-in |
| `/usr/share/metainfo/io.github.techneut92.GPClient.metainfo.xml` | the software center entry |
| `/usr/share/icons/hicolor/*/apps/io.github.techneut92.GPClient.*` | the icon |

GP Client 2.0 has no AppImage. After an upgrade from the 1.x deb or rpm of the
release page, a dock favourite pinned under their `gp-client.desktop` must be
pinned again; the COPR and Arch packages already used the new name.

## The backend

GP Client 2.0 needs `gpservice` **1.7.0 or a newer 1.x release** from
[GlobalProtect-Service](https://github.com/techneut92/GlobalProtect-Service).
When it is missing, too old or too new, GP Client opens on a backend screen
that names the problem, lists the install steps for your system and installs
or updates the backend with one authentication prompt. Re-check reads the
backend again after an install by hand.

To install it yourself on Fedora, RHEL, AlmaLinux and Rocky:

```bash
sudo dnf copr enable techneut92/globalprotect-openconnect-dw
sudo dnf install globalprotect-openconnect-dw
```

On another distribution, install its package from the
[backend releases](https://github.com/techneut92/GlobalProtect-Service/releases).

On Windows the installer of GP Client brings the backend as a service, and the
backend screen leads to that installer. Newer releases of the backend come from
the About tab of the settings.

## The sign-in window

Single sign-on runs in `gp-client-sso`, a small GTK 4 and WebKitGTK 6 program
that GP Client starts for one sign-in. It reads one request on stdin, shows
the identity provider's page only when the page waits for you, writes one
result on stdout and exits. The request and result are defined in the
[`gp-sso`](crates/gp-sso) crate. Keeping WebKit in its own process keeps the
app free of GTK, and a sign-in page that crashes takes only its own window
down; GP Client then reopens it once with safer graphics.

GP Client looks for the helper at `../libexec/gp-client/gp-client-sso`
relative to its own binary (`/usr/libexec/gp-client/` natively,
`/app/libexec/gp-client/` in the Flatpak), and otherwise next to its binary, as
in a `target/release/` build. A package must keep that layout.

The website data of the sign-in window, such as the identity provider's
cookies, stays in the same place as in 1.6, so a session you kept signs in
without a window right after the upgrade. Session cookies, which have no
expiry date, are not written there: GP Client keeps them in memory per identity
until it quits, so a new connect does not ask for the sign-in again while the
identity provider's session lasts. Forget sign-in in the identity editor
removes what the sites of that identity kept, in both places.

`gp-client-sso --version` prints its version with the GTK and WebKitGTK it
runs on, or with the WebView2.

On Windows the window uses WebView2, which is a part of Windows 11, and the
helper is `gp-client-sso.exe` next to `gp-client.exe`. Without WebView2 the
sign-in ends with a message that names it, and the system browser still works.
WebView2 cannot log in to a SOCKS5 proxy, so an identity with such a login
signs in with the system browser, or needs another proxy when its portal does
not allow the browser. No page loads past the proxy of an identity. The window
never uses the account of Windows: it asks you for a name and password when a
server wants Basic or Digest, and gives no answer to NTLM or Kerberos.

## Proxy

An identity can connect through a proxy, with a backend that supports it. Fill
in **Proxy** on the Connection tab of the identity, as `http://host:port` (a
proxy that allows `CONNECT`) or `socks5://host:port`. A username and password
go in their own fields, never in the address, and are stored encrypted. An
HTTP proxy gets them as Basic authentication. They should then be plain ASCII:
the sign-in window and the backend can encode any other character differently,
and the proxy would refuse one of the two.

For a proxy that wants NTLM or Kerberos, run a relay for it on this machine and
fill in the address of the relay. When the VPN takes all traffic, the proxy
behind the relay needs a route outside the tunnel. Without one, the relay's own
connection goes into the tunnel and the tunnel stops.

The proxy carries the calls to the portal and the gateway, the tunnel and the
built-in sign-in window, and it resolves their names. An identity with a proxy
never connects without it: when the backend does not support a proxy or the
address is not valid, the connect ends with a message that says so.

- **Your own browser** has its own proxy settings. A sign-in in the browser
  uses those and not the proxy of the identity.
- **ESP is not used through a proxy.** The tunnel then runs over TLS.
- **Response times** of the gateways are not measured, as a ping would go past
  the proxy.

## Translations

GP Client speaks English, Danish (Dansk), Dutch (Nederlands), Finnish (Suomi),
Frisian (Frysk), German (Deutsch), Irish (Gaeilge), Norwegian Bokmål (Norsk
bokmål), Norwegian Nynorsk (Norsk nynorsk), Portuguese (Português), Scots,
Scottish Gaelic (Gàidhlig), Spanish (Español), Swedish (Svenska) and Welsh
(Cymraeg). It follows the system language until you choose one under Settings,
General.

The texts are in [`i18n/messages`](i18n/messages), one JSON file per language,
sorted by key, and are compiled into the app. The build fails when a language
lacks a key or a placeholder, and warns about a text that is still the
English one. A text that stays English on purpose, such as a product name, is
listed with its languages and the reason in
[`i18n/same-as-english.txt`](i18n/same-as-english.txt).
[`i18n/project.inlang`](i18n/project.inlang) opens the catalogs in
[inlang](https://inlang.com/)'s editors.

To correct a translation, change the text in the file of its language, such as
`i18n/messages/de.json`, and keep the key and the names in braces. Then
`cargo test -p gp-client --features capture` draws every screen in every
language and says which text does not fit. Open a pull request, or an issue when
you only want to say what is wrong. New languages are welcome too.

## Building

GP Client needs Rust 1.100 or newer, and the development files of GTK 4,
WebKitGTK 6, fontconfig, freetype, libxkbcommon, xcb and D-Bus. At run time it
needs Vulkan or EGL, and OpenSC and pcsc-lite for smart cards.

```bash
# Fedora
sudo dnf builddep packaging/rpm/gp-client.spec
# Debian and Ubuntu
sudo scripts/ci-packages.sh app helper

cargo build --release --locked -p gp-client -p gp-client-sso
target/release/gp-client
```

The app finds the helper next to it in `target/release/`. It talks to the
installed backend on the system bus; with `DBUS_SYSTEM_BUS_ADDRESS` set it uses
that bus instead, for example one that runs the
[mock backend](crates/gp-mock-service).

On Windows it talks to the installed service only, and sends nothing to another
program that took its name. For work on the service, a build without `--release`
also takes the name of a pipe. In an elevated console:
`gpservice --console --pipe gp-dev`; as a normal user:
`cargo run -p gp-client -- --pipe gp-dev`.

The repository is a Cargo workspace:

| Crate | |
|---|---|
| [`crates/gp-client`](crates/gp-client) | the app and its windows |
| [`crates/gp-client-core`](crates/gp-client-core) | vault, settings, connection session, backend install and updates |
| [`crates/gp-client-sso`](crates/gp-client-sso) | the sign-in window |
| [`crates/gp-sso`](crates/gp-sso) | the contract between the app and the sign-in window, and the sign-in data parsers |
| [`crates/gp-mock-service`](crates/gp-mock-service) | a scripted backend for tests and development |

`cargo test --workspace --locked` runs the tests. Run them with
`WAYLAND_DISPLAY` and `DISPLAY` unset: they start their own D-Bus, weston and
Xvfb instances and a mock backend.
`cargo test -p gp-client --features capture --locked` draws every window
without a display and compares it with its picture in
`crates/gp-client/tests/golden/v2`; the report is
`target/capture/report.html`. It also draws every window in each of the other
sizes and says which text does not fit there. On a workstation,
`scripts/cargo-serial` runs one cargo build at a time.

[`docs/packaging.md`](docs/packaging.md) describes the packages and the release,
[`docs/testing-sso.md`](docs/testing-sso.md) the sign-in checks on real systems,
and [`CHANGELOG.md`](CHANGELOG.md) the changes per release.

## Support

If this project saves you some time, you can support its development:

- **Ko-fi**: [ko-fi.com/techneut92](https://ko-fi.com/techneut92) (one-off tips, no account needed)
- **Revolut**: [revolut.me/techneut92](https://revolut.me/techneut92)
- **Ethereum (ETH)**: `0x15d9B8383A7cbe9f99F72aC29106C53bbcf4ea40` (Ethereum network; ETH / ERC-20 only)

[![ko-fi](https://img.shields.io/badge/Support%20me%20on-Ko--fi-FF5E5B?logo=ko-fi&logoColor=white)](https://ko-fi.com/techneut92)
[![Revolut](https://img.shields.io/badge/Revolut-tip-0666EB?logo=revolut&logoColor=white)](https://revolut.me/techneut92)

## License

Copyright © 2026 Dylan Westra (techneut92).

GP Client is free software, licensed under the **GNU General Public License,
version 3 or later (GPL-3.0-or-later)**; see [`LICENSE`](LICENSE). As the sole
copyright holder, the author may also make the software available under other
terms.

The app links no GPL-licensed code; the copyleft backend (`gpservice`) is a
separate program, reached only over the `gp-protocol` contract, and is
distributed under its own license.

The app embeds the Adwaita Sans and Adwaita Mono fonts, which are under the
SIL Open Font License 1.1; see [`assets/fonts/OFL.txt`](assets/fonts/OFL.txt).
Every package installs that licence beside the GPL.
