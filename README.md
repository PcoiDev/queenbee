<div align="center">
  <img src="assets/queenbee.png" alt="Queenbee" width="256" height="256" />
  <h1>Queenbee</h1>
  <p>Run your Bee Swarm Simulator alts on one PC, each with its own Revolution Macro.</p>
  <img src="assets/preview.webp" alt="Queenbee starting a session, its Revolution Macro, the live view and the settings" width="718" />
</div>

## What it does

Each alt gets its own session: a hidden Windows account with its own Remote Desktop screen, Roblox and a copy of Revolution Macro. You keep playing on your own screen while the alts farm in the background. Queenbee lets you start, stop and watch all of them from one window.

## Install

1. Download `Queenbee-Setup-<version>.exe` from [Releases](https://github.com/PcoiDev/queenbee/releases) and run it. No admin rights needed.
2. Open Queenbee and pick your `RevolutionMacro.exe` in **Settings > Folders**.
3. Click **New session**.

Windows asks for admin rights only when Queenbee creates a session's account or installs RDPWrapKit. Windows Home needs RDPWrapKit to run several sessions at once, and Queenbee installs it for you.

## Features

- **Sessions in one click.** Queenbee creates the Windows account and keeps its password in the Windows Credential Manager. You can also use an account you already have. If you lose access to an account Queenbee made, **Reset password** gives it a new one and unlocks it.
- **Start all, Pause all, Stop all**, or a switch per session. Start all opens the sessions one at a time, so your PC never freezes. Session windows open minimized and never take focus from your game. **Show** opens a session in its own window, like a virtual machine: you can move, resize and maximize it, and the session sits in the middle at its real size, where you click and type as in the session. **Ctrl+Alt+F** maximizes that window and back. Closing it puts the session back in the background without stopping it. The session's resolution never changes, so the macro isn't disturbed. Closing a session's Remote Desktop window signs it out, unless you turn that off in Settings > General.
- **Revolution Macro inside Queenbee.** Each session's Macro tab shows its Revolution window. You can click, scroll and type in it, open it full size, and switch between its other windows (AI Studio, sign-in, dialogs). Your real mouse and keyboard are never used.
- **Live view** shows each session's screen, with Revolution's overlay on top of the game (where the tokens are), in a big view if you want. It is view only: open the session when you want to take over.
- **Alerts** when a session needs you: it closed, the macro stopped, Roblox is gone or disconnected (error 277, kicked), or it stopped responding. Tick **Fix it** and Queenbee also fixes it by itself: it reopens the session, restarts the macro or Roblox, up to 3 times an hour per session. Pick the ones you want. They show up as Windows notifications and, if you add a webhook in Automation > Discord, in a Discord channel as an embed with the session's name, the problem and a picture of its game, colored red, orange or green by how bad it is. Add your Discord user ID there too and the messages ping you.
- **Reminders** (Automation > Reminders) that come back every so often, as a Windows notification, a Discord message or both, with the time until the next one: use the boost every 15 minutes, Puffshrooms every 2 hours, the Mondo Chick every hour from 14:00. Add one from **Presets** or make your own, and click its pencil to change it. **From now** starts counting again when you just did it.
- **Schedule** to start and stop the sessions at set times, like 22:00 to 08:00 on weeknights, and shut the PC down once they are all closed. Queenbee can open when you sign in to Windows, so the schedule starts the sessions again after a restart. **Start every session on launch** does Start all as soon as Queenbee opens.
- **Light on your PC.** Each session has a memory cap (6 GB by default) and an FPS cap (30 by default). There is also a low RAM mode, and the accounts Queenbee creates run without OneDrive, Edge, Teams and other background apps.
- **The macro keeps running.** If it crashes, Queenbee restarts it and presses Start, and the PC doesn't go to sleep while a session is on.
- **Runs next to the clock.** Closing the window keeps Queenbee running in the notification area, with Start all, Pause all and Stop all a right-click away.
- **Updates in one click.** Queenbee tells you when a new version is out, installs it and opens again by itself. Your sessions and macros keep running meanwhile, and switch to the new version on their own.
- **Copy Revolution settings** between your PC, your sessions and saved exports.

## How many sessions can I run?

RAM is the real limit. Plan on about 6 GB per session for the macro and Roblox, about 2 GB more for the Remote Desktop session itself, plus what you need for yourself. The Sessions tab shows both for all your sessions together (Remote Desktop in green), and how much their caps add up to.

For the CPU, open Task Manager > Performance > CPU and note the number of logical processors. Keep 4 for Windows and your own game, then divide the rest by 2. With 16 logical processors, that's 6 sessions. If your base speed is under 2.5 GHz, run fewer.

## Tips

- **Eco mode** in Revolution (Settings > AI gather) uses less CPU and GPU, but gathers slightly worse.
- **A private server** cuts lag and keeps you in your region.
- **On your own PC**, Queenbee changes nothing. [O&O ShutUp10++](https://www.oo-software.com/en/shutup10) and restarting now and then can also help.

These tips come from the [Revolution Macro Discord](https://discord.gg/revolutionmacro). Ask there if something doesn't work.

## Build from source

```powershell
cargo run
cargo build --release
cargo test
```

## License

[MIT](LICENSE)
