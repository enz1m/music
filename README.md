# Music

Play local music, podcasts, internet radio, and Spotify. Built with [enzUI](https://github.com/enz1m/enzui).

[Music on enzim.dev](https://enzim.dev/apps/music)

<table>
  <tr>
    <td align="center"><a href="docs/screenshots/window-light.png"><img src="docs/screenshots/window-light.png" width="390" alt="Music showing albums and the player, light"></a><br><sub>Light</sub></td>
    <td align="center"><a href="docs/screenshots/window-dark.png"><img src="docs/screenshots/window-dark.png" width="390" alt="Music showing albums and the player, dark"></a><br><sub>Dark</sub></td>
  </tr>
  <tr>
    <td align="center"><a href="docs/screenshots/desktop-rosewood.webp"><img src="docs/screenshots/desktop-rosewood.webp" width="390" alt="Music and Calculator, rosewood colours"></a><br><sub>Music and Calculator, rosewood colours</sub></td>
    <td align="center"><a href="docs/screenshots/desktop-harbour.webp"><img src="docs/screenshots/desktop-harbour.webp" width="390" alt="Music and Calculator, harbour colours"></a><br><sub>Music and Calculator, harbour colours</sub></td>
  </tr>
</table>

Click a screenshot to enlarge. The screenshots show example data.

## Features

- Browse albums, artists and tracks; search, make playlists, and reorder the queue.
- Subscribe to podcasts, resume episodes, and import or export OPML subscriptions.
- Discover internet radio by country or genre and save favorite stations.
- Browse Spotify, control Connect devices, and optionally use Spotify’s official Soloist player on this computer.
- Desktop media controls, equalizer, ReplayGain, waveform seeking, and listening history.

## Install with Flatpak

Run these commands on an x86-64 Linux desktop with Flatpak.

```sh
flatpak remote-add --user --if-not-exists enzim https://flatpak.enzim.dev/enzim.flatpakrepo
flatpak install --user enzim dev.enzim.Music
```

If the launcher opens an older build, see [Flatpak troubleshooting](https://enzim.dev/docs/apps#install-with-flatpak).

## Build and run

Use Rust **1.99.1** (minimum **1.95**), a C/C++ toolchain, and pkg-config.
Install Wayland/XKB, GLib/GIO, fontconfig, Vulkan/EGL, OpenSSL, and GStreamer
development packages plus playback plugins for your audio formats.

```sh
git clone https://github.com/enz1m/music.git
cd music
cargo build --locked
cargo run --locked
```

Dependencies pin a public enzUI revision after [Alpha 0.3](https://github.com/enz1m/enzui/releases/tag/v0.3.0-alpha.1)
and its matching public foundation forks.
No sibling framework checkout is needed.
Wayland is enabled by default; use `--features x11` for X11.
Use `cargo build --release --locked` for an optimized binary.

## Files and desktop integration

Open MP3, FLAC, M4A, Ogg/Opus, WAV, AAC, and WMA audio through Linux “Open With”
or command-line paths. Local files play from their original paths. Dropped
attachments are imported as owned files. Available codecs depend on the installed
GStreamer plugins.

## Spotify

Connect a Spotify developer application from Music’s Spotify page. Register
`http://127.0.0.1:8932/spotify/callback` as its redirect URI.
The callback listener binds this loopback port only during sign-in.

Playback uses available Spotify Connect devices. Optional playback on this
computer downloads the official Soloist build directly from Spotify on request;
it requires a Soloist API key and remains subject to Spotify’s account and
application requirements. Music does not bundle the proprietary player.
Saved credentials use the desktop keyring.

## Development

```sh
cargo fmt --all -- --check
ICED_TEST_BACKEND=software cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets --all-features -- -D warnings
```

See [contributing](CONTRIBUTING.md). Application labels are currently in English;
shared enzUI theme settings apply live. Playback restores paused.

## Screenshot credits

The local library uses Chris Zabriskie’s [Divider](https://chriszabriskie.com/divider/)
([CC BY 4.0](https://chriszabriskie.com/use/)) and Josh Woodward’s
[The Simple Life](https://freemusicarchive.org/music/Josh_Woodward/The_Simple_Life_Part_2/)
(Creative Commons Attribution). Music and artwork remain the work of their
respective creators. Podcast artwork is from [Darknet Diaries](https://darknetdiaries.com/).
Audio downloads and private review data are not included in this repository.

Licensed under [MIT](LICENSE).

## Community

Questions, ideas or something to show? Join the [enzimOS forum](https://forum.enzim.dev).
