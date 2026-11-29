use super::*;
use crate::Options;
use crate::decl::ParamValue;
use crate::script::{FrameInputs, Script, ScriptError};

const W: u32 = 16;
const H: u32 = 8;

fn inputs(frame: u64, size: [u32; 2]) -> FrameInputs {
    FrameInputs {
        n: frame,
        frame,
        fps: 30,
        size: size.map(f64::from),
        ..FrameInputs::default()
    }
}

/// A pixel-mode script of `W × H` with `meta` fields added.
fn script(meta: &str, body: &str) -> Script {
    let mut s = Script::new(1, Options::default());
    let source = format!("meta = {{ mode = 'pixel', resolution = {{{W}, {H}}}, {meta} }}\n{body}");
    s.load("test.lua", &source).unwrap();
    s
}

fn draw(s: &mut Script, frame: u64) -> Result<Pixels, ScriptError> {
    let list = s.draw(&inputs(frame, [W, H]))?;
    assert!(list.cmds.is_empty());
    Ok(list
        .pixels
        .expect("pixel mode draws pixels")
        .as_ref()
        .clone())
}

/// The frame of a script whose `draw()` is `body`.
fn frame(meta: &str, body: &str) -> Pixels {
    let mut s = script(meta, &format!("function draw()\n{body}\nend"));
    draw(&mut s, 0).unwrap()
}

/// `0xAARRGGBB` at `(x, y)`.
fn at(p: &Pixels, x: u32, y: u32) -> u32 {
    let i = ((y * p.size[0] + x) * 4) as usize;
    u32::from_le_bytes(p.bgra[i..i + 4].try_into().unwrap())
}

/// The pixels that aren't transparent, as rows of `#` and `.`.
fn ascii(p: &Pixels) -> Vec<String> {
    (0..p.size[1])
        .map(|y| {
            (0..p.size[0])
                .map(|x| if at(p, x, y) >> 24 == 0 { '.' } else { '#' })
                .collect()
        })
        .collect()
}

fn lit(p: &Pixels) -> usize {
    ascii(p).iter().map(|r| r.matches('#').count()).sum()
}

fn error(meta: &str, body: &str) -> String {
    let mut s = script(meta, &format!("function draw()\n{body}\nend"));
    draw(&mut s, 0).unwrap_err().message
}

const RED: u32 = 0xffff_0000;
const WHITE: u32 = 0xffff_ffff;

#[test]
fn pset_lights_one_pixel_in_each_color_form() {
    for col in [
        "'#ff0000'",
        "'#ff0000ff'",
        "0xff0000",
        "rgb(1, 0, 0)",
        "hsv(0, 1, 1)",
    ] {
        let p = frame("", &format!("pset(3, 2, {col})"));
        assert_eq!(at(&p, 3, 2), RED, "{col}");
        assert_eq!(lit(&p), 1, "{col}");
    }
    let p = frame("", "pset(3.9, 2.2, rgb(0, 0, 1, 0.5))");
    assert_eq!(at(&p, 3, 2), 0x8000_00ff);
    // No blending: the color replaces what was there.
    let p = frame("", "pset(0, 0, '#ffffff') pset(0, 0, '#00ff0040')");
    assert_eq!(at(&p, 0, 0), 0x4000_ff00);
}

#[test]
fn pget_returns_rgb_or_with_alpha_a_color_that_round_trips() {
    let mut s = script(
        "",
        "function draw()
           pset(1, 1, rgb(0.2, 0.4, 0.6, 0.8))
           local c = pget(1, 1, true)
           pset(2, 1, c)
           pset(3, 1, pget(1, 1))
           print(c == rgb(0.2, 0.4, 0.6, 0.8), pget(1, 1) == 0x336699, pget(-1, 0), pget(-1, 0, true) == rgb(0, 0, 0, 0))
         end",
    );
    let p = draw(&mut s, 0).unwrap();
    assert_eq!(at(&p, 1, 1), at(&p, 2, 1));
    assert_eq!(at(&p, 1, 1), 0xcc33_6699);
    // Without alpha, the copy is opaque.
    assert_eq!(at(&p, 3, 1), 0xff33_6699);
    assert_eq!(s.take_log(), ["true\ttrue\t0\ttrue"]);
}

