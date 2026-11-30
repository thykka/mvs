# Declared params: one path for every layer type

_Roadmap: Phase 2 / `filters` (a refactor before the remaining user shader items). Written 2026-11-29 as a handoff from the `filters/user-shader-files` session, at the user's request._

## Goal

Scripts, built-in filters, user filters and shader layers all declare params (a name, a kind, a range, a default) that key, modulate, reset and show in the inspector the same way. Today each of those behaviors is written once per layer type, in parallel branches and copies. Make each behavior exist **once**, so a new layer type with params, or a new param rule, is handled everywhere at once.

The user's position (2026-11-29): parallel copies are a common cause of missed bugs, and copying should be the exception, chosen on purpose.

## Why: what went wrong

Script params came first, and every place that needed them asked "is this a script layer?". When filters added a second declarer (`filters/core`), each place got a second branch or a parallel function instead of being generalized. User shader files added a third and fourth case (shader layers; filters whose definition comes from a file). Bugs found by the user in the same day:

- **No "now" reading** in the modulation editor for any filter or shader param: `App::readings` only called a script-only function. Fixed with `scripts::declared_reading`.
- **Reset never enabled** for a shader layer's params: the inspector's stored-value check matched scripts and filters and ended in `_ => false`. Fixed with `Content::declared_params`.
- **No `step`** for filter params: the filter spec re-listed the script param types instead of referring to them, dropped `step`, and the TOML parser then rejected it (with a test). Fixed by adding `step` to the TOML parser — as a second copy of the rule.

The same restating happened in this spec's sibling: `filter-layers.md` → UI says the inspector uses "the script param widgets", but the code wrote a separate `filter_param`.

## What is still duplicated (as of `2520a0b`)

**1. "Which params does this layer declare, and what are its stored values?"** Each site answers it with its own `match`:
- `crates/mvs-app/src/app.rs` `App::readings` (scripts from `pipeline.script_view(id).info`, built-ins from `filter::find`, user files from `pipeline.shader_def`).
- `crates/mvs-app/src/inspector.rs`: `Inspector::show` (the `match (&layer.content, decls)` that calls `fill_declared_params`), `filter_def`, `Fields::filter_content`, `Fields::shader_params`, and the script branch of `Fields::script_content`.
- `crates/mvs-app/src/key_rows.rs` `order`: built-in filters only, so a user shader's keyed rows sort by name instead of manifest order (a known gap).
- The stored values half is already shared: `Content::declared_params` in `crates/mvs-core/src/project/mod.rs`.

**2. Validating a param declaration.** `mvs_script::decl::number_param` (Lua `params`) and `mvs_render::filter::param` (the TOML manifest) each check min/max/default/step, with different messages and rules. Both produce `ParamDecl`.

**3. The inspector widget.** `Fields::declared_param` (scripts: drag speed from `step` or the span; `on_change` marker) and `Fields::filter_param` (filters: the manifest's `unit`, its own drag speed and decimals, then falls back to `declared_param` for non-numbers).

Already shared, and the model to follow: `scripts::declared_values` (values, keys and modulation for any declarer), `scripts::declared_reading`, `fill_declared_params`, `filter::pack`.

## Design

### One source of a layer's declarations

A type, in `mvs-render` (it needs the pipeline for script and user shader declarations), roughly:

```rust
/// What a layer declares, from wherever its declarations live.
pub struct Declarations {
    pub params: Arc<[ParamDecl]> or Vec<ParamDecl>,
    /// Per param, for the inspector's number fields; `Unit::None` for scripts.
    pub units: Vec<Unit>,
}

impl FramePipeline {
    /// A script's from its running state, a built-in filter's from `filter::find`,
    /// a user filter's or shader layer's from its running version.
    /// `None` while not loaded, or for content without params.
    pub fn declarations(&self, layer: &Layer) -> Option<Declarations>;
}
```

The match on content type lives in this one function, with every variant listed (no `_` arm that answers). Stored values come from `Content::declared_params`. Then:
- the inspector's `Inspected` carries `Option<Declarations>` instead of the script view's params plus `shader: Option<&ShaderStatus>` for params (it still needs the script view for its state, log and Reset, and the shader status for the error rows);
- `App::readings`, `Inspector::show`, `filter_def`, `filter_content`/`shader_params`/`script_content`'s param loops and `key_rows::order` all use it. `key_rows::order` gets the declarations passed in (it's pure today; keep it pure by taking `Option<&[ParamDecl]>`), which fixes the user-shader key-row order.

