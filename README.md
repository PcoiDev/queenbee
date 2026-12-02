# Queenbee

A queen who manages its bees => sessions.

Queenbee orchestrates the local RDP sessions in which the Bee Swarm Simulator
macros (Natro Macro, Revolution Macro) run. It doesn't replace the macros: it
manages their sessions and gives you a single control point.

## Status

Phase 1:
- TOML configuration (`%APPDATA%\Queenbee\queenbee.toml`);
- Windows passwords in the Credential Manager (`TERMSRV/<address>`);
- opening a session with mstsc (one loopback address per bee);
- RDPWrapKit detection and guided install (GitHub download checked with
  SHA-256, admin rights only for the installer);
- simple interface, light or dark like Windows.

## Build and run

```powershell
cargo run                  # development build (with a console)
cargo build --release
cargo test                 # quick tests
cargo test -- --ignored    # + real Credential Manager and real download
```

`QUEENBEE_CONFIG=C:\path\test.toml` makes Queenbee use another configuration.

## Security

- No plain-text passwords: Windows Credential Manager only.
- No Roblox cookies (`.ROBLOSECURITY`), ever.
- The repository refuses cookies: `.gitignore` + pre-commit hook. Enable it
  once after each clone:

  ```powershell
  git config core.hooksPath .githooks
  ```
