# mvs: music visualizer studio

Make music videos that move with the song. Stack images, text, video clips and Lua scripts on a timeline, and let the audio and the tempo drive them.

[![Watch on YouTube](https://img.youtube.com/vi/-YtaGzMAhf0/maxresdefault.jpg)](https://www.youtube.com/watch?v=-YtaGzMAhf0)

- **Audio-reactive:** any number can follow the bass, mids, treble, loudness or a frequency range, or move in time with the beat.
- **Keyframes** on a beat-and-bar grid, with easing.
- **Script layers:** write your own visuals in Lua, with the audio analysis as input. See the [scripting API](docs/scripting/API.md).
- **Shaders:** write your own filters and generated layers in WGSL, with the same inputs. See the [shader API](docs/scripting/SHADERS.md).
- **What you preview is what you export:** every frame renders the same way in both.

## Screenshots

![mvs demo clip](docs/images/screenshot-2.png)

![mvs with a video clip, a script layer drawing the waveform, and keyframes on the timeline](docs/images/screenshot.webp)

## Getting started

mvs runs on Windows and macOS, and is (currently) built from source.

1. Install [Rust](https://rustup.rs), and a C compiler: the Visual Studio Build Tools (C++ workload) on Windows, or `xcode-select --install` on macOS.
2. Install ffmpeg: `winget install ffmpeg` on Windows, `brew install ffmpeg` on macOS.
3. Build it: `cargo xtask dist`. The app is in `dist/`.

Then open a song (MP3 or FLAC) and start adding layers. The [user guide](docs/user/guide.md) walks through the rest, and the [shortcuts](docs/user/shortcuts.md) page lists the keys.

## Development

Install the git hooks with `cargo xtask install-hooks`, and run the app with `cargo run -p mvs-app`.

The hooks run the checks: `cargo xtask check` before each commit and `cargo xtask ci` before each push.

How work is done here is in [`docs/dev/WORKFLOW.md`](docs/dev/WORKFLOW.md), and the design in [`docs/DESIGN.md`](docs/DESIGN.md).

## License

mvs is licensed under the [GNU General Public License v3.0 or later](LICENSE). The third-party software and fonts it includes are listed, with their licenses, in [`THIRD-PARTY-LICENSES.txt`](THIRD-PARTY-LICENSES.txt).
