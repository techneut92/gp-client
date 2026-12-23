# gp-mock-service

A scripted gpservice for tests and development. It owns `io.github.techneut92.GPService` on a session bus and serves, on `/io/github/techneut92/GPService`:

- `io.github.techneut92.GPService2` (protocol 6), with the gp-protocol root types;
- `io.github.techneut92.GPService1` (protocol 5), byte-compatible with the 1.6.x backend: the same members, signatures, JSON shapes and error names, with `gp_protocol::v5` types.

What it does comes from a scenario file. Every request is decoded with its gp-protocol type, so a request the real backend would refuse fails the test, and every call and every signal is recorded.

On Windows it serves protocol 6 only, on a named pipe with the messages of `gp_protocol::pipe`; see "On a named pipe" below.

The crate also builds `gp-fake-sso`, a stand-in for the sign-in helper `gp-client-sso` that follows a script.

## Running it

```sh
scripts/cargo-serial build -p gp-mock-service
target/debug/gp-mock-service [--var NAME=VALUE]... crates/gp-mock-service/scenarios/connected.jsonl
```

It serves on the bus in `DBUS_SESSION_BUS_ADDRESS` and prints every record as one JSON line on stdout; the first is `ready`. The records reach stdout from a thread of their own, so a reader that stops reading holds up neither a call nor the scenario: the records wait in memory, and the exit waits until stdout has taken them or is closed. It runs until it is stopped, also after the last step, or until it loses the bus, so it does not outlive a `dbus-run-session`. It loses the bus when the bus goes away, or when a `restart` line cannot claim the name again. Exit status 2 means the scenario did not load (the message names the line), 1 that it could not serve on the bus or lost it before the last step, 0 that it lost the bus after the last step.

The mock never takes the name from another owner, and no other connection can take it from a running mock: while the name is owned, a second mock fails to start with `NameTaken`.

From Rust, `Mock::start(scenario, Bus::Session | Bus::Address(..), sink)` does the same inside a tokio runtime. `Mock::records()` returns the records so far and `Mock::wait_for(timeout, predicate)` waits for one. The `sink` gets every record in order on a thread of its own, so it may block. `Mock::stop().await` ends the scenario and returns once the bus name is free, so the next `Mock::start` on the same bus can claim it, and the sink has had every record. Dropping the `Mock` leaves the bus too, but in the background: use `stop` before starting another mock. `Mock::closed().await` returns when the service has lost the bus for good, as above; a successful `restart` and `stop` do not count.

`Blackhole::bind().await` gives a loopback address that never answers, for the gateway whose ping times out in scenario 7: a listener with a backlog of 0 whose one queue slot holds a connection nobody accepts, so Linux drops every further SYN and a connect hangs, whatever the network. Windows refuses the connect after about 2 s.

## On a named pipe

Windows has no session bus. There `gp-mock-service --pipe NAME [--var NAME=VALUE]... SCENARIO.jsonl` and `Bus::Pipe(name)` serve the scenario on `\\.\pipe\NAME`. It runs as a normal user, and a name with a random part keeps tests that run side by side apart. The pipe has the access list Windows gives by default, so other users cannot send to it. What differs from the bus:

- `ProtocolRange` is `[6, 6]` by default, and a scenario that does not serve `GPService2` fails to start.
- Each connection begins with a `Hello`, which is recorded as a call `GPService2.Hello` with `range`. The answer carries the properties `ProtocolRange`, `Version` and `Features` of that moment, so a client sees a later change of them only after a `restart`. Anything else first is a violation and ends the connection; ranges that share no version end it after the answer.
- A caller is a connection: `sender` is `client:<n>.<m>`, the `m`th connection since the `n`th start. The controller is lost when its connection ends.
- `uniqueName` in `ready` is the name of the pipe.
- An error that has no code on the pipe is answered as `Internal`.
- `restart` ends every connection at once, with whatever was not sent yet.
- A call that still waits for its reply when the mock stops gets no answer. On the bus it can still get an error, before the connection closes.
- A name that is served by another process fails to start after 2 s, with `PermissionDenied`.

