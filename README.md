# Stremio central server

One computer of the house keeps the films, and every other device watches them: a streaming server with its own web player, for Linux and Windows. Nothing has to be configured.

**Português:** servidor central com web player para uma rede doméstica. Instala-se com um comando no Linux ou com um instalador no Windows; o endereço, a placa gráfica, os drivers, o HTTPS e o tamanho da cache são tratados automaticamente.

## Install

**Linux** (Ubuntu 22.04 or newer, tested on 22.04 and 24.04; Debian 12 or newer and systems based on either should work; 64-bit Intel or AMD):

```
curl -fsSL https://raw.githubusercontent.com/emanique/stremio-native-central-server/main/packaging/linux/install.sh | sudo bash
```

**Windows** 10 (1809) or 11, 64 bits: download `stremio-central-server-…-windows-x86_64.exe` from [Releases](https://github.com/emanique/stremio-native-central-server/releases/latest) and run it. The installer is not signed, so Windows SmartScreen asks for confirmation.

At the end, open `http://<address of that computer>:11470` on any device of the network; the Linux installer prints the address. Running the installer again updates or repairs, keeping the cache and the settings.

## What is automatic

| | |
| --- | --- |
| Address | Found at each start, never written in a file by hand. The web player always uses the server it was opened from. |
| Graphics card | Intel, AMD (VAAPI) and NVIDIA (NVENC) on Linux; NVIDIA, Intel and AMD on Windows. Each encoder is tried before it is used; without one, the processor converts the video. |
| Drivers | Linux: installed from the distribution's packages. Windows: looked for in Windows Update when the card has none. A new NVIDIA driver on Linux needs one restart, and with Secure Boot on the system may ask to enroll a key. |
| HTTPS (port 12470) | The server asks Stremio's service (api.strem.io) for the certificate by itself, without an account, and renews it. The address is shown at the end of the installation and saved in `https-address.txt` beside the settings. TVs need HTTPS. |
| Cache | 50 GB on a new installation, never more than half of the free disk. Change it in Server Config. |
| Updates | Server Config shows when there is a new version and installs it on request, waiting until nothing is playing. It can also install them by itself (Server settings, off by default), after 10 minutes without anyone watching. |
| FFmpeg | Linux: downloaded by the installer. Windows: included. |
| Start | With the computer, before anyone signs in, under an account without privileges. |

Portuguese subtitles can be made on the server from English films (whisper.cpp and a local translation model). Their models, about 900 MB, are downloaded during installation. They need about 1.5 GB of free memory.

## Options

Linux installer: `--no-drivers`, `--no-subtitles`, `--version X.Y.Z` (after `sudo bash -s --`).

`/etc/default/stremio-central-server` (Linux, optional), one `NAME=value` per line:

- `STREMIO_VAAPI_DEVICE=/dev/dri/renderD129`: which graphics card to use, when there are several
- `CENTRAL_THREADS=4`: processor threads for subtitles

Service: `systemctl status stremio-central-server`; log: `journalctl -u stremio-central-server`. Data: `/var/lib/stremio-central-server` on Linux, `C:\ProgramData\Stremio Central Server` on Windows.

Uninstall: `sudo /opt/stremio-central-server/uninstall.sh` (`--purge` also deletes cache and settings), or Windows Settings → Apps.

## Security

The server has no password of its own: whoever reaches ports 11470 and 12470 can watch and change its settings. Keep it inside your network and do not forward those ports on the router.

## Building

`packaging/linux/build.sh` in a clean Ubuntu 22.04 container, then `packaging/windows/build.ps1` on Windows. GitHub Actions does both for each `vX.Y.Z` tag that matches `VERSION`, and publishes the result.

- `server/`: streaming server (Rust)
- `web/`: web player
- `core/`: core of the web player (Rust, WebAssembly)
- `subtitles/`: subtitle scripts
- `packaging/`: installers

Licenses: `server/` and `core/` are MIT, `web/` is GPL-2.0; see [packaging/THIRD-PARTY.md](packaging/THIRD-PARTY.md). Not affiliated with Stremio.
