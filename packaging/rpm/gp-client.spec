# The release profile strips the binaries, so there is no debuginfo to package.
%global debug_package %{nil}

Name:           gp-client
# packaging/rpm/srpm.sh sets prerelease for an rc tag: 2.0.0~rc.1 sorts before 2.0.0, and its programs say 2.0.0-rc.1.
Version:        2.3.0%{?prerelease:~%{prerelease}}
Release:        1%{?dist}
Summary:        GlobalProtect-compatible VPN client

# The app embeds the Adwaita Sans and Mono fonts, which are under the OFL.
License:        GPL-3.0-or-later AND OFL-1.1
URL:            https://github.com/techneut92/gp-client
Source0:        %{name}-%{version}.tar.gz

# cargo fetches the crates during the build; COPR build roots have network access, plain mock has not.
BuildRequires:  cargo
BuildRequires:  rust >= 1.100
BuildRequires:  gcc
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(freetype2)
BuildRequires:  pkgconfig(gtk4)
BuildRequires:  pkgconfig(webkitgtk-6.0)
BuildRequires:  pkgconfig(xcb)
BuildRequires:  pkgconfig(xkbcommon)
BuildRequires:  pkgconfig(xkbcommon-x11)
BuildRequires:  desktop-file-utils
BuildRequires:  appstream

# Loaded at run time, so the automatic library dependencies miss them: Vulkan or EGL, Wayland, and the
# smart-card stack.
Requires:       vulkan-loader
Requires:       mesa-libEGL
Requires:       libwayland-client
Requires:       opensc
Requires:       pcsc-lite
Recommends:     mesa-vulkan-drivers
Recommends:     xdg-utils

%description
A graphical client for GlobalProtect VPN: smart card and PKCS#11, SAML single
sign-on, certificate file and password sign-in, identities in an encrypted
vault, and a tray icon. Sign-in pages open in a separate helper process. The
privileged backend gpservice (globalprotect-openconnect-dw 1.7.0 or newer)
is installed separately; the app installs or updates it on request.

%prep
%autosetup -n %{name}-%{version}

%build
# The workspace's release profile sets optimisation and stripping. Fedora's Rust flags would add full
# debuginfo and one codegen unit per crate, which only make the build slower and bigger.
unset RUSTFLAGS
export GP_PRERELEASE=%{?prerelease}
cargo build --release --locked -p gp-client -p gp-client-sso

%install
install -Dm755 target/release/gp-client %{buildroot}%{_bindir}/gp-client
install -Dm755 target/release/gp-client-sso %{buildroot}%{_libexecdir}/gp-client/gp-client-sso
install -Dm644 packaging/linux/io.github.techneut92.GPClient.desktop \
  %{buildroot}%{_datadir}/applications/io.github.techneut92.GPClient.desktop
install -Dm644 packaging/linux/io.github.techneut92.GPClient.metainfo.xml \
  %{buildroot}%{_metainfodir}/io.github.techneut92.GPClient.metainfo.xml
install -Dm644 assets/icons/io.github.techneut92.GPClient.svg \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.techneut92.GPClient.svg
for size in 32 128 256; do
  install -Dm644 assets/icons/${size}x${size}/io.github.techneut92.GPClient.png \
    %{buildroot}%{_datadir}/icons/hicolor/${size}x${size}/apps/io.github.techneut92.GPClient.png
done

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.techneut92.GPClient.desktop
appstreamcli validate --no-net %{buildroot}%{_metainfodir}/io.github.techneut92.GPClient.metainfo.xml
test "$(%{buildroot}%{_bindir}/gp-client --version)" = "gp-client $(echo '%{version}' | tr '~' '-')"

%files
%license LICENSE assets/fonts/OFL.txt
%doc README.md CHANGELOG.md
%{_bindir}/gp-client
%dir %{_libexecdir}/gp-client
%{_libexecdir}/gp-client/gp-client-sso
%{_datadir}/applications/io.github.techneut92.GPClient.desktop
%{_metainfodir}/io.github.techneut92.GPClient.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.techneut92.GPClient.svg
%{_datadir}/icons/hicolor/32x32/apps/io.github.techneut92.GPClient.png
%{_datadir}/icons/hicolor/128x128/apps/io.github.techneut92.GPClient.png
%{_datadir}/icons/hicolor/256x256/apps/io.github.techneut92.GPClient.png

