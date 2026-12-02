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
- **Start all / Pause all / Stop all** (F1, F2, F3), and an on/off switch
  per bee: opens the bees' sessions and starts their macros; stops the
  macros; signs the sessions out. Session windows open minimized and never
  take the focus from your game.
- **Freeze warning**: opening or closing a session makes Windows add or
  remove a virtual screen, which freezes the PC for about a second (your
  Roblox may close, Discord voice may cut). Start the bees before you play
  and leave them on; Queenbee asks first if your Roblox or Discord runs.
- **One Natro per bee, fixed for several sessions**: each bee gets its own
  copy of your Natro folder, patched so it only closes the Roblox of its own
  Windows account (out of the box, Natro closes every Roblox of the PC).
  The copy can be updated later; the bee's settings are kept.
- **Light sessions**: in accounts Queenbee made, only Roblox and the macro
  run: the agent removes OneDrive, Edge, Teams… from the logon programs,
  closes them, and turns off tips, background apps and visual effects. The
  sessions share nothing with your PC but copy and paste (no printers,
  drives, sound or devices).
- **Debloat and Drop folder**: in light sessions the agent also uninstalls
  Copilot, Teams, Xbox, news… for that account only (once, no admin rights).
  `C:\ProgramData\Queenbee\Drop` is shared by your PC and every bee, with a
  shortcut on each bee's desktop (System tab, "Drop folder").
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
- **Interface**: [Slint](https://slint.dev) with its Windows 11 Fluent
  style. A small fixed-size window with tabs (Hive, Bee, Macro, System),
  sections and a bee picker, a Start all / Pause all / Stop all bar (F1 /
  F2 / F3; F5 refreshes, Ctrl+N adds a bee), right-click menus, settings
  saved as you change them. The look lives in `ui/*.slint`, the logic in
  `src/app.rs`.
- Light or dark like Windows (or chosen in System > General).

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
and `QUEENBEE_PAGE=bee|macro|system|new|warn` opens on that tab (`bee:2` on its
third section) or on the New bee / freeze warning dialog, off-screen (for
screenshots). `QUEENBEE_SNAPSHOT=C:\path\shot.png` draws the window without
showing it, saves that PNG and quits; `QUEENBEE_CLICK=r:300,120;l:40,70;k:F5`
first right-clicks, left-clicks (in pixels) or types keys, one after the other.
`QUEENBEE_NATRO_SAMPLE=<Natro folder>` makes `cargo test` check
that the Natro fix still applies to that version.

## Security

- No plain-text passwords: Windows Credential Manager only.
- No Roblox cookies (`.ROBLOSECURITY`), ever.
- The repository refuses cookies: `.gitignore` + pre-commit hook. Enable it
  once after each clone:

  ```powershell
  git config core.hooksPath .githooks
  ```
# queenbee
