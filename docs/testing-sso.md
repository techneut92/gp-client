# Sign-in checks on real systems

The sign-in window (`gp-client-sso`) is tested automatically in
`crates/gp-client-sso/tests/flows.rs`, against local test servers under a
headless weston and Xvfb, and on Windows with WebView2 in a window left of the
screens. The checks below need a real identity provider, a real graphics driver
or a real upgrade, so they run by hand before a release. Record each result in
the release pull request: the date, the GP Client version and package (Flatpak,
rpm, deb, Arch), the distribution, the desktop, the GPU and driver, and what
happened.

## Before you start

- Only one GP Client runs at a time. 1.x and 2.0 share the app id, the
  single-instance socket and the settings, so quit the other one first (tray
  menu, Quit) and check that it is gone: `flatpak ps` lists no
  `io.github.techneut92.GPClient`, and `pgrep -x gp-client` prints nothing.
- The backend is 1.7.0 or newer; otherwise GP Client stops at the backend
  screen.
- The settings are in `~/.config/gp-client/config.json` for a native install
  and in `~/.var/app/io.github.techneut92.GPClient/config/gp-client/config.json`
  for the Flatpak. Change them only while GP Client is not running.
- Settings, About, Copy diagnostics reports the sign-in graphics mode and the
  GTK and WebKitGTK versions; paste it into the record.

## 1. Okta FastPass hand-off

On a system with Okta Verify installed, use an identity whose identity
provider is Okta with FastPass enabled.

1. Connect, and in the sign-in window choose to sign in with Okta FastPass.
2. Expected: Okta Verify opens (in the Flatpak through the desktop's "open
   with" portal, which may ask once which app to use), the sign-in window stays
   open, and once Okta Verify has confirmed, the sign-in completes and the
   tunnel comes up.
3. Not expected: the sign-in window closes or shows an error when the
   `com-okta-authenticator:` link is followed.

## 2. Wayland Error 71 recovery

On the NVIDIA and COSMIC workstation, in a Wayland session.

1. Quit GP Client and set `"sso_graphics": "default"` in `config.json` (or
   remove the key).
2. Connect with a single sign-on identity that shows the sign-in window.
3. Expected, when the first window fails with `Error 71 (Protocol error)
   dispatching to Wayland display`: GP Client opens the sign-in window once
   more by itself, with DMA-BUF rendering off, and the sign-in completes. After
   that sign-in, `config.json` holds `"sso_graphics": "dmabufOff"` and later
   sign-ins open the working window at once.
4. When the first window works, the driver does not show the problem: record
   that with the driver version.

## 3. GBM recovery

On the same workstation, when WebKit cannot create its GBM buffers (the window
stays blank).

1. Reset `sso_graphics` as in check 2 and connect.
2. Expected: GP Client closes the blank window itself and opens it once more
   with shared-memory rendering; the sign-in completes and `config.json` holds
   `"sso_graphics": "forceShm"`.
3. Also expected: when you close the blank window yourself before GP Client
   does, the same retry follows. A window closed without that failure ends the
   sign-in as cancelled.

## 4. Flatpak CA fallback

With the Flatpak, and an identity provider whose certificate is signed by a
corporate CA that the host trusts (it is in the host's CA bundle under
`/etc`) but the GNOME runtime does not.

1. Leave "Ignore TLS errors" off on the identity and connect.
2. Expected: the sign-in page loads after one short reload, without a
   certificate status row, and the sign-in completes.
3. Not expected: a status row that says the certificate is untrusted. If it
   shows, record which CA bundle on the host holds the CA.

## 5. Silent sign-in right after upgrading from 1.6.1

For the Flatpak and for one native package.

1. In GP Client 1.6.1, connect with a single sign-on identity through the
   sign-in window and let the identity provider keep you signed in (its "stay
   signed in" or "remember me" choice). Disconnect and quit 1.6.1.
2. Upgrade to 2.0 in place: the Flatpak bundle over the Flatpak, the package
   over the package.
3. Start 2.0, unlock with the same master PIN and connect with that identity.
4. Expected: every identity and setting is there, and the tunnel comes up
   without a sign-in window, because the identity provider session from 1.6.1
   is reused. A window that asks only for a second factor the identity
   provider always asks for is fine; a full sign-in is not.
5. An identity with "Ignore TLS errors" on keeps no website data in 2.0, so it
   always shows the sign-in; leave such identities out of this check.

## 6. Certificate file through the document portal (Flatpak)

1. In the Flatpak, create an identity with the certificate file method and
   pick a PEM or PKCS#12 file through the file dialog from a folder the
   sandbox cannot see, such as `~/Documents`.
2. Save, quit GP Client from the tray and start it again.
3. Expected: Detect reads the file and connect sends it to the backend, or
   GP Client says plainly that the file cannot be read. Not expected: a
   connect that fails later in the backend with an unreadable file.

## 7. Sign-in helper cases in the Flatpak sandbox

The release workflow runs cases 1, 8, 10, 12 and 16 of the helper tests
against the installed Flatpak, in its sandbox and in a sub-sandbox of it, where
WebKit starts its web process. To run them on a workstation, install the
Flatpak system-wide (each test has a home of its own), unset `WAYLAND_DISPLAY`
and `DISPLAY` so nothing reaches your desktop, and run the commands below.
They name the system installation with `--system`, because `flatpak run`
otherwise prefers a user installation of the same app, such as a GP Client
1.6.1 bundle. The helper is not on the sandbox's `PATH`, so they start it by
its full path.

```bash
export TMPDIR="$HOME/.cache/gp-flows" && mkdir -p "$TMPDIR"
app=io.github.techneut92.GPClient
helper=/app/libexec/gp-client/gp-client-sso

GP_CLIENT_SSO_COMMAND="flatpak run --system --filesystem=$TMPDIR --command=$helper $app" \
  cargo test -p gp-client-sso --test flows --locked -- --test-threads=1 flatpak::

GP_CLIENT_SSO_COMMAND="flatpak run --system --filesystem=$TMPDIR --command=flatpak-spawn $app \
  --sandbox --sandbox-flag=share-display --sandbox-flag=share-gpu --sandbox-flag=allow-dbus \
  --sandbox-expose-path=$TMPDIR --clear-env @env --env=GTK_A11Y=none $helper" \
  cargo test -p gp-client-sso --test flows --locked -- --test-threads=1 flatpak::
```

`@env` stands for the test desktop's display, bus and directories, so the
sub-sandbox runs on the test desktop and never on yours.