#[test]
fn colors_stick_and_cls_does_not() {
    let p = frame(
        "",
        "pset(0, 0) pset(1, 0, '#ff0000') pset(2, 0) cls('#00ff00') pset(3, 0)",
    );
    assert_eq!(at(&p, 3, 0), RED);
    assert_eq!(at(&p, 0, 0), 0xff00_ff00);
    let p = frame("", "color('#ff0000') pset(0, 0)");
    assert_eq!(at(&p, 0, 0), RED);
    let p = frame("", "pset(0, 0)");
    assert_eq!(at(&p, 0, 0), WHITE);
}

#[test]
fn rectangles_include_both_corners() {
    let full = frame("", "rectfill(0, 0, W - 1, H - 1)");
    assert_eq!(lit(&full), (W * H) as usize);
    assert_eq!(lit(&frame("", "rect(3, 2, 3, 2)")), 1);
    assert_eq!(
        ascii(&frame("", "rect(1, 1, 5, 4)"))[..6],
        [
            "................",
            ".#####..........",
            ".#...#..........",
            ".#...#..........",
            ".#####..........",
            "................",
        ]
    );
    // Corners in either order; box is rect by size.
    for (a, b) in [
        ("rect(5, 4, 1, 1)", "rect(1, 1, 5, 4)"),
        ("box(1, 1, 5, 4)", "rect(1, 1, 5, 4)"),
        ("boxfill(1, 1, 5, 4)", "rectfill(1, 1, 5, 4)"),
    ] {
        assert_eq!(ascii(&frame("", a)), ascii(&frame("", b)), "{a}");
    }
    assert_eq!(
        lit(&frame("", "box(1, 1, 0.5, 4) boxfill(1, 1, 3, 0/0)")),
        0
    );
}

#[test]
fn line_endpoints_and_pixel_counts() {
    let p = frame("", "line(0, 0, 10, 0)");
    assert_eq!(lit(&p), 11);
    let p = frame("", "line(2, 1, 9, 5)");
    assert_eq!(lit(&p), 8);
    assert_eq!(at(&p, 2, 1), WHITE);
    assert_eq!(at(&p, 9, 5), WHITE);
    let p = frame("", "line(9, 5, 2, 1)");
    assert_eq!(lit(&p), 8);
    assert_eq!(lit(&frame("", "line(4, 4, 4, 4)")), 1);
}

#[test]
fn circles_are_symmetric_and_centered() {
    for meta in ["origin = 'center'", ""] {
        let (x, y) = if meta.is_empty() { (8, 4) } else { (0, 0) };
        let p = frame(meta, &format!("circfill({x}, {y}, 3)"));
        let rows = ascii(&p);
        // Centered on pixel (8, 4): row 4 and column 8 are the axes.
        for (dy, row) in rows.iter().enumerate() {
            let r: Vec<char> = row.chars().collect();
            for dx in 0..8 {
                assert_eq!(r[8 - dx], r[(8 + dx) % 16], "{meta} row {dy}");
            }
        }
        for dy in 0..4 {
            assert_eq!(rows[4 - dy], rows[4 + dy], "{meta}");
        }
        assert_eq!(rows[4], ".....#######....", "{meta}");
        assert_eq!(rows[1], ".......###......", "{meta}");
    }
    assert_eq!(lit(&frame("", "circfill(4, 4, 0) circ(10, 4, 0)")), 2);
    let ring = frame("", "circ(8, 4, 3)");
    let disk = frame("", "circfill(8, 4, 3)");
    assert!(lit(&ring) < lit(&disk));
    assert_eq!(at(&ring, 8, 4) >> 24, 0);
    assert_eq!(at(&ring, 11, 4), WHITE);
}

#[test]
fn polygons_fill_pixel_centers() {
    let p = frame("", "polyfill({1, 1, 5, 1, 5, 4, 1, 4})");
    assert_eq!(ascii(&p), ascii(&frame("", "rectfill(1, 1, 4, 3)")));
    let p = frame("", "poly({1, 1, 5, 1, 5, 4, 1, 4})");
    assert_eq!(ascii(&p), ascii(&frame("", "rect(1, 1, 5, 4)")));
    assert!(error("", "polyfill({1, 2, 3})").contains("needs x, y pairs"));
}

