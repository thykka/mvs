# 0001: One frame pipeline for preview and export

_Date: 2026-11-10_

## Context
Preview and export must draw the same frame for the same project and frame number. Both called `render_project` (9 arguments), and each one owned its own compositor, text renderer and frame settings. Each also had its own `TODO(script)`/`TODO(modulation)` spot for stepping stateful content. So equivalence held only while the two callers did the same steps, and the script runtime and modulation would have needed the same code in two places.

## Decision
`mvs_render::FramePipeline` owns everything a render keeps from frame to frame: the compositor, the text cache, and later the script runtimes and modulation filters. Its interface is:
- `reset()`: starts state fresh after a seek or for a new export
- `step(scene, frame)`: advances stateful content by one frame without drawing
- `draw(encoder, scene, frame, scale)`: draws a frame and returns the output texture
- `simulated()`: the last frame stepped

A `Scene` is the project, the project end and a `MediaSource`. The preview applies its tick plan to a pipeline. Export steps and draws every frame on a fresh pipeline. `FrameSettings::for_project` gives the frame size for both.

## Consequences
- Script and modulation state go inside the pipeline. Don't add stepping code to `App::tick` or `render_frames`.
- Pipeline equivalence is tested through its interface in `crates/mvs-render/tests/pipeline.rs`.
- The pipeline keeps its own clones of the wgpu device and queue, so `draw` takes no device arguments.
