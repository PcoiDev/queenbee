# Queenbee

Queenbee runs your Bee Swarm Simulator macros (Revolution Macro) on alt accounts. Each alt is a bee (session): its own Windows account and Remote Desktop session on your PC. Queenbee gives you one window to start, stop and watch them all.

## Features

- **New bee in one click.** Queenbee creates a hidden Windows account for the bee, with a random password kept in the Windows Credential Manager. You can also use an account you already have, and rename a bee later along with its account.
- **Start all, Pause all, Stop all**, or a switch per bee. Session windows open minimized, never take the focus from your game, and stay out of the taskbar.
- **No clicks needed.** Queenbee answers Windows' "Unknown remote connection" warning by itself, so the bees start while you play.
- **One macro per bee.** Each bee runs its own copy of Revolution Macro, with its own settings.
- **Copy Revolution settings** between your PC, your bees and saved exports: presets, movement profiles, app settings, hotbar, accounts.
- **Memory cap per bee** (6 GB by default) and a **low RAM mode** that puts Roblox on its lowest graphics and frees unused memory every minute.
- **The macro keeps running.** If it crashes, the bee's agent restarts it and presses its Start key.
- **FPS cap per bee** (30 by default), so the bees leave CPU for each other.
- **Each bee's settings in four sections**, under its row in the Hive: Account, Session (the session switch, Revolution settings, start with the session, open Bee Swarm, resolution, memory, FPS, low RAM), Macro and Live.
- **Use each bee's Revolution Macro from Queenbee** (Macro section): its window, about 11 pictures a second, where you can click, double-click, drag, scroll and type. Clicks and keys go to that window only, as window messages: the bee's real mouse and keyboard, which Roblox and the running macro use, are never touched. Click the picture first to scroll and type in it. Function keys and Ctrl or Alt shortcuts are not sent (F1 to F3 would start, pause or stop the macro); Ctrl+V types your clipboard's text. When Revolution is closed, **Open Revolution** starts it (not its gathering). A minimized Revolution window is restored off-screen while you look at it, then minimized again.
- **Live view** of each bee's screen, 4 pictures a second. Full screen opens the real session so you can use it with your mouse and keyboard.
- **Light sessions.** In the accounts Queenbee made, only Roblox and the macro run: no OneDrive, Edge, Teams or background apps.
- **RDPWrapKit** (needed on Windows Home to open several sessions) is detected, and Queenbee installs it for you.
- Light or dark theme, like Windows.

## Install

1. Go to [Releases](https://github.com/PcoiDev/queenbee/releases) and download the latest `Queenbee-Setup-<version>.exe`.
2. Run it. It installs Queenbee for your account only, without admin rights.
3. Open Queenbee, choose RevolutionMacro.exe in System > Macros, then click **New bee**.

Windows asks for admin rights only when you create a bee account or install RDPWrapKit.

## Optimizing your PC for bees

These tips come from a [community guide on Discord](https://discord.gg/revolutionmacro). If you run into problems, ask in the Discord's support forums (Macro help).

### What Queenbee does for you

In every bee (session), before Roblox starts:

- **FPS cap** (30 FPS by default, per bee in Session settings): written into Roblox's `GlobalBasicSettings_13.xml` and into Revolution's own Roblox FPS setting.
- **Lowest graphics** with low RAM mode: lowest graphics quality and textures, no anti-aliasing, and unused memory given back every minute.
- **Windows visual effects** set to best performance, no transparency, no tips or background apps (in the bee accounts Queenbee creates).
- **Debloat**: OneDrive, Edge, Teams, Copilot, Xbox, news… removed from the bee accounts Queenbee creates, without touching your own account.
- **Light Remote Desktop**: fixed resolution, no sound, no wallpaper, no shared drives or printers (no need for Remote Desktop Plus).

### How many bees (sessions) can my PC run?

RAM is the hard limit: your CPU may allow more bees, but not without enough memory. Queenbee's Hive shows your RAM and what the bees' memory caps add up to (6 GB per bee by default).

For the CPU, look at Task Manager > Performance > CPU:

- **Base speed.** Above 2.5 GHz, your CPU should handle one bee per 2 logical processors. Below 2.5 GHz it may still work, but the bees will be slower and you can run fewer of them.
- **Logical processors.** Keep 4 for Windows and your own game, then divide by 2. Example: 16 logical processors give (16 − 4) ÷ 2 = 6 bees.

### What is left to you

- **Revolution's Eco mode** (Settings > AI gather) makes the macro use less GPU and CPU, at the cost of slightly worse gathering. It's your call, so Queenbee leaves it alone.
- **Private servers.** A Bee Swarm Simulator private server lowers lag and keeps you in your region. It isn't free; skip it if you don't want to spend money.
- **Your own PC** (Queenbee never changes it):
  - [O&O ShutUp10++](https://www.oo-software.com/en/shutup10) turns off background data collection and updates, which can lower RAM and CPU use.
  - A Windows debloater (search "Windows debloater" on GitHub, "Quick method", in PowerShell as administrator) removes apps it considers useless, including apps of the other accounts on your PC. Check what it removes before you run it.
  - Visual effects: System Properties (Windows 11: search "View advanced system settings"; Windows 10: right-click This PC > Properties > Advanced system settings) > Performance > Settings.
  - [Process Lasso](https://bitsum.com/) with ProBalance turned on for every user can keep the PC responsive. It is not known whether it works with RDPWrapKit.
  - Delete files you don't need and restart your PC whenever you can.

### Rotation (not in Revolution Macro yet)

With two private servers and guiding alts, the alts wait in the second server until their guiding passive is almost ready, then join the first one, where you and the other alts are. If they make it in time they stay; otherwise they go back to the second server. This keeps the main server from lagging.

## Build from source

```powershell
cargo run              # development build
cargo build --release
cargo test
```

## License

[MIT](LICENSE)
