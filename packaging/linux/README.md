# Linux package

`build.sh` builds `target/linux/terramold_<version>_<arch>.deb` for the
machine it runs on, and `check.sh` checks one:

```sh
packaging/linux/build.sh
packaging/linux/check.sh target/linux/terramold_0.1.1_amd64.deb
```

The package installs:

| Path | What it is |
| --- | --- |
| `/usr/bin/terramold` | the agent |
| `/usr/bin/terramold-tray` | the app: window, tray icon, and the agent's keeper |
| `/usr/share/applications/com.terramold.Terramold.desktop` | the menu entry, which opens the window |
| `/etc/xdg/autostart/com.terramold.Terramold.desktop` | starts the app in the tray at login |
| `/usr/share/icons/hicolor/scalable/apps/com.terramold.Terramold.svg` | the icon |

A person opens the downloaded file with their software center, which
installs the libraries it depends on (GTK 3, WebKitGTK 4.1, Ayatana
AppIndicator, libxdo). No service manager runs the agent: the app starts it
and starts it again if it stops, as on Windows.

GNOME shows tray icons only with the AppIndicator extension, which Ubuntu
turns on by default. Without it, the window is still reachable from the
menu entry.

The release workflow builds the package on x86_64 and arm64 runners and
publishes it as `terramold-linux-<arch>.deb`.