#[test]
fn wrap_reappears_on_the_opposite_side_and_clip_cuts_off() {
    let wrapped = frame(
        "edges = 'wrap'",
        "rectfill(14, 6, 17, 9) pset(-1, -1, '#ff0000')",
    );
    assert_eq!(
        ascii(&wrapped),
        [
            "##............##",
            "##............##",
            "................",
            "................",
            "................",
            "................",
            "##............##",
            "##............##",
        ]
    );
    assert_eq!(at(&wrapped, 15, 7), RED);
    // Clip is the default.
    let clipped = frame("", "rectfill(14, 6, 17, 9) pset(-1, -1)");
    assert_eq!(lit(&clipped), 4);
    // A circle across the right edge.
    let p = frame("edges = 'wrap'", "circfill(15, 4, 2)");
    assert_eq!(at(&p, 1, 4), WHITE);
    assert_eq!(at(&p, 0, 4), WHITE);
    let p = frame("edges = 'clip'", "circfill(15, 4, 2)");
    assert_eq!(at(&p, 0, 4) >> 24, 0);
}

#[test]
/// Never an error, and never a long loop: a call that looped over its
/// coordinates would hang the test.
fn any_coordinates_are_safe_and_quick() {
    let calls = [
        "pset(X, X)",
        "pget(X, X)",
        "line(X, X, -X, 3)",
        "line(0, 0, X, X)",
        "rect(X, X, -X, -X)",
        "rectfill(X, 0, -X, X)",
        "box(X, X, X, X)",
        "boxfill(0, 0, X, X)",
        "circ(X, X, X)",
        "circ(3, 3, X)",
        "circfill(X, 3, X)",
        "circfill(3, 3, X)",
        "poly({X, X, -X, 0, 0, X})",
        "polyfill({X, X, -X, 0, 0, X})",
        "polyfill({0, 0, X, 0, X, X})",
        "peek(X)",
        "poke(X, X)",
        "poke(3, X)",
        "text('hi', X, X)",
    ];
    for edges in ["wrap", "clip"] {
        for x in [
            "1e300",
            "-1e300",
            "1/0",
            "-1/0",
            "0/0",
            "2^53",
            "-2^53 - 3",
            "1e15",
        ] {
            for call in calls {
                let call = call.replace('X', &format!("({x})"));
                let mut s = script(
                    &format!("edges = '{edges}'"),
                    &format!("function draw() {call} end"),
                );
                draw(&mut s, 0).unwrap_or_else(|e| panic!("{edges} {call}: {e:?}"));
            }
        }
    }
}

#[test]
fn peek_and_poke_count_rows_from_the_top_left() {
    let mut s = script(
        "origin = 'center', edges = 'wrap'",
        "function draw()
           poke(W + 2, 0xff00ff00)
           poke(-1, 0xffff0000)
           print(peek(W + 2) == 0xff00ff00, peek(W * H + W + 2) == 0xff00ff00, peek(5))
         end",
    );
    let p = draw(&mut s, 0).unwrap();
    assert_eq!(at(&p, 2, 1), 0xff00_ff00);
    assert_eq!(at(&p, W - 1, H - 1), RED);
    assert_eq!(s.take_log(), ["true\ttrue\t0"]);
    let mut s = script(
        "edges = 'clip'",
        "function draw() poke(-1, 5) poke(W * H, 5) print(peek(-1), peek(W * H)) end",
    );
    let p = draw(&mut s, 0).unwrap();
    assert_eq!(lit(&p), 0);
    assert_eq!(s.take_log(), ["0\t0"]);
}

