# 1.6.1 migration fixtures

Written by the real 1.6.1 code: a throwaway program linked `src-tauri/src/config.rs` and `src-tauri/src/vault.rs` at `v1.6.1`, and the pre-1.5 vault code (`src-tauri/src/vault.rs` at `ec99675`, the last identity layout without connection fields). Only the outputs are kept. Every identity is a dummy.

The master PIN of every vault is `000000`.

| File | Content |
|---|---|
| `config-default.json` | `Config::default()` saved by 1.6.1 |
| `config-migrated.json` | tray icon `ring`, autostart off, start minimized, remember unlock on, `conn_migrated_to_identity: true` |
| `config-legacy.json` | `conn_migrated_to_identity: false` with every legacy connection field set |
| `identities.enc` | auth methods -1 to 3, the four `ask_cert`/`ask_pin` combinations, a certificate file with key password, SAML in the browser with DNS domains, a password identity with an out-of-range MTU and reconnect timeout |
| `identities-pre-1.5.enc` | two identities without connection fields |
| `identities-pre-1.5-seeded-by-1.6.1.enc` | `identities-pre-1.5.enc` after 1.6.1 seeded it from `config-legacy.json`; same salt |