%changelog
* Wed Dec 30 2026 Dylan Westra <dylanwestra@gmail.com> - 2.3.0-1
- The size of the interface can be chosen, from 80 to 200 %.
- Looks for a new version every half hour.
- zbus 5.19.2, for RUSTSEC-2026-0724.

* Mon Dec 28 2026 Dylan Westra <dylanwestra@gmail.com> - 2.2.1-1
- On Windows the About tab installs a newer backend too.
- zbus 6.9.0, for RUSTSEC-2026-0724.

* Sat Dec 26 2026 Dylan Westra <dylanwestra@gmail.com> - 2.2.0-1
- A smaller and more readable design.
- Twelve more languages: Danish, Finnish, German, Irish, Norwegian Bokmal and
  Nynorsk, Portuguese, Scots, Scottish Gaelic, Spanish, Swedish and Welsh.
- The choice of a tunnel engine is gone: the backend decides which one runs.
- The switch "Remember sign-in" is gone: a new connection signs in by itself
  while the single sign-on session lasts.
- A PIN that the smart card refused is not given to it again.
- The tray icon comes after an error of the panel too, and the window no longer
  jumps on COSMIC when a drag starts.
- Newer versions of the crates. Rust 1.100 is still enough.

* Thu Dec 24 2026 Dylan Westra <dylanwestra@gmail.com> - 2.1.0-1
- With backend 1.8.0 each identity can choose the tunnel engine and its rekey
  policy, and can connect through an HTTP or SOCKS5 proxy.
- The openconnect engine is deprecated: a notice advises the native one.
- Notifications show text from a server literally.

* Mon Dec 21 2026 Dylan Westra <dylanwestra@gmail.com> - 2.0.1-1
- Connecting again no longer asks for the full sign-in: the identity
  provider's session cookies last until the app quits, as in 1.6.1.
- A sign-in window that crashes opens once more by itself, and the log says why.

* Fri Dec 11 2026 Dylan Westra <dylanwestra@gmail.com> - 2.0.0-1
- GP Client 2.0: rebuilt in Rust on GPUI with the look of 1.6.1, and the
  sign-in window in a separate helper, /usr/libexec/gp-client/gp-client-sso.
  Requires backend 1.7.0, which the app installs or updates on request.

* Thu Oct 01 2026 Dylan Westra <dylanwestra@gmail.com> - 1.6.1-1
- The window no longer glitches on WebKitGTK 2.54: the DMA-BUF renderer is only
  switched off below 2.54, decided at startup from the loaded WebKitGTK version.

* Sun Aug 09 2026 Dylan Westra <dylanwestra@gmail.com> - 1.6.0-1
- Flatpak sign-in no longer fails with "Unacceptable TLS certificate" when the
  host runs a newer p11-kit (e.g. Fedora 44): the SSO webview falls back to the
  runtime/host CA bundle when the sandbox trust bridge is broken (GH #23).
- A smart card removed mid-session is now reported by the backend
  ("Smart card not found - re-insert your card and reconnect") instead of
  guessed by the GUI (GPS-2; requires backend 1.6.0, wire-protocol v5).
- The window no longer stays pinned above everything after being revealed from
  the tray.

* Mon Jul 20 2026 Dylan Westra <dylanwestra@gmail.com> - 1.5.2-1
- Hotfix: "Update all" crashed with a ReferenceError before updating anything
  (build-toolchain miscompilation of a helper). Flatpak bundles no longer
  report a stale version in software centers.

* Mon Jul 20 2026 Dylan Westra <dylanwestra@gmail.com> - 1.5.1-1
- New identities default to portal mode (existing identities keep their saved
  mode). Portal mode verified end-to-end against a live portal with a PKCS#11
  smart card; smart-card portal connects need backend 1.5.1.

* Tue Jul 14 2026 Dylan Westra <dylanwestra@gmail.com> - 1.5.0-1
- New independent GP Client GUI (Svelte + Tauri): connect, identity manager,
  settings and About; smart-card, SAML (embedded or system browser) and password
  sign-in over the gpservice backend.