#[test]
fn the_buffer_persists_until_cls_or_a_fresh_start() {
    let mut s = script(
        "",
        "function draw() pset(frame, 0) if frame == 3 then cls() end end",
    );
    assert_eq!(lit(&draw(&mut s, 0).unwrap()), 1);
    assert_eq!(lit(&draw(&mut s, 1).unwrap()), 2);
    assert_eq!(lit(&draw(&mut s, 2).unwrap()), 3);
    assert_eq!(lit(&draw(&mut s, 3).unwrap()), 0);
    draw(&mut s, 4).unwrap();
    s.restart().unwrap();
    assert_eq!(lit(&draw(&mut s, 5).unwrap()), 1);
}

#[test]
fn a_redraw_starts_from_the_buffer_before_the_frame() {
    // No `cls()`: each draw adds to the buffer, so a redraw that started
    // from the drawn buffer would apply twice.
    let mut s = script(
        "",
        "params = { x = {0} }
         function draw() pset(frame + params.x, 0) end",
    );
    let mut i = inputs(0, [W, H]);
    i.params.insert("x".into(), ParamValue::Number(0.0));
    s.draw(&i).unwrap();
    i.n = 1;
    i.frame = 1;
    s.update(&i).unwrap();
    let once = s.draw(&i).unwrap().pixels.unwrap();
    assert_eq!(ascii(&once)[0], "##..............");
    // The same frame again, with a param edited: one draw over frame 0's.
    i.params.insert("x".into(), ParamValue::Number(2.0));
    let p = s.draw(&i).unwrap().pixels.unwrap();
    assert_eq!(ascii(&p)[0], "#..#............");
    let p = s.draw(&i).unwrap().pixels.unwrap();
    assert_eq!(ascii(&p)[0], "#..#............");
    // The next frame starts from the latest draw.
    i.n = 2;
    i.frame = 2;
    s.update(&i).unwrap();
    let p = s.draw(&i).unwrap().pixels.unwrap();
    assert_eq!(ascii(&p)[0], "#..##...........");
}

#[test]
fn palette_mode_draws_indices_through_the_palette() {
    let mut s = script(
        "palette = true",
        "function draw()
           if frame == 0 then cls(1) pset(0, 0) pset(1, 0, 12) end
           if frame == 1 then pal(1, '#123456') end
           if frame == 2 then pal() end
           print(pget(0, 0), pget(1, 0), peek(2))
         end",
    );
    let p = draw(&mut s, 0).unwrap();
    assert_eq!(at(&p, 0, 0), WHITE);
    assert_eq!(at(&p, 1, 0), 0xff00_00ff);
    assert_eq!(at(&p, 2, 0), 0xff80_0000);
    // `pal` swaps every pixel of that index at once.
    let p = draw(&mut s, 1).unwrap();
    assert_eq!(at(&p, 2, 0), 0xff12_3456);
    assert_eq!(at(&p, 15, 7), 0xff12_3456);
    let p = draw(&mut s, 2).unwrap();
    assert_eq!(at(&p, 2, 0), 0xff80_0000);
    assert_eq!(s.take_log(), ["15\t12\t1"; 3]);
    // Index 0 is transparent.
    let p = frame("palette = true", "cls() pset(0, 0, 9)");
    assert_eq!(at(&p, 1, 0), 0);
    assert_eq!(at(&p, 0, 0), RED);
}

#[test]
fn default_palette_is_xterms_with_a_transparent_zero() {
    let p = default_palette();
    assert_eq!(p[0], 0);
    assert_eq!(p[1], 0xff80_0000);
    assert_eq!(p[15], 0xffff_ffff);
    assert_eq!(p[16], 0xff00_0000);
    assert_eq!(p[196], 0xffff_0000);
    assert_eq!(p[231], 0xffff_ffff);
    assert_eq!(p[232], 0xff08_0808);
    assert_eq!(p[255], 0xffee_eeee);
}