### One validation of a declaration

Make `mvs_script::decl`'s per-kind checks public (`number_param` and its siblings, or one `ParamDecl` builder), and have `filter::param` translate TOML into the same inputs and call them. The TOML side keeps only what's its own: the `[[params]]` table shape, `type = "integer"` (which maps to a whole-number check), `unit`, and its key list. A rule such as `step` then exists once. Error messages may change wording; tests that pin messages change with them.

### One inspector widget

Merge `filter_param` into `declared_param`, taking the unit as an optional argument (`Unit::None` for scripts). The drag speed, decimals and step logic exist once. Scripts lose nothing; filters keep their `u` and `°` fields.

### Specs refer, not restate

In `filter-layers.md` → Filter definitions, replace the re-listed param types with a reference: "the script param types (`script-runtime.md` → Script file), with `type = "integer"` for whole numbers and an optional `unit`". Check `script-runtime.md` has the authoritative list (including `step`) and that nothing in the filter spec contradicts it.

## Open decisions

- **`unit` for script params?** With one widget, scripts could declare `unit = "units"` / `"degrees"` too. Not needed for this refactor; ask before adding it, since it's API.

## Behavior

None changes, apart from the user-shader key-row order (now manifest order). The project file, the shader format and the Lua API stay the same.

Merging the two copies changed four more things, each where they had disagreed. The user accepted them after the Phase 2 review (2026-11-29), details in Implementation notes:
- Script key rows follow the script's `params` order, not names, so authors keep them in a logical order.
- A manifest integer without a `step` has none, and one with a `step` drags one step per pixel: both as for a Lua integer.
- A script number with a step finer than 0.001 shows the step's decimals. Accepted for now; the user may revisit it.

## Steps

