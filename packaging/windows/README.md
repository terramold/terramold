# Terramold for Windows

`build.ps1` makes `TerramoldSetup.exe` in `target\windows\`. It runs on
Windows with Rust and [Inno Setup 6](https://jrsoftware.org/isinfo.php):

```powershell
packaging\windows\build.ps1 0.1.0
```

The installer holds two programs:

- `terramold-tray.exe`, the app in the notification area;
- `terramold.exe`, the agent that talks to the machines.

It installs for the person only, in their own programs folder, so it never
asks for an administrator. The app opens at every sign-in and keeps the
agent running in the background, with no console window. From its menu
people connect the computer to their account (the browser opens
terramold.com/ligar with the code filled in), look for machines plugged
into the computer, and open the agent's local panel. Uninstalling it from
Settings, Apps removes both programs and the sign-in entry; the agent's
settings stay in the `.terramold` folder of the person's home.

The installer is unsigned unless the release job signs it. Windows
SmartScreen asks people to confirm an unsigned installer the first time.