#[test]
fn errors_name_the_script_line() {
    for (meta, body, says) in [
        (
            "",
            "stroke(2)",
            "test.lua:3: stroke() only works in vector mode",
        ),
        ("", "push()", "test.lua:3: push() only works in vector mode"),
        ("", "pset('a', 1)", "test.lua:3: bad argument #1 to 'pset'"),
        ("", "pset(1, 1, '#nope')", "test.lua:3: bad color \"#nope\""),
        ("", "color()", "test.lua:3: color() needs a color"),
        (
            "",
            "pal(1, 2)",
            "test.lua:3: pal() needs meta.palette = true",
        ),
        (
            "palette = true",
            "pset(1, 1, '#ff0000')",
            "test.lua:3: bad palette index",
        ),
        (
            "palette = true",
            "pset(1, 1, 256)",
            "test.lua:3: bad palette index",
        ),
        (
            "palette = true",
            "pal(300, 1)",
            "test.lua:3: bad palette index 300",
        ),
    ] {
        let e = error(meta, body);
        assert!(e.starts_with(says), "{body}: {e}");
    }
}

#[test]
fn drawing_outside_draw_and_pixel_calls_in_vector_mode_are_errors() {
    let mut s = script("", "function update() pset(1, 1) end function draw() end");
    draw(&mut s, 0).unwrap();
    let e = s.update(&inputs(1, [W, H])).unwrap_err();
    assert!(
        e.message
            .contains("pset() draws, so it can only be called in draw(), not in update()"),
        "{e:?}"
    );
    let mut v = Script::new(1, Options::default());
    v.load("v.lua", "function draw() peek(0) end").unwrap();
    let e = v.draw(&inputs(0, [W, H])).unwrap_err();
    assert!(
        e.message
            .starts_with("v.lua:1: peek() reads the pixel buffer, so it only works in pixel mode"),
        "{e:?}"
    );
}

#[test]
fn scripts_cant_reach_ffi_or_subvert_the_api() {
    // Replacing the globals the API uses changes nothing: it captured them.
    let p = frame(
        "",
        "math.floor = function() return -1e9 end
         math.sqrt = function() return 1e9 end
         string.format = nil
         ffi = { cast = error }
         pset(3, 2) circfill(8, 4, 1)
         print(type(require), type(debug))",
    );
    assert_eq!(at(&p, 3, 2), WHITE);
    assert_eq!(lit(&p), 10);
    // A coroutine started in draw() can't draw after it.
    let mut s = script(
        "",
        "function draw() if not co then co = coroutine.create(function() while true do coroutine.yield() pset(0, 0) end end) coroutine.resume(co) end end
         function update() print(coroutine.resume(co)) end",
    );
    draw(&mut s, 0).unwrap();
    s.update(&inputs(1, [W, H])).unwrap();
    let log = s.take_log().join("");
    assert!(log.starts_with("false\t"), "{log}");
    assert!(log.contains("only be called in draw()"), "{log}");
}

#[test]
fn text_is_crisp_and_inside_its_box() {
    let mut s = Script::new(1, Options::default());
    s.load(
        "t.lua",
        "meta = { mode = 'pixel', resolution = {64, 32} }
         function draw() local w, h = text('Hi', 2, 3, '#ff0000') print(w, h) text_size('Hi') end",
    )
    .unwrap();
    let list = s.draw(&inputs(0, [64, 32])).unwrap();
    let p = list.pixels.unwrap();
    let mut count = 0;
    for y in 0..32 {
        for x in 0..64 {
            let v = at(&p, x, y);
            if v != 0 {
                // No anti-aliasing: every pixel is the full color.
                assert_eq!(v, RED);
                count += 1;
            }
        }
    }
    assert!(count > 20, "{count}");
    let log = s.take_log();
    let wh: Vec<f64> = log[0].split('\t').map(|v| v.parse().unwrap()).collect();
    for y in 0..32 {
        for x in 0..64 {
            if at(&p, x, y) != 0 {
                assert!(x >= 2 && f64::from(x) < 2.0 + wh[0].ceil() + 1.0, "{x}");
                assert!(y >= 3 && f64::from(y) < 3.0 + wh[1], "{y}");
            }
        }
    }
}

