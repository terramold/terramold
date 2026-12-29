# Raspberry Pi image

An SD card image that turns a Raspberry Pi into a Terramold agent with no
keyboard, screen or terminal: write it, plug in the machines, pair it from a
phone.

Status: **built in CI, never booted on a real Pi.** See
[What was never tested](#what-was-never-tested).

## For the person using it

1. Write `terramold-raspberry-pi.img.xz` to a card with
   [Raspberry Pi Imager](https://www.raspberrypi.com/software/) ("Use
   custom"). In its settings, set a user, the Wi-Fi network and, if you
   want, an SSH key. The image has no default password.
2. Put the card in the Pi, plug the machines into its USB ports and turn it
   on.
3. On a phone on the same network, open <http://terramold.local>. It shows
   a code and a link to terramold.com/ligar. Open the link, sign in and type
   the code. A screen plugged into the Pi shows the same code.
4. The page goes away once the Pi is paired. The Pi now shows up in your
   Oficina.

## What is in it

Raspberry Pi OS Lite (64-bit, the release pi-gen builds by default) plus the
stage [`stage-terramold`](stage-terramold):

| File | What it does |
| --- | --- |
| `/usr/local/bin/terramold` | The agent, built for arm64 by the workflow. |
| `terramold.service` | Runs `terramold serve` as the `terramold` system user (groups `dialout`, `plugdev` for the USB ports), after `terramold discover --save` adds the machines it finds. Restarts on failure. |
| `terramold-pairing.service` | Runs only while `/var/lib/terramold/.config/terramold/credential.json` does not exist. |
| `pairing.sh` | Runs `terramold pair`, shows the code on `tty1` and serves a page with it, and a QR code, on port 80 until pairing ends. |
| `terramold.avahi.service` | Announces the page over mDNS. |

The agent's console stays on 127.0.0.1:7878, as on every other system:
nothing on the network can drive the machines. The pairing page shows only
the code. Whoever types the code first gains this Pi in their account, as
with any device-code pairing (RFC 8628), so pair it on a network you trust.

## Building

`.github/workflows/raspberry-pi.yml` builds the agent on an arm64 runner,
then the image with [pi-gen-action](https://github.com/usimd/pi-gen-action).
A pull request that touches this folder builds the image; a `v*` tag
attaches it to the release.

`tests/pairing.test.sh` runs `pairing.sh` against a stand-in for
`terramold pair` and checks that the page shows the code and goes away.

## What was never tested

- The image has never been booted on a Pi. Its first build happens in CI.
- USB machines found by `discover --save` at boot, as the `terramold` user.
- That cloud-init applies Raspberry Pi Imager's user and Wi-Fi settings to
  this image.
- That `terramold.local` resolves on the phones people use (Android needs
  a recent version for `.local` names).