1. Branch `filters/declared-params` from `filters/user-shader-files` (or from `main` once that's merged; ask the user which).
2. Read `docs/STATUS.md`, this file, `filter-layers.md` → User shaders and Implementation notes, and `script-runtime.md` → Script file.
3. Shared validation (Design → One validation), with the existing manifest and decl tests passing unchanged except for message wording.
4. `FramePipeline::declarations` and its unit tests (a script layer before and after its first load, a built-in, an unknown built-in, a user filter and shader layer before and after compiling, an image layer).
5. Move every site in "What is still duplicated" → 1 onto it, then delete the per-site matches.
6. Merge the widgets.
7. Spec edits (Specs refer, not restate), implementation notes here, `STATUS.md`, and the lesson in `LESSONS.md` ("a new layer type missed a path gated on another type": point its status at this spec).
8. Check under Xvfb (`docs/dev/LESSONS.md` has the setup notes): for one script, one built-in filter, one user filter and one shader layer, a modulated param's "now" value, reset enabling after a change, the drag step, and key rows in manifest order.

## Guardrails and tests

Before moving the sites: unit tests of `FramePipeline::declarations` (step 4) and of the shared validation reached from both parsers (a `step` rule checked once, through Lua and through TOML). The existing tests stay: `filter/tests.rs` (manifests, `steps`), `mvs_script::decl` tests, `scripts::tests::declared_params_of_any_layer_have_readings`, `key_rows::filter_params_follow_their_manifest`, the inspector's `step_decimals`, and the GPU tests in `crates/mvs-render/tests/filters.rs`. Add a key-rows test for a user shader's manifest order.

## Acceptance criteria

- `grep -n "Content::Script\|Content::Filter\|Content::Shader" crates/mvs-app/src/inspector.rs crates/mvs-app/src/app.rs crates/mvs-app/src/key_rows.rs` finds no branch that picks a layer's declarations or stored params; those come from `declarations` and `Content::declared_params`.
- One function validates a number param's min/max/default/step for both Lua and TOML.
- One inspector function draws a declared number param.
- A user shader's keyed rows follow its manifest's order.
- Existing tests pass; Tier 0 and Tier 1 pass.

## Implementation notes

`filters/declared-params`, 2026-11-29, branched from `filters/user-shader-files` (not yet merged into `main`, and the code to refactor is there):
- **Validation** (`mvs_script::decl`): `number_param(NumberDecl)`, `color_param` and `choice_param` are public, and `is_identifier` too. `NumberDecl::whole` is `Whole::Infer` for Lua (whole when the default and step are), `Required` for a manifest's `type = "integer"` (min, max, default and step must be whole) and `No` for `type = "number"`. `filter::param` keeps only the TOML shape: the `[[params]]` keys per type, reading numbers and strings, and `unit`. Wording that changed: a manifest's out-of-range default now says "param a: the default 2 is outside…", a bad color "the default \"red\" isn't a color like #rrggbb or #rrggbbaa" (for Lua too), and a manifest gets "min is above max" and "needs at least one choice", which only Lua checked before.
- **One behavior change in validation:** a manifest integer without a `step` no longer gets `step = 1`; it has none, as in Lua. That default was a second, TOML-only rule, and its only effect was the drag speed (next).
- **Declarations** (`mvs_render::declarations`): `Declarations<'a>` borrows `params` and `units` from their definition (a script's `Info`, a built-in's or a user file's `FilterDef`), so nothing is copied per frame; `iter()` gives each param with its unit (`Unit::None` for a script's). `declarations::of(content, script_info, user)` is the one match on content type, every variant listed; `running_def` is the filter-or-shader definition lookup, which the drawing (`filter_effect`, `shader_effect`) uses too. `FramePipeline::declarations(layer)` passes it the script's running `Info` and `UserShaders::def`.
- **Sites moved:** `App::readings` (with `Content::declared_params` for the stored values), the inspector (`Inspected::declared`; `fill_declared_params` once, `Fields::declared_params` for scripts, filters and shader layers; `filter_def` and `shader_params` are gone; an unknown built-in is `declared.is_none()`), and `key_rows::order`, which takes `Option<&[ParamDecl]>`; `rows` takes a function giving a layer's, and the strip gets it through `StripContext::declared`. `ScriptView` and `ShaderStatus` stay in `Inspected` for the script's state and log and the shader's error rows.
- **One widget:** `filter_param` is merged into `declared_param(decl, unit)`, with the speed and decimals in `number_unit`: the unit's field (`u` with Ctrl steps, or `°`) or plain with a speed of span/200 (0.05 when unbounded); a `step` sets the speed and adds its decimals; an integer moves at least 0.2 per pixel. Two differences from before: a script number with a step finer than 0.001 now shows the step's decimals, and a manifest integer with an explicit `step` moves one step per pixel, as a script's does (it was one per 5 pixels). Built-in params drag as before.
- **Key rows** of every declarer follow the declaration order, scripts' included (they sorted by name before); a keyed param the declarations no longer have, or any while they aren't known (no preview yet), comes after, by name.
- **Tests:** `filter::tests::number_rules_are_the_script_params` (the same three declarations through TOML and Lua give the same message), `steps` (an integer without a step has none), `declarations::tests` (a script before and after its first load, a built-in and an unknown one, a user filter and a shader layer before and after compiling, the path asked for, a shader layer without a file, image, text and video), `key_rows::tests::user_shader_params_follow_their_manifest` (with a modulator field and a param the file no longer has), and the inspector's `declared_numbers_drag_by_their_step_or_range`.
- **Checked under Xvfb in the cloud,** with a project holding one script, one built-in (kaleidoscope), one user filter (spectrum warp) and one shader layer (plasma), each with a modulated and keyed params: each modulated param's "now" reading (3.887, 28.3°, 58.9 u, 207.2 u); reset enabled after a drag of the kaleidoscope's center x and a change of the warp's edge; drag rates of 0.5 u/px (center x), 0.2/px (segments, an integer without a step) and 4/px (a script integer with `step = 4`); key rows in declaration order for all four, including the plasma's speed, scale, pulse, which sorted by name before. Then checked by the user on Windows (2026-11-30).