#[test]
fn images_copy_their_pixels() {
    let dir = crate::assets::temp_dir("pixel-image");
    let mut img = ::image::RgbaImage::from_pixel(4, 2, ::image::Rgba([0, 0, 255, 255]));
    img.put_pixel(0, 0, ::image::Rgba([255, 0, 0, 255]));
    img.put_pixel(3, 1, ::image::Rgba([0, 255, 0, 100]));
    img.save(dir.join("i.png")).unwrap();
    let mut s = Script::new(1, Options::default());
    s.set_dir(Some(&dir));
    s.load(
        "t.lua",
        &format!(
            "meta = {{ mode = 'pixel', resolution = {{{W}, {H}}}, edges = 'wrap' }}
             local img = load_image('i.png')
             function draw()
               if frame == 0 then image(img, 1, 1) end
               if frame == 1 then cls() image(img, 1, 1, -8, 4) end
               if frame == 2 then cls() image(img:sprite(1, 0, 2, 2), 14, 7) end
             end"
        ),
    )
    .unwrap();
    let p = draw(&mut s, 0).unwrap();
    assert_eq!(at(&p, 1, 1), RED);
    assert_eq!(at(&p, 2, 1), 0xff00_00ff);
    // Less than half opaque: skipped.
    assert_eq!(at(&p, 4, 2), 0);
    assert_eq!(lit(&p), 7);
    // Scaled ×2 and flipped horizontally.
    let p = draw(&mut s, 1).unwrap();
    assert_eq!(at(&p, 7, 1), RED);
    assert_eq!(at(&p, 8, 2), RED);
    assert_eq!(at(&p, 6, 1), 0xff00_00ff);
    assert_eq!(lit(&p), 32 - 4);
    // A sprite, wrapped around the corner.
    let p = draw(&mut s, 2).unwrap();
    assert_eq!(lit(&p), 4);
    assert_eq!(at(&p, 15, 0), 0xff00_00ff);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_frame_is_hashed() {
    let mut s = script("", "function draw() pset(frame, 0) end");
    let (a, b) = (
        s.draw(&inputs(0, [W, H])).unwrap(),
        s.draw(&inputs(1, [W, H])).unwrap(),
    );
    let bytes = |l: &crate::draw::DrawList| {
        let mut out = Vec::new();
        l.write_bytes(&mut out);
        out
    };
    assert_ne!(bytes(&a), bytes(&b));
    assert_eq!(bytes(&a).len(), 1 + 8 + (W * H * 4) as usize);
}

#[test]
fn poke_of_peek_changes_nothing() {
    for (meta, col) in [("", "rgb(0.2, 0.4, 0.6, 0.5)"), ("palette = true", "9")] {
        let mut s = script(
            meta,
            &format!(
                "function draw()
                   if frame == 0 then pset(1, 1, {col})
                   else for i = 0, W * H - 1 do poke(i, peek(i)) end end
                 end"
            ),
        );
        let before = draw(&mut s, 0).unwrap();
        assert_eq!(draw(&mut s, 1).unwrap(), before, "{meta}");
    }
}

#[test]
fn the_default_font_is_inter_at_twelve_and_text_never_shrinks() {
    let mut s = script(
        "",
        "local inter = load_font('Inter')
         function draw()
           local a, b = text_size('Hi')
           font(inter, 12)
           local c, d = text_size('Hi')
           local widths = {}
           for size = 7, 30 do
             font(nil, size)
             widths[#widths + 1] = text_size('Hello')
           end
           local grows = true
           for i = 2, #widths do grows = grows and widths[i] >= widths[i - 1] end
           print(a == c and b == d, grows, widths[#widths] > widths[1] + 40)
         end",
    );
    draw(&mut s, 0).unwrap();
    let log = s.take_log();
    // Hinted widths are whole pixels: one size up can keep a short
    // word's width (it still draws taller), but never narrows it.
    assert_eq!(log[0], "true\ttrue\ttrue", "{log:?}");
}

/// A 64 × 32 pixel-mode frame of `body` in `draw()`, and its log.
fn big(body: &str) -> (Pixels, Vec<String>) {
    let mut s = Script::new(1, Options::default());
    let source = format!(
        "meta = {{ mode = 'pixel', resolution = {{64, 32}} }}\nfunction draw()\n{body}\nend"
    );
    s.load("t.lua", &source).unwrap();
    let list = s.draw(&inputs(0, [64, 32])).unwrap();
    let p = list.pixels.unwrap().as_ref().clone();
    (p, s.take_log())
}

fn numbers(line: &str) -> Vec<f64> {
    line.split('\t').map(|v| v.parse().unwrap()).collect()
}

#[test]
fn text_line_draws_inside_its_box_in_the_sticky_color() {
    let (p, log) = big("print(text_line('Hi 42!', 3, 2, 8, '#ff0000')) pset(0, 0)");
    let wh = numbers(&log[0]);
    // Two letters, a space, two digits and "!", with spacing 1 at size 8.
    assert!(wh[0] > 30.0 && wh[0] < 50.0, "{wh:?}");
    assert_eq!(wh[1], 9.0, "one line: the size plus the line's end pixel");
    let mut count = 0;
    for y in 0..32 {
        for x in 0..64 {
            let v = at(&p, x, y);
            if (x, y) == (0, 0) {
                assert_eq!(v, RED, "the color sticks");
            } else if v != 0 {
                assert_eq!(v, RED);
                assert!(x >= 3 && f64::from(x) < 3.0 + wh[0], "{x}");
                assert!(y >= 2 && f64::from(y) < 2.0 + wh[1], "{y}");
                count += 1;
            }
        }
    }
    assert!(count > 40, "{count}");
}

#[test]
fn text_line_scales_smoothly_and_capitals_are_the_letters() {
    let (_, log) = big("print(text_line('ab', 0, 0, 8), text_line('AB', 0, 0, 8))
         print(text_line('ab', 0, 0, 8.5), text_line('ab', 0, 0, 16))
         print(text_line('ab', 0, 0, 0), text_line('ab', 0, 0, -3))");
    // `print(f(), g())` keeps only f's first result: [w, w, h].
    let a = numbers(&log[0]);
    assert_eq!(a[0], a[1], "capitals draw as the letters");
    let b = numbers(&log[1]);
    assert!(b[0] > a[0], "a half-pixel step is wider: {b:?} vs {a:?}");
    assert!(b[1] > 1.8 * a[0], "{b:?}");
    assert_eq!(numbers(&log[2]), [0.0, 0.0, 0.0]);
    // Nothing drawn at size 0.
    let (p, _) = big("text_line('ab', 0, 0, 0, '#ff0000')");
    assert_eq!(lit(&p), 0);
}

#[test]
fn text_line_breaks_lines_wraps_only_when_asked_and_takes_spacing() {
    let (_, log) = big("print(text_line('ab\\ncd', 0, 0, 4))
         print(text_line('abcdef', 0, 0, 4))
         print(text_line('abcdef', 0, 0, 4, nil, {wrap = 12}))
         print(text_line('abcdef', 0, 0, 4, nil, {spacing = 3, line_spacing = 0}))
         print(text_line('abcdef', 0, 0, 4, nil, {wrap = 12, line_spacing = 0}))
         print(text_line('a\\195\\169b', 0, 0, 4), text_line('a?b', 0, 0, 4))");
    let two = numbers(&log[0]);
    // Two lines: size 4, its end pixel, and the default line spacing 2.
    assert_eq!(two[1], 4.0 + 1.0 + 2.0 + 4.0 + 1.0, "{two:?}");
    let one = numbers(&log[1]);
    assert_eq!(one[1], 5.0, "no wrapping by default");
    let wrapped = numbers(&log[2]);
    assert!(wrapped[0] <= 12.0 && wrapped[1] > 10.0, "{wrapped:?}");
    let spaced = numbers(&log[3]);
    assert_eq!(spaced[0], one[0] + 5.0 * 2.0, "five gaps, each 2 wider");
    let tight = numbers(&log[4]);
    assert!(tight[1] < wrapped[1], "{tight:?}");
    // A character without a glyph (é, two bytes) leaves one gap.
    let gap = numbers(&log[5]);
    // Half the size for the gap, against "?" (3/4 of it, plus a pixel).
    assert_eq!(gap[1] - gap[0], 2.0, "{gap:?}");
}

#[test]
fn text_line_errors() {
    for (body, want) in [
        ("text_line({}, 0, 0)", "string expected, got table"),
        ("text_line('a', 'x', 0)", "bad argument #2 to 'text_line'"),
        (
            "text_line('a', 0, 0, 8, nil, 5)",
            "bad argument #6 to 'text_line'",
        ),
        (
            "text_line('a', 0, 0, 8, nil, {wrap = 'no'})",
            "wrap must be a number",
        ),
        (
            "text_line(string.rep('a', 100001), 0, 0)",
            "the limit is 100000",
        ),
    ] {
        let e = error("", body);
        assert!(e.contains(want), "{body}: {e}");
    }
    let mut v = Script::new(1, Options::default());
    v.load("v.lua", "function draw() text_line('a', 0, 0) end")
        .unwrap();
    let e = v.draw(&inputs(0, [W, H])).unwrap_err();
    assert!(
        e.message
            .contains("text_line() draws with pixel lines, so it only works in pixel mode"),
        "{e:?}"
    );
}

#[test]
fn font_line_sets_and_resets_the_glyphs() {
    // A set with one wide glyph, an uppercase-only one and a UTF-8 one.
    let set = "local set = { a = {{0, 0, 2, 1}}, B = {{0, 0, 0, 1}}, ['○'] = {{0, 0, 1, 1}}, [7] = {{0, 0, 3, 0}} }";
    let mut s = Script::new(1, Options::default());
    let source = format!(
        "meta = {{ mode = 'pixel', resolution = {{64, 32}} }}
         {set}
         function draw()
           print(text_line('a', 0, 0, 4))
           font_line(set)
           set.a = {{{{0, 0, 9, 0}}}} -- changing the table later changes nothing
           print(text_line('a', 0, 0, 4), text_line('A', 0, 0, 4), text_line('b', 0, 0, 4))
           print(text_line('B', 0, 0, 4), text_line('○', 0, 0, 4), text_line('7', 0, 0, 4))
           font_line(nil)
           print(text_line('a', 0, 0, 4))
           font_line(set)
           font_line()
           print(text_line('a', 0, 0, 4))
           if frame == 0 then font_line(set) end
         end"
    );
    s.load("t.lua", &source).unwrap();
    s.draw(&inputs(0, [64, 32])).unwrap();
    let log = s.take_log();
    let bundled = numbers(&log[0])[0];
    // 2 cells wide at size 4: 9 pixels. "A" falls back to "a"; "b" has no
    // glyph (only "B"), so it's a gap of half the size.
    assert_eq!(numbers(&log[1]), [9.0, 9.0, 2.0, 5.0]);
    assert_eq!(
        numbers(&log[2]),
        [1.0, 5.0, 13.0, 5.0],
        "B, ○ and the number key"
    );
    assert_eq!(numbers(&log[3])[0], bundled, "nil resets");
    assert_eq!(numbers(&log[4])[0], bundled, "no argument resets");
    // Each draw() starts with the bundled glyphs.
    s.draw(&inputs(1, [64, 32])).unwrap();
    assert_eq!(numbers(&s.take_log()[0])[0], bundled);
}

#[test]
fn font_line_errors() {
    for (body, want) in [
        ("font_line(5)", "table or nil expected, got number"),
        (
            "font_line({ab = {{0, 0}}})",
            "glyph keys must be single characters, got ab",
        ),
        (
            "font_line({[1.5] = {{0, 0}}})",
            "single characters, got 1.5",
        ),
        ("font_line({a = 1})", "glyph \"a\" must be a list of lines"),
        (
            "font_line({a = {{0}}})",
            "glyph \"a\", line 1 must be a list of x, y pairs",
        ),
        (
            "font_line({a = {{0, 0}, {}}})",
            "line 2 must be a list of x, y pairs",
        ),
        ("font_line({a = {{0, 0/0}}})", "bad coordinate: nan"),
        ("font_line({a = {{0, 'x'}}})", "bad coordinate: x"),
    ] {
        let e = error("", body);
        assert!(e.contains(want), "{body}: {e}");
    }
    let mut v = Script::new(1, Options::default());
    v.load("v.lua", "function draw() font_line() end").unwrap();
    let e = v.draw(&inputs(0, [W, H])).unwrap_err();
    assert!(
        e.message
            .contains("font_line() sets text_line()'s glyphs, so it only works in pixel mode"),
        "{e:?}"
    );
}
