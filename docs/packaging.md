# Packaging and release

Every package installs the same two programs in the same layout:

| | native | Flatpak |
|---|---|---|
| app | `/usr/bin/gp-client` | `/app/bin/gp-client` |
| sign-in helper | `/usr/libexec/gp-client/gp-client-sso` | `/app/libexec/gp-client/gp-client-sso` |
| desktop entry | `/usr/share/applications/io.github.techneut92.GPClient.desktop` | `/app/share/applications/...` |
| metainfo | `/usr/share/metainfo/io.github.techneut92.GPClient.metainfo.xml` | `/app/share/metainfo/...` |

The app finds the helper at `../libexec/gp-client/gp-client-sso` relative to
its own binary, else next to it. The desktop entry and metainfo live in
`packaging/linux/`, the icons in `assets/icons/`. The desktop entry also
declares `x-scheme-handler/globalprotectcallback` for the browser sign-in.
`gp-client.desktop`, which only the 1.x deb and rpm release assets installed,
is gone; the COPR and Arch packages of 1.x already used the app id.

The app embeds the Adwaita fonts, so every package and the Flatpak install
`assets/fonts/OFL.txt` beside the GPL text (`/usr/share/doc/gp-client/` in
the deb, `/usr/share/licenses/gp-client/` elsewhere,
`/app/share/licenses/io.github.techneut92.GPClient/` in the Flatpak), and the
licence fields name `GPL-3.0-or-later AND OFL-1.1`.

## What the release builds

`.github/workflows/release.yaml` runs on a `v*` tag, on a pull request to
`main` and by hand. Only a tag publishes.