The fake helper has no SIGTERM to ignore there, and cannot see that its parent is gone: a helper that ignores EOF ends 30 s after it.

## Scenario format

A scenario is a JSONL file. Blank lines and lines that start with `//` are skipped. Every other line is a JSON object with exactly one of the keys below; any other key is an error. Steps run strictly in order.

| Line | Meaning |
|---|---|
| `{"serve": ["GPService1", "GPService2"]}` | The interfaces to serve. Default: both. At most once, before the first step. |
| `{"vars": {"NAME": "value"}}` | Defaults for `${NAME}` templates. At most once, before the first step. `--var` and the `vars` argument of `Scenario::load` override them; overriding a name this line does not declare is a load error. |
| `{"property": "ProtocolRange", "value": [5, 6]}` | Sets a `GPService2` value. Properties: `ProtocolRange` (`[min, max]`, default `[5, 6]`, on Windows `[6, 6]`), `Version` (string, default `"1.7.0 (mock)"`), `Features` (list of `gp_protocol::features` names; by default, and with `null`, the property is missing, as on a backend from before it), `Statistics` (a `TunnelStatistics`, default all zero) and `VpncScripts` (list of paths, default empty). The lines before the first other step apply before the name is claimed. |
| `{"expect": "GPService2.ConnectAuth", "args": {..}, "timeoutMs": 5000}` | Waits for the next scripted call, which must be this member with arguments that match `args`. `timeoutMs` is optional: without it the step waits for ever. |
| `{"reply": {"ok": value}, "afterMs": 0}` | The answer to the `expect` line right above it, sent after `afterMs`. |
| `{"reply": {"error": "StalePrompt", "message": ".."}}` | An error answer. |
| `{"emit": <ServiceState>, "afterMs": 50}` | Waits `afterMs` (default 0), sets the state and sends it as signals. |
| `{"restart": 1000, "afterMs": 0}` | Waits `afterMs`, leaves the bus, stays away for the given milliseconds, and claims the name again under a new unique name with the state `{"attempt": 0, "state": {"kind": "disconnected", "reason": {"kind": "idle"}}}` and no controller. Properties and clock variables are kept. Calls that reached the service before it left get no answer, as from a backend that went away, and are not violations. If it cannot claim the name again, it records a violation and ends without `finished`, as a mock that lost the bus. |

### Members

`expect` names a member as `GPService1.<Member>` or `GPService2.<Member>`, with these argument names for `args`:

| Member | `args` keys | `ok` reply |
|---|---|---|
| `GPService2.Probe` | `request` (`ProbeRequest`) | a `ProbeReply`, required |
| `GPService2.ConnectAuth` | `request` (`ConnectAuthRequest`) | the attempt id, required |
| `GPService2.Disconnect`, `GPService2.ExtendSession` | none | `null` |
| `GPService2.Answer` | `promptId`, `answer` (`PromptAnswer`) | `null` |
| `GPService2.TakeIssuedSignIn` | `attempt` | a `SavedSignIn` or `null`, required |
| `GPService2.PromptDetails` | `promptId` | an `AuthPrompt`, required |
| `GPService1.Connect`, `GPService1.Probe`, `GPService1.ConnectAuth` | `request` (the `v5` request types) | `null`; for `Probe` a `v5` `ProbeReply`, required |
| `GPService1.SubmitMfa` | `code` | `null` |
| `GPService1.SelectGateway` | `gateway` | `null` |
| `GPService1.Disconnect`, `GPService1.ResendMfa` | none | `null` |
| `ControllerLost` | none | takes no `reply` line |

