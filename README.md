# mvs: music visualizer studio

A personal tool for building audio-reactive music videos and rendering them to MP4. Start with [`docs/DESIGN.md`](docs/DESIGN.md).

## Setup (Windows)

1. Install [Rust](https://rustup.rs) and the Visual Studio Build Tools (C++ workload).
2. Install ffmpeg: `winget install ffmpeg`
3. Install the git hooks: `cargo xtask install-hooks`

## Commands

| Command | What it does |
|---|---|
| `cargo run -p mvs-app` | Run the app |
| `cargo xtask dist` | Release build into `dist/` |
| `cargo xtask check` | Tier 0 checks (pre-commit hook) |
| `cargo xtask ci` | Tier 1 checks (pre-push hook, CI) |

CI also builds a Windows `.exe` whenever `main` is updated, and on demand from the Actions tab ("Run workflow"). Download it from the run's artifacts.
