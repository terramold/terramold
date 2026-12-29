# Packaging

How the agent reaches people who never open a terminal:

| System | Download | Built by |
| --- | --- | --- |
| macOS 12 or later (Apple silicon and Intel) | `Terramold.dmg` | [`macos/build.sh`](macos/README.md) |
| Windows 10 or later (x64) | `TerramoldSetup.exe` | [`windows/build.ps1`](windows/README.md) |
| Linux with a desktop: Debian, Ubuntu, Mint, Raspberry Pi OS (x86_64, arm64) | `terramold-linux-<arch>.deb` | [`linux/build.sh`](linux/README.md) |
| Linux without a screen (x86_64, arm64) | `terramold-linux-<arch>.tar.gz` | the release workflow |
| Raspberry Pi 3, 4, 5 and Zero 2 W, ready to boot | `terramold-raspberry-pi.img.xz` | [`raspberry-pi`](raspberry-pi/README.md) |

The release workflow (`.github/workflows/release.yml`) builds all of them
when a `v*` tag is pushed and attaches them, with their SHA-256 sums, to
the GitHub release under these fixed names, so
`releases/latest/download/<name>` always gives the newest one. Every pull
request builds the installers too, so a broken one never reaches a tag.

Every installer carries the same app: a window that shows the agent's
console (machines, batches, tasks and pairing), a menu bar or tray icon,
and the agent. On a computer without a screen, `terramold install-service`
makes the agent a systemd user service, and its panel is at
http://127.0.0.1:7878.