| Asset | Architectures | Built by | Checked by |
|---|---|---|---|
| `io.github.techneut92.GPClient-<arch>.flatpak`, and the x86_64 one as `io.github.techneut92.GPClient.flatpak` | x86_64, aarch64 | flatpak-builder in `ghcr.io/flathub-infra/flatpak-github-actions:gnome-51`, from `packaging/flatpak/` | `flatpak run --version`, the helper's `--version` and case 14, desktop-file-validate, appstreamcli; the helper flow cases 1, 8, 10, 12 and 16 in the sandbox and a sub-sandbox |
| `gp-client_<version>-1_<amd64,arm64>.deb` | x86_64, aarch64 | cargo-deb on Ubuntu 24.04 | installed in `debian:13`, `ubuntu:24.04` and `ubuntu:26.04` |
| `gp-client-<version>-1.<arch>.rpm` | x86_64, aarch64 | cargo-generate-rpm from the same binaries | installed in `fedora:44`, `rpm -V` |
| `gp-client-<version>-1-x86_64.pkg.tar.zst` | x86_64 | `packaging/arch/PKGBUILD` in `archlinux:base-devel` | namcap, installed |
| `gp-client-<version>-r0-<arch>.apk` | x86_64, aarch64 | `packaging/alpine/APKBUILD` in `alpine:3.25` | allowed to fail; attached only when the musl build also passes the capture tests |
| `gp-client-<version>-x64-setup.exe` | x86_64 | `packaging/windows/build.ps1` on Windows Server 2025, with the service (see [Windows](#windows)) | `build.ps1`, before it makes the installer; nothing installs it in the workflow |
| `SHA256SUMS` | | the publish job | `scripts/release-assets-check.sh` |

Every installed package goes through `packaging/smoke/installed.sh`: both
binaries load every library, `gp-client --version` prints exactly
`gp-client <version>` (a build with a test feature prints more), the helper
answers a request of another contract version with `internal` and exit 3,
the desktop entry and metainfo are in place and valid, and `OFL.txt` is
installed. The smoke jobs also check the installed package version. The rpm
installed in `fedora:44` also starts under a headless weston with the mock
backend (`packaging/smoke/headless.sh`, weston 15 or newer) and must map its
window and keep running for 10 seconds.

The update flow inside the app downloads
`io.github.techneut92.GPClient-<arch>.flatpak` and `SHA256SUMS`; a native
install is updated through its package manager or the release page. A GP
Client 1.6.1 bundle install updates itself from
`io.github.techneut92.GPClient.flatpak` without an architecture, so the
publish job adds the x86_64 bundle under that name too. There is no AppImage.

A release candidate (`vX.Y.Z-rc.N`) carries its rc in every package version,
so the release that follows replaces it: `X.Y.Z~rc.N` for the deb, the rpm
and COPR, `X.Y.ZrcN` for Arch, `X.Y.Z_rcN` for Alpine, and in the Flatpak a
metainfo release `X.Y.Z~rc.N` of type `development`.
`scripts/check-version.sh --versions TAG` prints these versions for the
workflow. GitHub turns a `~` in an asset name into a dot, so the deb and rpm
files of an rc have a `-` there instead, such as
`gp-client_2.0.0-rc.1-1_amd64.deb`.

The programs of an rc say `X.Y.Z-rc.N`: `--version`, the settings, About, the
log and the diagnostics, and on Windows the installer, its name and the list
of installed programs. The app compares by SemVer, so an rc is offered
`X.Y.Z`, and nothing before it. `Cargo.toml` keeps `X.Y.Z`. The rc comes from
the environment variable `GP_PRERELEASE`, which `crates/gp-sso/build.rs`
reads when the programs are built. It takes `rc.N`, N from 1 on, is empty or
not set for anything else, and stops the build when it has another form. A
file in the source tree would need a commit that only the tag has, since the
Flatpak and the source RPM are built from the commit itself. Some builds
start without the variables around them, so each of these names it itself:

| Build | Where the rc comes from |
|---|---|
| deb, rpm | `GP_PRERELEASE` of the job |
| COPR | `prerelease` in the spec, which `srpm.sh` writes into it |
| Arch, Alpine | `pkgver`, which the job sets to the version above |
| Flatpak | the manifest, where `manifest-for-commit.sh` names it for both programs |
| Windows | `GP_PRERELEASE` of the job, and `-BackendPrerelease` for the service |

The deb and the rpm are built on Ubuntu 24.04 with stable Rust, so they need
glibc 2.39 and GTK 4.14 or newer. Their package metadata, dependencies
included, is in `[package.metadata.deb]` and
`[package.metadata.generate-rpm]` of `crates/gp-client/Cargo.toml`.

## Before a release

- `scripts/check-version.sh vX.Y.Z` must pass. It checks that `Cargo.toml`,
  `Cargo.lock`, the spec's `Version` and newest `%changelog` entry, the
  PKGBUILD and APKBUILD `pkgver`, the Flatpak manifest's `tag` and the newest
  metainfo `<release>` all name the workspace version, that `CHANGELOG.md`
  starts with `## [X.Y.Z] - <date>`, and that the metainfo release has that
  date and no `type="development"`.
- A release builds only from crates.io: publish the gp-protocol release and
  replace its git dependency in `Cargo.toml` first. `check-version.sh`
  refuses a `git+` source in `Cargo.lock` for a release tag.
- Release candidates are tagged `vX.Y.Z-rc.N`. They build the same assets
  with the rc in their versions and may still start the changelog with
  `[Unreleased]`. They publish a GitHub pre-release with every asset and
  `SHA256SUMS`, its notes taken from `[Unreleased]` (or from the version's
  entry once it is dated), that is never marked latest: neither GP Client
  1.6.1, which asks for the latest release, nor 2.0, which skips pre-releases,
  offers it as an update. An rc does not go to COPR on its own (see COPR).
- `scripts/release-notes.sh TAG` prints the text of the release page. That of
  an rc starts with what an rc is, that the app offers the release but never
  the next rc, and the commands that install the Flatpak and the rpm of that
  page, since those in the README take the newest release. For the other files
  it links to the README of that tag, so the steps there have to be right for
  the rc.
- `scripts/test-release-scripts.sh` tests these scripts, that the Arch, Alpine
  and Flatpak builds and the spec get the rc, and that `srpm.sh` writes it into
  the spec; the lint workflow runs it. It does not see the deb and the rpm of
  the release and the installer for Windows. When one of those loses its rc,
  only the run on an rc tag shows it: the smoke checks there stop a deb or an
  rpm that says another version, and the upload finds no installer with the rc
  in its name.
- `packaging/flatpak/cargo-sources.sh --check` must pass, which the release
  checks run too.
- `packaging/windows/service-tag.txt` has to name the newest release of the
  service, which goes into the installer for Windows, and both lock files the
  same `gp-protocol`. With an older one, each new installation begins with an
  update of the service from the app. `scripts/check-service-tag.sh`
  stops a release tag that names another one, and an rc gets a note in the job
  summary. To keep an older one on purpose, add the line
  `without vX.Y.Z: <reason>` below the tag, with the newest release in it.
  While the service does not have that release yet, a pull request, a manual
  run and an rc tag take the commit or the rc tag of the line
  `until then <ref>`. With the tag `vX.Y.Z-rc.N` there the service says that
  rc, which can be another one than that of the app, and with a commit none.
- The release checks also run the tests marked `at_release`. No text waits for
  a caller (`i18n/pending-keys.txt` is empty), no item in
  `crates/gp-client/src` expects to be dead code (`expect(dead_code)`), every
  text is translated or `i18n/same-as-english.txt` says why it stays in
  English, and no capture case waits for review (`pending_review`). They gate
  a release tag only; on a pull request, a manual run and an rc tag the job
  passes and writes what is still pending to its summary.

## Flatpak

`packaging/flatpak/io.github.techneut92.GPClient.yml` is the Flathub manifest:
GNOME 51, Flathub's Rust for the build (see below), pcsc-lite and OpenSC built
in, and two modules from the same git source, the helper and the app.
`cargo-sources.json` vendors every crate for the offline build:

```bash
packaging/flatpak/cargo-sources.sh           # after every Cargo.lock change
packaging/flatpak/cargo-sources.sh --check   # regenerated equals committed
```

It needs Python with aiohttp, PyYAML and exactly tomlkit 0.13.3, the version
Ubuntu 26.04 ships and the release checks use: tomlkit writes the vendored
`Cargo.toml` of a git dependency, and other versions lay it out
differently, so `--check` would fail. Where the system has another version, a
virtual environment outside the checkout does:

```bash
python3 -m venv ~/.cache/gp-cargo-sources
~/.cache/gp-cargo-sources/bin/pip install aiohttp PyYAML tomlkit==0.13.3
PYTHON=~/.cache/gp-cargo-sources/bin/python packaging/flatpak/cargo-sources.sh
```

`flatpak-cargo-generator.py` is a copy of the one in
[flatpak-builder-tools](https://github.com/flatpak/flatpak-builder-tools).

The manifest names the release tag. `manifest-for-commit.sh` writes a copy
that builds a given commit of a local checkout instead; the release workflow
and `flatpak-build.sh` use it:

```bash
packaging/flatpak/flatpak-build.sh    # builds HEAD into target/flatpak/
```

Rust comes from Flathub's `org.freedesktop.Sdk.Extension.rust-stable`, on the
branch of the freedesktop SDK under GNOME 51, 26.08. It has to ship at least
the workspace's `rust-version`, 1.100. That is the measured minimum:
`gpui-pre-macros` 0.3.16 calls `str::trim_prefix`, stable since Rust 1.100,
and fails to build on 1.99 although it declares no `rust-version`; the gtk-rs
crates declare 1.92.

### Flathub

The Flathub repository `io.github.techneut92.GPClient` gets this manifest and
`cargo-sources.json` at each release, with the tag's `commit:` added next to
`tag:` in both gp-client modules. The `x-checker-data` entries let Flathub's
external data checker propose new tags.

The permissions, as the submission explains them:

- `--share=network`: update checks, the identity provider's pages in the
  sign-in window, and the loopback address the browser sign-in returns to.
- `--socket=pcsc`: smart cards through the host's pcscd.
- `--system-talk-name=io.github.techneut92.GPService`: the VPN backend. A
  tunnel cannot be created from a sandbox, so `gpservice` is a host package on
  the system bus, protected by polkit.
- `--talk-name=org.freedesktop.secrets`: Remember unlock keeps the vault PIN
  in the Secret Service item GP Client 1.x created.
- `--talk-name=org.freedesktop.Notifications` and
  `--talk-name=org.kde.StatusNotifierWatcher`: notifications and the tray icon.
- `--talk-name=org.freedesktop.Flatpak`: host commands through
  `flatpak-spawn --host`. The backend cannot be sandboxed, so the app installs
  and updates it on the host: it reads the host's os-release to choose the
  package manager, runs the install through pkexec after checking the download
  against `SHA256SUMS`, and restarts the service. It also registers the app
  with the host's `xdg-mime` as the handler of the sign-in callback scheme for
  the browser sign-in, reads with `flatpak info` where the app was installed
  from so that a Flathub install never updates itself, restarts itself after
  updating a GitHub bundle install, reboots after a backend update on an
  image-based system when the user asks, and removes the predecessor app
  `gpgui` after importing its identities when the user asks.
- `--filesystem=xdg-config/autostart:create`: Run at startup. The app writes
  and removes only its own entry, `gp-client.desktop`, the name 1.x used.
- `--filesystem=xdg-config/pop-shell:create` and
  `--filesystem=xdg-config/cosmic/com.system76.CosmicSettings.WindowRules:create`:
  the windows have a fixed size and must float on tiling desktops. The app
  adds only its own rule, only when Pop Shell or COSMIC is in use, and re-reads
  the file right before an atomic rename.
- `--filesystem=~/.var/app/io.github.techneut92.gpgui:ro`: the one-time import
  from the predecessor app.
- `--filesystem=host-etc:ro`: the host's CA bundles, which the sign-in window
  falls back to when the runtime's trust store cannot verify a corporate
  identity provider.

The document portal (`org.freedesktop.portal.Desktop`) needs no `--talk-name`:
Flathub's linter refuses one for portals, and the sandbox reaches portals
without it.

## Windows

One installer, made with [Inno Setup 7](https://jrsoftware.org/isinfo.php) from `packaging/windows/gp-client.iss`, brings
the app, the sign-in window and the service to `C:\Program Files\GP Client`. The release workflow builds it, from the tag
of the app and the release of the service that `packaging/windows/service-tag.txt` names. To take a newer service, change
that file. A release of the service alone reaches a computer [from the app](#how-the-app-updates-itself-and-the-service).
Inno Setup has a fixed version and a SHA-256 in `release.yaml`, and NASM a fixed version in
`scripts/ci-nasm.ps1`.

By hand it takes a Windows 11 with Rust and its component `rust-docs`, Inno Setup 7, PowerShell 7 and what OpenSSL needs
to build (Perl and NASM), and a clean checkout of both repositories side by side:

```powershell
packaging\windows\build.ps1 -Backend ..\GlobalProtect-Service
```

`build.ps1` builds the release programs of both, so that none is older than its commit. It stops when a checkout has
changes that are not committed, when the two were made with another `gp-protocol`, when a program does not print the
version of its checkout, and `gpservice` the commit too, or when one needs a DLL that is not a part of Windows, such as
the Visual C++ runtime. For a release candidate, set `$env:GP_PRERELEASE` to its `rc.N` and give that of the service with
`-BackendPrerelease`. The result is `target\installer\gp-client-<version>-x64-setup.exe` with its SHA-256 beside it. The
workflow uploads the installer only, and `SHA256SUMS` lists it with the other assets.

The programs hold the paths of the folders that they were built in, for the messages of a crash. When those lie in the
folder of a user they name that user, and `build.ps1` stops. So both checkouts, `CARGO_HOME` and `RUSTUP_HOME` lie
elsewhere, such as in `D:\`. The workflow does that too. The form for tests takes any programs.

**Licences.** `licenses.ps1` writes them into the folder `licenses` of the installation: those of both programs, all
crates in them, OpenSSL, the fonts and the standard library of Rust. It compares the texts that a crate brings with the
licence that it names, and stops when one is missing. For a crate that forgot its text, add that of its project to
`packaging/windows/licenses`, and never a standard text without a name for a licence that asks for the owner, such as MIT.

### Wintun

The licence of the signed DLL is not a free one, so neither the DLL nor its zip is in a repository or in the installer.
Setup downloads the official zip, compares its SHA-256, unpacks it with `tar.exe` of Windows, and compares that of the
DLL and of `LICENSE.txt` again while it copies them. The DLL and its licence lie beside the service.

- **The text on the page** is `wintun-LICENSE.txt` of this repository, since the user has to accept it before the
  download. It is the same file as in the zip: Inno Setup refuses to make an installer when its hash is another one, and
  Setup does not install a zip that has another text.
- **A zip beside the installer** with the right hash goes before the download. It is copied first and compared then.
- **A proxy:** the download uses the settings of the user whose rights Setup has. When another administrator typed their
  password, those are of that administrator.
- **No network, no answer or a wrong hash:** Setup says why, has changed nothing yet, and can try again with Back. An
  address that does not answer takes about 20 seconds.
- **Stop download** ends it. When the server went silent in the middle, that takes up to a minute.
- **An update** that finds the right DLL and licence shows no licence page and downloads nothing.

Setup, the service and their removal never load the DLL, only a tunnel does. That can remove or stop the network adapter
of another program that uses Wintun, so the app looks for such adapters before it connects, and asks.
`crates/gp-client-core/src/windows/adapters.rs` says which ones.

For a new version of Wintun: the four values at the top of `gp-client.iss`, `wintun-LICENSE.txt`, the texts in every
`.isl` file, the README, `check-installed.ps1`, the version of its driver in `adapters.rs`, and the hash that
`gpservice` compares before it loads the DLL.

### The language of Setup

Setup takes the language of Windows, and asks for one when it does not have it. It has the languages of the app that Inno
Setup has texts for. `[Languages]` in `gp-client.iss` names for each the file of Inno Setup and the one with our own
texts, such as `de.isl`. `/LANG=de` chooses one from the command line.

### What Setup does, in this order

1. It refuses to go over a newer version. A release candidate is older than its release, so `X.Y.Z` goes over
   `X.Y.Z-rc.N`, and not the other way.
2. It gets Wintun, before anything changes.
3. An update stops the service, which ends a VPN, and waits until its program can be replaced. When the update ends
   here, the old service starts again. Then Windows closes the app, which ends a VPN too. A service that is newer than
   the one of this installer and runs is not stopped, and keeps its program: the app had updated it. Its own
   `--version` says how new it is, and the page before the installation names it. The same version is put back, and so
   is a service that the service manager of Windows does not call running, such as one that hangs while it starts:
   Setup is the repair for it.
4. It copies the files, and Cancel is off from here on. When a file cannot be replaced, Setup asks whether to try again,
   and a silent one stops. It then takes back the files that it added, but not those that it replaced, so an update that
   stops here leaves a mix of two versions. Setup starts the service that is there and says that it has to run again.
5. It runs `gpservice install`, unless a newer service still runs. The exit code decides, so an installation with a
   service that does not work is not called a good one.
6. It starts the app as the user, never elevated. Setup asks Windows whether a program that it starts as that user would
   be elevated, which is so when Setup itself was started elevated. Explorer starts the app then.

| Exit code | |
|---|---|
| 0 | installed |
| 1 | not started, such as for an older version over a newer one |
| 2 | canceled before a file changed |
| 4, 5 | stopped while it copied: a new installation is taken back, and an update has to run again |
| 7 | stopped before a file changed: Wintun, its licence, another folder than the fixed one, a service that does not stop, or canceled on the page that asks to close GP Client |
| 10 | installed, but the service does not work |

What Setup expects of the service, whose name is `io.github.techneut92.GPService`:

- `gpservice install` makes or updates the service with its folder below `%ProgramData%`, starts it, and ends with 0 only
  when it runs. A reason goes to its output, which the log of Setup takes over.
- `gpservice uninstall` stops the service, cleans up what a connection left, and removes the service and that folder. It
  ends with 0 also when there is no service. With another code the removal asks whether to go on, and a silent one stops.
- `gpservice update` can leave `gpservice.exe.new`, `.old` and `.lock` beside its program when the power goes. The
  removal takes them.
- The process of the service ends within 20 seconds after `net stop` and after `gpservice uninstall`. Until then Windows
  keeps its files: an update stops then, and a removal leaves them behind.

### How the app updates itself and the service

The app looks on GitHub for a newer release of itself and of the service. A release counts when it has `SHA256SUMS` and
its file for Windows, and until one has them the app says that it has the newest:

| | File | Started |
|---|---|---|
| GP Client | `gp-client-<version>-x64-setup.exe` | without arguments; it asks for the rights of an administrator by itself |
| The service | `gpservice-<version>-x64.exe`, its program | hidden and as an administrator, with `update` |

"Update all" reads `SHA256SUMS` first and stops when the file is not in it. Then it downloads the file, compares the
hash, puts it in `%LOCALAPPDATA%\io.github.techneut92.GPClient\updates`, and runs it. The app holds the file open, so no
other user can change it between the check and the question for the rights of an administrator. A program that already
runs as the same user can, also in what Setup unpacks. `scripts/release-assets-check.sh` stops a release of the app
without the installer or without its line in `SHA256SUMS`.

When both are newer the service goes first, and Windows asks for the rights of an administrator twice.

`gpservice update` puts itself in the place of the installed program, starts the service, and ends with:

| Exit code | |
|---|---|
| 0 | the new service runs |
| 1 | not updated, and the service that was there runs again or was never touched |
| 2 | the options are wrong |
| 3 | not updated, and no service runs now: the app says to run the installer again |

This ends every VPN of the service, also that of another user of the computer, which the service does not show to this
one. So the app always takes a second click before it starts. When a connection begins after that, while the file still
downloads, the app does not run the file and says why. It waits for the exit code, and then connects to the new service
by itself. Without a service, or with one that is too old or too new for the app, the first screen leads to the
installer or to an update of the app.

The app writes both files without a mark of the web, so SmartScreen does not look at an update.

The hash says that the download is whole and the one that the release lists. It does not say who made the release: that
takes a certificate to sign with, which this project does not have.

### Testing it

`build.ps1 -Test <folder> -Programs <folder>` makes the form for tests, from any builds of the three programs. It needs no
rights, has another name and id, installs only below the temporary folder, makes no shortcut and no service, and leaves
nothing after its removal. `test/service.cmd` stands for the service: it writes down what it was asked in `service.log`
beside that folder, and fails when a file `fail-install` or `fail-uninstall` lies there. A newer `gpservice.exe` in that
folder stays, and with a file `fail-running`, for a service that does not run, it is replaced. `/WintunUrl=` gives
another address for the download.

The release workflow installs, updates, restarts and removes the service of the installer on its runner, without Setup and
without Wintun. A failure there stops a release.

The real installer is for a computer that may get a service and a driver. After it,
`packaging/windows/check-installed.ps1 -Version <version> -ServiceVersion <version>` looks whether all is as it should be,
also after an update of the service from the app. It only reads. Run it as a normal user and as an administrator.

## COPR

`.github/workflows/copr.yaml` builds the source RPM with
`packaging/rpm/srpm.sh`, rebuilds it with the distribution's Rust in
`fedora:44`, `fedora:45` and `fedora:rawhide`, installs and smoke-tests it,
and on a tag submits it to COPR. Without the `COPR_CONFIG` secret (the token
block of `~/.config/copr`) the submission is a dry run.

A tag reaches COPR only after the release gates. release.yaml calls
copr.yaml once it has published a release tag. A release candidate goes to
COPR only when copr.yaml is started by hand on its tag, and every COPR user
then upgrades to it, as `X.Y.Z~rc.N` sorts above the previous release. On a
tag, copr.yaml first runs `check-version.sh` with the tag and checks that the
tag's GitHub release exists, which release.yaml publishes only when every
gate passed, and `srpm.sh` refuses a tag that is not the spec's version.

```bash
packaging/rpm/srpm.sh                # the committed HEAD as X.Y.Z
packaging/rpm/srpm.sh vX.Y.Z-rc.N    # the same as X.Y.Z~rc.N
```

The spec builds with the distribution's own Rust
(`BuildRequires: rust >= 1.100`), so the chroots must ship at least that. Those
of the COPR project do: Fedora 43, 44, 45 and rawhide, and EPEL 10. The workflow
rebuilds and installs it on Fedora 44, 45 and rawhide only.
COPR build roots have network access, so cargo fetches the crates during the
build.

## Arch Linux

`packaging/arch/PKGBUILD` builds the checkout it sits in with Arch's Rust.
`options=('!lto')`: makepkg's LTO drops the assembly objects of `ring`, and the
link fails with undefined `ring_core_*` symbols. The helper stays in
`/usr/libexec/gp-client/`, the one path the app looks in, although Arch
prefers `/usr/lib`; namcap may mention it.

## Alpine Linux

`packaging/alpine/APKBUILD` needs Alpine 3.25, the first release with Rust
1.100. The job is allowed to fail: GPUI on musl is not covered by the other
tests, so the package is attached only when the musl build also passes the
capture tests. The build runs through `docker run` on both architectures,
because JavaScript actions cannot run in a musl container on arm64.

## Debian and Ubuntu sources

Debian 13 and Ubuntu 24.04 ship Rust older than 1.100, so there is no source
package for them; the deb asset is built with stable Rust in CI and installs
on Debian 13 and Ubuntu 24.04 or newer.
