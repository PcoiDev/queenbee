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
- **Rename a bee** (Account section or right-click, bee off): renames its
  Windows account too, in one admin step. Its rights, groups and files
  stay (same account underneath); the login screen list, the logon task
  and its folder in `C:\ProgramData\Queenbee` follow. Accounts Queenbee
  made get a new random password, saved for you; for an existing account,
  you type its password again. `C:\Users\<old name>` keeps its name.
- **Start all / Pause all / Stop all** (F1, F2, F3), and an on/off switch
  per bee: opens the bees' sessions and starts their macros; stops the
  macros; signs the sessions out. Session windows open minimized and never
  take the focus from your game, and stay out of the taskbar while
  minimized (open one from its bee; System > Remote Desktop to keep them). "Start macros" next to Start all: off, it
  only opens the sessions. Each bee's macro is prepared (copied, updated)
  in the background, so the window never freezes while bees start.
- **Freeze warning**: opening or closing a session makes Windows add or
  remove a virtual screen, which freezes the PC for about a second (your
  Roblox may close, Discord voice may cut). Start the bees before you play
  and leave them on; Queenbee asks first if your Roblox or Discord runs.
- **One Natro per bee, fixed for several sessions**: each bee gets its own
  copy of your Natro folder, patched so it only closes the Roblox of its own
  Windows account (out of the box, Natro closes every Roblox of the PC).
  The copy can be updated later; the bee's settings are kept.
- **One Revolution per bee, and its settings copied for real**: each bee
  runs its own copy of RevolutionMacro.exe, with its own `settings` folder.
  The copy window (Macro tab, or right-click a bee) copies Revolution
  settings from your PC, a bee or a saved export to bees, your PC or a new
  export, and shows the source's presets first ("AI · blue hive · movement:
  …"). You choose what: presets (merged by name), movement / AI profiles,
  app settings (hotkeys, Discord, graphics), hotbar and planters, accounts
  and private servers. Movement profile paths are rewritten for the target
  account. A bee applies them with Revolution closed: right away if it is on
  (the macro restarts), otherwise when it starts. The Macro tab then lists
  the presets the bee really has. Revolution's sign-in (`.auth`) is never
  read nor copied.
- **Light sessions**: in accounts Queenbee made, only Roblox and the macro
  run: the agent removes OneDrive, Edge, Teams… from the logon programs,
  closes them, and turns off tips, background apps and visual effects. The
  sessions share nothing with your PC but copy and paste (no printers,
  drives, sound or devices).
- **Debloat and Drop folder**: in light sessions the agent also uninstalls
  Copilot, Teams, Xbox, news… for that account only (once, no admin rights).
  `C:\ProgramData\Queenbee\Drop` is shared by your PC and every bee, with a
  shortcut on each bee's desktop (System tab, "Drop folder"). Saved
  Revolution exports go in `Drop\Revolution settings\<name>`.
- **Agent**: `queenbee.exe --agent` runs hidden in each bee session (logon
  task). It installs Roblox for the account if needed, starts the macro in a
  job object, restarts it if it crashes, and reports its state.
- **Memory limit per bee**: the macro and Roblox run in a Windows job object
  with a hard memory cap (default 4 GB), changeable live from the bee's
  settings. The Hive shows the memory in use, of this PC's, and the limits
  added up, in tiles above the list of bees; each bee shows its own usage.
- **Low RAM mode** (per bee, or "All bees"): the agent sets Roblox to its
  lowest graphics before it starts (quality level 1, lowest textures, no
  anti-aliasing) and, every minute, makes the bee's programs give back the
  memory they aren't using. Turn it off if the macro misses things.
- **Live view**: the Live tab of a bee shows its screen, small, twice a
  second (pictures taken by its agent inside the session; nothing is
  kept). Full screen (or a double-click) brings up its Remote Desktop
  window maximized, to use it with your mouse and keyboard; minimize it to
  give it back.
- **Per-bee settings**: click a bee in the Hive and its settings open right
  under it (Account, Macro, Session, Live): Roblox account, macro, resolution,
  memory limit, what to start at logon, notes. For Natro, every value of `nm_config.ini` can be edited live:
  Queenbee keeps a backup, saves, and restarts the macro.
- **RDPWrapKit**: detection and guided install (GitHub download checked with
  SHA-256, admin rights only for the installer).
- **"Unknown remote connection"**: since the April 2026 Windows update,
  Remote Desktop asks for a click each time a .rdp file opens, so the bees
  wait. System > Remote Desktop > Fix (admin rights, once) brings back the
  warning of before on this PC (policy `RedirectionWarningDialogVersion` =
  1), whose "Don't ask me again" Queenbee fills in for each bee's address.
  Other .rdp files you open get that older warning too.
- **Interface**: [Slint](https://slint.dev) with its Windows 11 Fluent
  style. A small fixed-size window with tabs (Hive, Macro, System),
  sections and a bee picker, a Start all / Pause all / Stop all bar (F1 /
  F2 / F3; F5 refreshes, Ctrl+N adds a bee), right-click menus, settings
  saved as you change them, the hand cursor on everything clickable. The
  look lives in `ui/*.slint`, the logic in `src/app.rs`.
- Light or dark like Windows (or chosen in System > General).

Files:
- `%APPDATA%\Queenbee\queenbee.toml`: Queenbee settings (managed by the app);
- `C:\ProgramData\Queenbee`: shared with the bee sessions (agent, each bee's
  macro copy, plan, status and settings backups).

Revolution Macro's settings are changed in its own window, in the bee's
session; Queenbee shows and copies them (see above).

## Install

Each [release](https://github.com/PcoiDev/queenbee/releases) has a
`Queenbee-Setup-<version>.exe`: it installs Queenbee for your account (no
admin rights), with a Start menu shortcut. It is made by GitHub Actions
(`.github/workflows/release.yml`) when a release is published; the CI
workflow builds, runs clippy and the tests on every push. By hand:
`cargo build --release` then `iscc /DAppVersion=1.2.3 installer\queenbee.iss`
(Inno Setup 6).

## Build and run

```powershell
cargo run                  # development build (with a console)
cargo build --release
cargo test                 # quick tests
cargo test -- --ignored    # + real Credential Manager and real download
```

`QUEENBEE_CONFIG=C:\path\test.toml` makes Queenbee use another configuration.
In debug builds, `QUEENBEE_DEMO=1` fakes running sessions to preview the interface,
and `QUEENBEE_PAGE=hive|macro|system|new|warn|copy` opens on that tab
(`hive:2`: the first bee's settings open on their third section) or on the
New bee / freeze warning / copy dialog, off-screen (for screenshots). `QUEENBEE_SNAPSHOT=C:\path\shot.png` draws the window without
showing it, saves that PNG and quits; `QUEENBEE_CLICK=r:300,120;l:40,70;k:F5`
first right-clicks, left-clicks (in pixels) or types keys, one after the other.
`QUEENBEE_NATRO_SAMPLE=<Natro folder>` makes `cargo test` check
that the Natro fix still applies to that version.
`QUEENBEE_REV_SAMPLE=<folder with settings\>` and `QUEENBEE_REV_OUT=<folder>`
make `cargo test real_settings -- --ignored` copy real Revolution settings
there, to compare them.

## Security

- No plain-text passwords: Windows Credential Manager only.
- No Roblox cookies (`.ROBLOSECURITY`), ever.
- The repository refuses cookies: `.gitignore` + pre-commit hook. Enable it
  once after each clone:

  ```powershell
  git config core.hooksPath .githooks
  ```
# queenbee