A member that returns nothing may leave out its `reply` line; it then answers `{"ok": null}` at once. Every `ok` value is checked against the member's gp-protocol type, and every error `failure` against `Failure`, after its templates are resolved: when the scenario loads, where a load error names the `reply` line, and again when the reply is sent.

`ControllerLost` is not a call: it waits until the controller leaves the bus. The controller is the sender of the last `GPService2.ConnectAuth`, `GPService1.ConnectAuth` or `GPService1.Connect` that was answered `ok`; a sender that left the bus before that answer was sent is lost as soon as it is sent. If the controller leaves while another step waits, a later `expect` of `ControllerLost` is met at once.

These members are never scripted; the mock answers them from its state and properties, and records each call: `GPService2.State` (the last emitted state), `GPService2.Statistics` (the `Statistics` value while `connected` or `reconnecting`, else `null`), `GPService2.VpncScripts`, the properties `ProtocolRange`, `Version` and `Features`, and `GPService1.Status` (the protocol 5 projection of the last emitted state).

### Matching

`args` matches the arguments as decoded and encoded again with their gp-protocol types, so field names are the wire names (camelCase, but mostly snake_case inside the `args` of a protocol 5 connect request, as 1.6.x sends them) and secrets appear as sent. An object matches when every key it names matches; an array matches element by element and must have the same length; anything else must be equal. `{}` or no `args` matches any arguments.

Each pattern is checked against its argument type when the scenario loads, after its templates are resolved. It must fit the type: every key must exist in the variant it names and every value must have the type's form, so a misspelt key, a number sent as a string or an enum value in the wrong case is a load error. It must also survive encoding: a value the type writes differently, such as base64 without padding or a protocol 5 `[]` the type leaves out, can never match and is refused too.

A call that does not match is answered with `org.freedesktop.DBus.Error.Failed` and recorded as a violation, and the step keeps waiting. A request whose JSON does not decode is answered as the real backend does (`GPService2.Error.InvalidRequest`, or `org.freedesktop.DBus.Error.InvalidArgs` with `invalid ConnectRequest: ..` on protocol 5) and recorded as a violation. A timeout records a violation and ends the scenario. After the last step every scripted call is a violation.

### Errors

`error` is a short or a full D-Bus error name. On `GPService2` a short name is one of `NotAuthorized`, `Busy`, `NotController`, `StalePrompt`, `InvalidRequest`, `Rejected`, `NotConnected` and `NotAllowed`, and becomes `io.github.techneut92.GPService2.Error.<Name>`. On `GPService1` a short name becomes `org.freedesktop.DBus.Error.<Name>`, as the 1.6.x backend answers (`AccessDenied`, `InvalidArgs`, `Failed`). The message is `message`, or with `failure` a `Failure` as JSON, which is what the backend sends with `Rejected`:

```json
{"reply": {"error": "Rejected", "failure": {"kind": {"code": "requestRejected", "field": "vpncScript"}, "detail": "not allowlisted"}}}
```

### Emitting

`emit` takes a whole `ServiceState`; `null` options may be left out.

`emit` states, `ok` values, `failure` objects and the `Statistics` property are decoded with their gp-protocol types, and a key the type does not have is an error, such as a `server` inside a failure's `kind` instead of next to it. A `null` or `[]` the type leaves out when it encodes is fine. It is sent as `GPService2.StateChanged` when `GPService2` is served, and its protocol 5 projection (design 3.9) as `GPService1.VpnStateChanged` when `GPService1` is served and the projection differs from the last one sent, as backend 1.7.0 does.

### Templates

