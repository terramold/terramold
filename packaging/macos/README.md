# Terramold for macOS

`build.sh` makes `Terramold.app` and `Terramold.dmg` in `target/macos/`.
It runs on a Mac with Rust installed:

```sh
packaging/macos/build.sh 0.1.0
```

The app holds two programs:

- `terramold-tray`, the menu bar app people see;
- `terramold`, the agent that talks to the machines.

Opening the app the first time installs the agent as a launch agent, so it
runs in the background and starts at login, and makes the menu bar app open
at login too. From the menu people connect the computer to their account
(the browser opens terramold.com/ligar with the code filled in), look for
machines plugged into the computer, and open the agent's local panel.

The app is signed ad hoc unless `TERRAMOLD_SIGNING_IDENTITY` names a
Developer ID certificate. An app signed ad hoc and downloaded from the web
needs a right click and Open the first time; signing and notarizing it with
a Developer ID removes that step.
