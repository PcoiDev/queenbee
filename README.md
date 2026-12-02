# Queenbee

A queen who manages its bees => sessions.

Queenbee orchestrates the local RDP sessions in which the Bee Swarm Simulator
macros (Natro Macro, Revolution Macro) run. It doesn't replace the macros: it
manages their sessions and gives you a single control point.

## What it does

- **New bee**: creates a Windows account in one admin step (random password
  saved in the Credential Manager, hidden from the login screen, Remote
  Desktop access through a "Queenbee Bees" group, so it works on Windows
  Home too), or adds an account that already exists.
- **Start / Stop**: opens the bee's session and starts its macro; stops the
  macro and signs the session out.
- **Agent**: `queenbee.exe --agent` runs hidden in each bee session (logon
  task). It installs Roblox for the account if needed, starts the macro in a
  job object, restarts it if it crashes, and reports its state.
- **Memory limit per bee**: the macro and Roblox run in a Windows job object
  with a hard memory cap (default 4 GB), changeable live from the bee's
  settings. The main window shows each bee's usage against its limit.
- **Per-bee settings**: Roblox account, macro, resolution, memory limit, what
  to start at logon, notes. For Natro, every value of `nm_config.ini` can be edited live:
  Queenbee keeps a backup, saves, and restarts the macro.
- **RDPWrapKit**: detection and guided install (GitHub download checked with
  SHA-256, admin rights only for the installer).
- **Interface**: tabs (Hive, Bee, Macro, System) with section pills, the bees
  in a side list, a Start (F1) / Pause (F2) / Stop (F3) bar for
  the selected bee, settings saved as you change them, animated switches,
  pills and gauges.
- Light or dark like Windows.

Files:
- `%APPDATA%\Queenbee\queenbee.toml`: Queenbee settings (managed by the app);
- `C:\ProgramData\Queenbee`: shared with the bee sessions (agent, each bee's
  macro copy, plan, status and settings backups).

Revolution Macro keeps its settings in its own window and account, so they
are changed from the bee's session, not from Queenbee.

## Build and run

```powershell
cargo run                  # development build (with a console)
cargo build --release
cargo test                 # quick tests
cargo test -- --ignored    # + real Credential Manager and real download
```

`QUEENBEE_CONFIG=C:\path\test.toml` makes Queenbee use another configuration.
In debug builds, `QUEENBEE_DEMO=1` fakes running sessions to preview the interface,
and `QUEENBEE_PAGE=bee|macro|system|new` opens on that tab (`bee:2` on its third
section) or on the New bee dialog.

## Security

- No plain-text passwords: Windows Credential Manager only.
- No Roblox cookies (`.ROBLOSECURITY`), ever.
- The repository refuses cookies: `.gitignore` + pre-commit hook. Enable it
  once after each clone:

  ```powershell
  git config core.hooksPath .githooks
  ```