Strings in `args`, `reply` (an error's `message` and `failure` too) and `emit` may hold templates, resolved when the step runs:

- `${now}` and `${nowMs}`: Unix seconds and milliseconds, with an optional offset such as `${now+605}` or `${nowMs-5000}`. A string that is only a clock template becomes a number.
- `${NAME}`: the value of a variable, spliced into the text.
- Clock variables: a variable whose value is a clock template, such as `{"vars": {"UP": "${nowMs}", "EXPIRES": "${now+28800}"}}`, takes its value the first time a step uses it and keeps it for the rest of the run, also across a `restart`. `${UP}`, `${UP+N}` and `${UP-N}` then work as clock templates. Use them for a value the backend computes once and sends again, such as `establishedAt` through `reconnecting`, `givesUpAt` across retries, or `expiresAt` until an extension changes it.

## Records

Each record is a JSON object with `atMs`, the milliseconds since the mock started, and `kind`:

| `kind` | Fields |
|---|---|
| `ready` | `uniqueName`: the service owns the bus name |
| `call` | `member`, `sender`, `args`: every call, scripted or not, with its decoded arguments |
| `signal` | `member` (`GPService2.StateChanged` or `GPService1.VpnStateChanged`) and `body` as sent |
| `controllerLost` | `name`: the controller's unique name |
| `stopped` | the service left the bus for a `restart` |
| `violation` | `message`: what the client did that the scenario does not allow |
| `finished` | the scenario has no steps left |

## gp-fake-sso

`gp-fake-sso` reads one request line from stdin, decodes it as the `gp_sso::contract::SsoRequest` of contract version 1, and records the launch. A request that fails the contract ends as it does in the real helper: a `failed` result with the failure `internal`, exit 3. Otherwise it runs the script named by `GP_FAKE_SSO_SCRIPT`. As in the real helper, EOF on stdin ends it at once with exit 1 and no result. During `sleepMs` and `hang` it also exits 1 once its parent is gone, so a helper that ignores EOF never outlives the test that started it.

The script is a JSONL file (with the same blank and `//` lines) of one JSON array per launch: launch 1 runs the first line, launch 2 the second, and later launches the last line again. Each element is an object with one key:

| Step | Meaning |
|---|---|
| `{"result": <SsoResult>}` | Prints the result line and exits with its exit code. Ends the launch. |
| `{"stdout": <any JSON>}` | Prints a line, for endings the contract rejects. |
| `{"stderr": "text"}` | Prints a line on stderr. |
| `{"sleepMs": 100}` | Waits. |
| `{"ignore": "eof"}` / `{"ignore": "sigterm"}` | From now on stdin EOF, or SIGTERM, no longer ends the helper. |
| `{"exit": 1}` | Exits with this code. Ends the launch. |
| `{"hang": true}` | Waits until something ends the helper. Ends the launch. |

It numbers the launches by counting the `start` records in the file named by `GP_FAKE_SSO_RECORD`, so a script with more than one line needs that variable: without it, such a script ends the helper with exit 125 and a message on stderr. A script of one line runs without it.

With `GP_FAKE_SSO_RECORD` set to a file path, it appends one JSON line per event:

- `{"event": "start", "launch": 0, "pid": .., "pgid": .., "request": {..}, "requestError": null, "env": {..}}`: `request` is the line as sent, `requestError` why it fails the contract, `env` the `WEBKIT_*`, `LIBGL_*` and `GDK_BACKEND` variables it was started with;
- `{"event": "eof", "launch": 0}`: stdin reached EOF.

Scripts in `scenarios/sso`:

| Script | Launches |
|---|---|
| `sso/success.jsonl` | every launch signs in as `alice` with the cookie `cookie-ABCDEF` |
| `sso/wait-for-eof.jsonl` | every launch waits for stdin EOF |
| `sso/hang-ignoring-eof-and-sigterm.jsonl` | ignores EOF and SIGTERM, prints a line on stderr once both are ignored, and waits for the SIGKILL of its process group, or until its parent is gone |
| `sso/retry-then-success.jsonl` | launch 1 returns `retry{temporarilyUnavailable}`, later launches succeed |
| `sso/error-71-then-success.jsonl` | launch 1 prints the Wayland `Error 71 (Protocol error)` line and exits 1, later launches succeed |

## Scenarios

The numbers are the scenarios of design 7.4. Shared data: the portal `vpn.example.com`; the gateways `EU-West` (`gw1.example.com`), `US-East` (`gw2.example.com`) and `AP-South` (`gw3.example.com`); the user `alice`; the canaries `S3cr3t-PIN-4711` (PIN), `hunter2-pw` (password), `mfa-424242` (MFA response), `cookie-ABCDEF` and `cookie-PRELOGON` (cookies), `proxy-user-2718` and `proxy-pw-1618` (the login of a proxy), and `saml-request-SENTINEL` in every SAML request. A SAML request is never used for two launches (design 2.5), so no scenario serves the same one twice: `request.samlRequest` in the `gp-fake-sso` record of each launch shows which one it used.

| File | Scenario |
|---|---|
| `01-portal-saml-helper.jsonl` | 1. Portal SAML with the embedded helper (`sso/success.jsonl`). |
| `02-portal-saml-browser.jsonl` | 2. Portal SAML in the browser, POST binding; `USERNAME` and `PRELOGIN_COOKIE` are what the test's callback carries. |
| `03-password-portal.jsonl` | 3. Password portal. |
| `04-smart-card.jsonl` | 4. PKCS#11 certificate `CERT_URI` with its PIN; then `pinIncorrect` for `WRONG_PIN`, then `pinLocked`. |
| `05a-cert-file.jsonl` | 5. Certificate and key files; `CERT_B64` and `KEY_B64` are the expected bytes in base64 (defaults: `gp-mock-service test certificate\n` and `gp-mock-service test key\n`). |
| `05b-cert-file-unreadable.jsonl` | 5. An unreadable file ends before any call: no steps, so any scripted call is a violation. |
| `06-mfa.jsonl` | 6. Two MFA challenges, a stale answer refused with `StalePrompt`, then an empty response. |
| `07-gateway-select.jsonl` | 7. Gateway select, then a fixed connect for "Always use this gateway"; the test passes all three gateways: `GW1` and `GW2` are its TCP listeners, `GW3` the address of a `Blackhole`, which never answers, so its ping times out after 3 s on any network. The defaults are loopback ports nobody listens on. |
| `08-auto-gateway.jsonl` | 8. Automatic gateway: the first two are skipped (`tunnelFailed`, `rejected`). |
| `09a-auth-required-saml.jsonl` | 9. `AuthRequired` SAML: `PromptDetails`, a second helper launch, `Answer` with the credential. |
| `09b-auth-required-password.jsonl` | 9. `AuthRequired` password: the stored password once, then the card with `rejected`. |
| `09c-prompt-details-stale.jsonl` | 9. `PromptDetails` refused with `StalePrompt`; the next `AuthRequired` goes through. |
| `10-remember-sign-in.jsonl` | 10. Issued and taken, reused, reused through another gateway (`last_gateway` rewritten), refused with `savedSignInRejected`, then one interactive sign-in, launched with the new SAML request `saml-request-SENTINEL-2`. |
| `11a-cancel-preparing.jsonl` | 11. Cancel during a slow `Probe`, in the helper (`sso/wait-for-eof.jsonl`, launched with `saml-request-SENTINEL-2`, not the request of the dropped reply) and in the browser flow; nothing reaches the backend. |
| `11b-cancel-connect-auth-in-flight.jsonl` | 11. Cancel while `ConnectAuth` is in flight: `Disconnect` follows its reply. |
| `11c-cancel-backend-phases.jsonl` | 11. `Disconnect` in each backend step and phase: prelogin, portal config, gateway login while trying gateways, MFA, gateway select, gateway SAML (`sso/wait-for-eof.jsonl`), connecting, reconnecting, gateway login, the stored password in flight for a password `authRequired`, and the saved sign-in in use. Attempts 11 to 13 need remember sign-in on: a saved sign-in is issued, cancelled while in use, and used again by the next connect. |
| `12a-sso-retry.jsonl` | 12. Helper `retry`, a fresh `Probe`, then success (`sso/retry-then-success.jsonl`). The relaunch must carry the new SAML request `saml-request-SENTINEL-2`, not the first one. |
| `12b-render-recovery.jsonl` | 12. Render recovery after the Error 71 line (`sso/error-71-then-success.jsonl`). The relaunch must carry the new SAML request `saml-request-SENTINEL-2`, not the first one. |
| `13-reconnect-then-dropped.jsonl` | 13. `reconnecting` with retry 1 to 3, then `dropped`. |
| `14-session-ended.jsonl` | 14. `sessionEnded` with a message. |
| `15-session-extension.jsonl` | 15. Session warning, `ExtendSession` extended, then failed; a second connect with `autoExtendSession`, which the backend extends itself when the warning falls due. `expiresAt` is whole seconds, so `inProgress` comes at the warning time or up to a second after it, never before: the warning time passes with `extension: none`, and the core must neither show the expiring notification nor call `ExtendSession`. |
| `16-backend-restart.jsonl` | 16. The backend leaves mid-attempt and comes back idle under a new unique name; the next connect works. |
| `17-controller-lost.jsonl` | 17. The GUI process is killed while connected: `ControllerLost`, then `controllerLost`. |
| `18-external-disconnect.jsonl` | 18. `externalRequest` disconnect. |
| `19-no-canary-in-signals.jsonl` | 19. Every secret field carries a canary; no signal body may contain one. |
| `20a-gate-range-5-5.jsonl` | 20. `ProtocolRange` `(5, 5)`. |
| `20b-gate-range-7-7.jsonl` | 20. `ProtocolRange` `(7, 7)`. |
| `20c-gate-v5-only.jsonl` | 20. `GPService1` only. The fourth case, a name that is not activatable, needs no mock: the test runs without one. |
| `21-hip.jsonl` | 21. `tunnel.hip` on, then off. |
| `22-gateway-ip-family.jsonl` | 22. `tunnel.gatewayIp` `auto`, `ipv4`, `ipv6`. |
| `23-statistics.jsonl` | 23. `Statistics` values while `connected`; `reconnecting` 5 s after `connected`, `connected` 2 s later, then `Disconnect`. |
| `connected.jsonl` | Development and captures: `connected` from the start; `GPService2.Disconnect` ends it. |
| `tunnel-engine.jsonl` | A backend with the feature `tunnelEngine`: `tunnel.engine` and `tunnel.rekey` in four connects, the engine that runs, the advice to choose another one (`advisedEngine`), a skipped gateway and then a failure the native engine cannot serve (`unsupported`). |
| `proxy.jsonl` | A backend with the feature `proxy`: `target.proxy` in the probe and the connect, for an HTTP proxy with a login, a SOCKS5 proxy without one, and an identity without a proxy. `GW1` is a listener of the test's, which must see no ping. |
| `v5-connect.jsonl` | A 1.6.x backend (`GPService1` only): `Probe`, `ConnectAuth`, `SubmitMfa`, `SelectGateway`, `Disconnect`. |

## Tests

`scripts/cargo-serial test -p gp-mock-service` loads every scenario and helper script, runs the fake helper, and drives both interfaces over a private bus. Each bus test starts its own `dbus-daemon` from `PATH` with a configuration in a temporary directory; `dbus-run-session` is not needed. The environment that runs the tests, a build container included, therefore needs the `dbus-daemon` package, which also provides the `dbus-run-session` the core's session tests run under. Without it every bus test fails with "the bus tests need dbus-daemon on PATH". Every read from `dbus-daemon`, the mock binary or the fake helper, and every call to the mock, has a 10 s deadline, so a process that hangs fails its test instead of blocking the run. The bus tests and the parts of the fake helper that need signals run on Unix only; on Windows `tests/named_pipe.rs` drives the pipe.
