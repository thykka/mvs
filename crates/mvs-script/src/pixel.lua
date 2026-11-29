-- Pixel mode's drawing API (features/script-drawing.md → Pixel mode).
--
-- Runs once per Lua state, before the script, as the chunk "[mvs]".
-- Every shared drawing call becomes a function that draws into the pixel
-- buffer while a pixel-mode draw() runs, and calls the vector-mode version
-- (`V`) otherwise. The vector version raises the phase error outside
-- draw(), so pixel drawing can only happen between `begin` and `finish`,
-- which is also the only time the buffer's pointer is used.
--
-- Safety: everything this code calls is captured as a local here, before
-- any script runs, so a script can't redirect it by replacing globals. Each
-- write's index is checked to lie inside the buffer, whatever the
-- coordinates (NaN, infinite, huge). Loops count from 0 to a bound no larger
-- than the buffer, never from a coordinate: past 2^53, adding 1 to a float
-- doesn't change it, so `for y = 1e300, 1e300 + 5` would never end.

local ffi, V, raise, argb, ptext, pimage, reset_palette, line_font = ...
local cast, fill = ffi.cast, ffi.fill
local floor, sqrt, abs = math.floor, math.sqrt, math.abs
local type, tostring, format = type, tostring, string.format
local byte, lower, sub = string.byte, string.lower, string.sub
local INF = math.huge
local TAG = 4294967296 -- 2^32: rgb() and hsv() mark alpha-carrying colors with it
local OPAQUE = 4278190080 -- 0xff000000
local MAX_POINTS = 100000

local pixel = false -- a pixel-mode draw() is running
local buf -- uint32_t*: the colors, or the palette in palette mode
local idx -- uint8_t*: the indices, in palette mode
local W, H, N = 1, 1, 1
local wrap = false
local palette = false
local ox, oy = 0, 0
local cur = 0 -- the current color: packed 0xAARRGGBB, or an index
-- text_line()'s glyphs and their widths: the bundled set, or font_line()'s.
local lf_glyphs, lf_widths, bundled_widths = line_font, nil, nil

local function begin(ptr, w, h, pal, wraps, x, y)
  pixel = false
  palette = pal
  if pal then
    buf = cast("uint32_t*", ptr)
    idx = cast("uint8_t*", buf + 256)
  else
    buf = cast("uint32_t*", ptr)
    idx = nil
  end
  W, H, N = w, h, w * h
  wrap = wraps
  ox, oy = x, y
  cur = pal and 15 or 4294967295
  lf_glyphs, lf_widths = line_font, bundled_widths
  pixel = true
end

local function finish()
  pixel = false
  buf, idx = nil, nil
end

local function finite(v)
  return v > -INF and v < INF
end

local function num(v, name, i)
  if type(v) ~= "number" then
    raise(format("bad argument #%d to '%s' (number expected, got %s)", i, name, type(v)))
  end
  return v
end

-- A coordinate: rounded down, in buffer pixels from the top-left.
local function cx(v, name, i)
  return floor(num(v, name, i)) + ox
end
local function cy(v, name, i)
  return floor(num(v, name, i)) + oy
end

local function store(i, c)
  if palette then
    idx[i] = c
  else
    buf[i] = c
  end
end

-- One pixel at whole buffer coordinates.
local function put(x, y, c)
  if wrap then
    x = x % W
    y = y % H
  end
  if x >= 0 and x < W and y >= 0 and y < H then
    store(y * W + x, c)
  end
end

-- Pixels x0…x1 (x0 <= x1) of row y.
local function hspan(x0, x1, y, c)
  if wrap then
    y = y % H
    if not (y >= 0 and y < H) then
      return
    end
    local len = x1 - x0 + 1
    if len >= W then
      x0, len = 0, W
    else
      x0 = x0 % W
      if not (x0 >= 0 and x0 < W and len >= 1) then
        return
      end
    end
    local row = y * W
    for i = 0, len - 1 do
      local x = x0 + i
      if x >= W then
        x = x - W
      end
      store(row + x, c)
    end
  else
    if not (y >= 0 and y < H) then
      return
    end
    if x0 < 0 then
      x0 = 0
    end
    if x1 > W - 1 then
      x1 = W - 1
    end
    local row = y * W
    for x = x0, x1 do
      store(row + x, c)
    end
  end
end

-- Pixels y0…y1 (y0 <= y1) of column x.
local function vspan(x, y0, y1, c)
  if wrap then
    if y1 - y0 + 1 >= H then
      y0, y1 = 0, H - 1
    end
  else
    if y0 < 0 then
      y0 = 0
    end
    if y1 > H - 1 then
      y1 = H - 1
    end
  end
  for i = 0, y1 - y0 do
    put(x, y0 + i, c)
  end
end

-- Rows y0…y1 (y0 <= y1) of the columns x0…x1.
local function fillbox(x0, y0, x1, y1, c)
  if wrap then
    if y1 - y0 + 1 >= H then
      y0 = y1 - H + 1
    end
  else
    if y0 < 0 then
      y0 = 0
    end
    if y1 > H - 1 then
      y1 = H - 1
    end
  end
  for i = 0, y1 - y0 do
    hspan(x0, x1, y0 + i, c)
  end
end

-- A color as packed 0xAARRGGBB.
local function to_argb(c)
  if type(c) == "number" and c >= 0 and c < 16777216 and c == floor(c) then
    return OPAQUE + c
  end
  return argb(c)
end

-- A color argument as stored in the buffer, without making it current.
local function value(c)
  if palette then
    if type(c) == "number" and c >= 0 and c < 256 and c == floor(c) then
      return c
    end
    raise(format("bad palette index %s: palette mode takes whole numbers 0…255", tostring(c)))
  end
  return to_argb(c)
end

-- A drawing call's color: the current one, or `c`, which becomes current.
local function col(c)
  if c ~= nil then
    cur = value(c)
  end
  return cur
end

-- The line's pixel steps i0…i1 whose coordinate p + i·s lands within
-- [-1, L] (a pixel's margin; `put` checks each pixel exactly).
local function clip_steps(i0, i1, p, s, L)
  if s == 0 then
    if p < -1 or p > L then
      return 1, 0
    end
    return i0, i1
  end
  local a, b = (-1 - p) / s, (L - p) / s
  if a > b then
    a, b = b, a
  end
  a, b = floor(a), floor(b) + 1
  if a > i0 then
    i0 = a
  end
  if b < i1 then
    i1 = b
  end
  return i0, i1
end

local function draw_line(x0, y0, x1, y1, c)
  local dx, dy = x1 - x0, y1 - y0
  local n = abs(dx) > abs(dy) and abs(dx) or abs(dy)
  if n == 0 then
    put(x0, y0, c)
    return
  end
  local i0, i1 = 0, n
  if wrap then
    -- A line longer than the buffer has pixels draws its first N steps.
    if i1 > N then
      i1 = N
    end
  else
    i0, i1 = clip_steps(i0, i1, x0, dx / n, W)
    i0, i1 = clip_steps(i0, i1, y0, dy / n, H)
  end
  -- Clipped, at most a pixel per step along the longer axis lands inside.
  local count = i1 - i0
  local most = wrap and N or 2 * (W + H) + 4
  if count > most then
    count = most
  end
  local n2 = 2 * n
  for k = 0, count do
    local i = i0 + k
    put(x0 + floor((2 * i * dx + n) / n2), y0 + floor((2 * i * dy + n) / n2), c)
  end
end

local function all_finite(a, b, c, d)
  return finite(a) and finite(b) and (c == nil or finite(c)) and (d == nil or finite(d))
end

-- A polygon's points as buffer coordinates.
local function points(t, name)
  if type(t) ~= "table" then
    raise(format("bad argument #1 to '%s' (table expected, got %s)", name, type(t)))
  end
  local n = #t
  if n % 2 ~= 0 then
    raise(format("%s() needs x, y pairs, got %d numbers", name, n))
  end
  if n / 2 > MAX_POINTS then
    raise(format("%s() got %d points (the limit is %d)", name, n / 2, MAX_POINTS))
  end
  local xs, ys = {}, {}
  for i = 1, n do
    local v = t[i]
    if type(v) ~= "number" then
      raise(format("%s() needs numbers, got a %s at index %d", name, type(v), i))
    end
  end
  for i = 1, n / 2 do
    xs[i], ys[i] = floor(t[2 * i - 1]) + ox, floor(t[2 * i]) + oy
  end
  return xs, ys
end

local api = {}

function api.cls(c)
  if not pixel then
    return V.cls(c)
  end
  local v = c == nil and 0 or value(c)
  if palette then
    fill(idx, N, v)
  elseif v == 0 then
    fill(buf, N * 4, 0)
  else
    for i = 0, N - 1 do
      buf[i] = v
    end
  end
end

function api.color(c)
  if not pixel then
    return V.color(c)
  end
  if c == nil then
    raise("color() needs a color")
  end
  col(c)
end

function api.pset(x, y, c)
  if not pixel then
    return V.pset(x, y, c)
  end
  x, y = cx(x, "pset", 1), cy(y, "pset", 2)
  put(x, y, col(c))
end

-- The color as 0xrrggbb, or with `alpha`, as rgb() returns it (so it
-- round-trips through pset); the index in palette mode. Outside the buffer
-- (clip): 0, or transparent.
function api.pget(x, y, alpha)
  if not pixel then
    return V.pget(x, y, alpha)
  end
  x, y = cx(x, "pget", 1), cy(y, "pget", 2)
  if wrap then
    x, y = x % W, y % H
  end
  local inside = x >= 0 and x < W and y >= 0 and y < H
  if palette then
    return inside and idx[y * W + x] or 0
  end
  if not inside then
    return alpha and TAG or 0
  end
  local v = buf[y * W + x]
  local rgb = v % 16777216
  if alpha then
    return TAG + rgb * 256 + (v - rgb) / 16777216
  end
  return rgb
end

function api.peek(i)
  if not pixel then
    return V.peek(i)
  end
  i = floor(num(i, "peek", 1))
  if wrap then
    i = i % N
  end
  if not (i >= 0 and i < N) then
    return 0
  end
  if palette then
    return idx[i]
  end
  return buf[i]
end

function api.poke(i, v)
  if not pixel then
    return V.poke(i, v)
  end
  i = floor(num(i, "poke", 1))
  v = floor(num(v, "poke", 2))
  local m = palette and 256 or TAG
  v = v % m
  if not (v >= 0 and v < m) then
    v = 0
  end
  if wrap then
    i = i % N
  end
  if i >= 0 and i < N then
    store(i, v)
  end
end

function api.pal(i, c)
  if not pixel then
    return V.pal(i, c)
  end
  if not palette then
    raise("pal() needs meta.palette = true")
  end
  if i == nil and c == nil then
    reset_palette()
    return
  end
  if not (type(i) == "number" and i >= 0 and i < 256 and i == floor(i)) then
    raise(format("bad palette index %s: expected a whole number 0…255", tostring(i)))
  end
  if c == nil then
    raise("pal(i, col) needs a color")
  end
  buf[i] = to_argb(c)
end

function api.line(x0, y0, x1, y1, c)
  if not pixel then
    return V.line(x0, y0, x1, y1, c)
  end
  x0, y0 = cx(x0, "line", 1), cy(y0, "line", 2)
  x1, y1 = cx(x1, "line", 3), cy(y1, "line", 4)
  c = col(c)
  if all_finite(x0, y0, x1, y1) then
    draw_line(x0, y0, x1, y1, c)
  end
end

-- `rect` and `rectfill` with sorted corners; `fill` or an outline.
local function rect(x0, y0, x1, y1, c, filled)
  if not all_finite(x0, y0, x1, y1) then
    return
  end
  if x0 > x1 then
    x0, x1 = x1, x0
  end
  if y0 > y1 then
    y0, y1 = y1, y0
  end
  if filled or x1 - x0 < 2 or y1 - y0 < 2 then
    fillbox(x0, y0, x1, y1, c)
  else
    hspan(x0, x1, y0, c)
    hspan(x0, x1, y1, c)
    vspan(x0, y0 + 1, y1 - 1, c)
    vspan(x1, y0 + 1, y1 - 1, c)
  end
end

function api.rect(x0, y0, x1, y1, c)
  if not pixel then
    return V.rect(x0, y0, x1, y1, c)
  end
  x0, y0 = cx(x0, "rect", 1), cy(y0, "rect", 2)
  x1, y1 = cx(x1, "rect", 3), cy(y1, "rect", 4)
  rect(x0, y0, x1, y1, col(c), false)
end

function api.rectfill(x0, y0, x1, y1, c)
  if not pixel then
    return V.rectfill(x0, y0, x1, y1, c)
  end
  x0, y0 = cx(x0, "rectfill", 1), cy(y0, "rectfill", 2)
  x1, y1 = cx(x1, "rectfill", 3), cy(y1, "rectfill", 4)
  rect(x0, y0, x1, y1, col(c), true)
end

-- `box` and `boxfill`: `w` and `h` count pixels; below 1 draws nothing.
local function box(name, x, y, w, h, c, filled)
  x, y = cx(x, name, 1), cy(y, name, 2)
  w, h = num(w, name, 3), num(h, name, 4)
  c = col(c)
  if w >= 1 and h >= 1 then
    rect(x, y, x + floor(w) - 1, y + floor(h) - 1, c, filled)
  end
end

function api.box(x, y, w, h, c)
  if not pixel then
    return V.box(x, y, w, h, c)
  end
  box("box", x, y, w, h, c, false)
end

function api.boxfill(x, y, w, h, c)
  if not pixel then
    return V.boxfill(x, y, w, h, c)
  end
  box("boxfill", x, y, w, h, c, true)
end

-- The rows of a circle of radius r (whole, finite or not) around row y
-- that can land in the buffer: the offsets from y, as `d0, d1` to loop
-- over, or with `full`, every buffer row once (a wrapped circle taller than
-- the buffer).
local function circle_rows(y, r)
  if wrap then
    if 2 * r + 1 > H then
      return 0, H - 1, true
    end
    return -r, r, false
  end
  local a, b = y - r, y + r
  if a < 0 then
    a = 0
  end
  if b > H - 1 then
    b = H - 1
  end
  return a - y, b - y, false
end

-- In a wrapped circle taller than the buffer, buffer row `yb` takes its
-- widest span: the circle row nearest the center that wraps onto it.
local function nearest_row(yb, y)
  local dy = (yb - y) % H
  if dy > H / 2 then
    dy = dy - H
  end
  return dy
end

-- A pixel (dx, dy) from the center is inside radius r when
-- dx² + dy² <= r² + r, i.e. its distance is below r + ½.
function api.circfill(x, y, r, c)
  if not pixel then
    return V.circfill(x, y, r, c)
  end
  x, y = cx(x, "circfill", 1), cy(y, "circfill", 2)
  r = floor(abs(num(r, "circfill", 3)))
  c = col(c)
  if not all_finite(x, y) or r ~= r then
    return
  end
  local rr = r * r + r
  local d0, d1, full = circle_rows(y, r)
  for k = 0, d1 - d0 do
    local dy, row = d0 + k, nil
    if full then
      row = dy
      dy = nearest_row(row, y)
    else
      row = y + dy
    end
    local hw = floor(sqrt(rr - dy * dy))
    if hw >= 0 then
      hspan(x - hw, x + hw, row, c)
    end
  end
end

-- The ring between radius r − ½ and r + ½.
function api.circ(x, y, r, c)
  if not pixel then
    return V.circ(x, y, r, c)
  end
  x, y = cx(x, "circ", 1), cy(y, "circ", 2)
  r = floor(abs(num(r, "circ", 3)))
  c = col(c)
  if not all_finite(x, y) or r ~= r then
    return
  end
  if r == 0 then
    put(x, y, c)
    return
  end
  if wrap and r > 2 * (W + H) then
    -- A wrapped ring far larger than the buffer is drawn at this radius.
    r = 2 * (W + H)
  end
  local outer, inner = r * r + r, r * r - r
  local d0, d1 = -r, r
  if not wrap then
    d0, d1 = circle_rows(y, r)
  end
  for k = 0, d1 - d0 do
    local dy = d0 + k
    local o = floor(sqrt(outer - dy * dy))
    local q = inner - dy * dy
    if q < 0 then
      hspan(x - o, x + o, y + dy, c)
    else
      local i = floor(sqrt(q))
      hspan(x - o, x - i - 1, y + dy, c)
      hspan(x + i + 1, x + o, y + dy, c)
    end
  end
end

function api.poly(t, c)
  if not pixel then
    return V.poly(t, c)
  end
  local xs, ys = points(t, "poly")
  c = col(c)
  local n = #xs
  for i = 1, n do
    local j = i % n + 1
    if all_finite(xs[i], ys[i], xs[j], ys[j]) then
      draw_line(xs[i], ys[i], xs[j], ys[j], c)
    end
  end
end

-- Nonzero fill: a pixel is inside when its center is.
function api.polyfill(t, c)
  if not pixel then
    return V.polyfill(t, c)
  end
  local xs, ys = points(t, "polyfill")
  c = col(c)
  local n = #xs
  if n < 3 then
    return
  end
  local miny, maxy = INF, -INF
  for i = 1, n do
    if not all_finite(xs[i], ys[i]) then
      return
    end
    if ys[i] < miny then
      miny = ys[i]
    end
    if ys[i] > maxy then
      maxy = ys[i]
    end
  end
  -- Rows whose centers (y + ½) lie within [miny, maxy).
  local y0, y1 = miny, maxy - 1
  if wrap then
    -- A polygon taller than the buffer draws its last H rows.
    if y1 - y0 + 1 > H then
      y0 = y1 - H + 1
    end
  else
    if y0 < 0 then
      y0 = 0
    end
    if y1 > H - 1 then
      y1 = H - 1
    end
  end
  local xc, wc = {}, {}
  for row = 0, y1 - y0 do
    local y = y0 + row
    local yc = y + 0.5
    local k = 0
    for i = 1, n do
      local j = i % n + 1
      local ya, yb = ys[i], ys[j]
      if (ya <= yc and yc < yb) or (yb <= yc and yc < ya) then
        local xa = xs[i]
        local x = xa + (yc - ya) * (xs[j] - xa) / (yb - ya)
        local w = ya < yb and 1 or -1
        -- Insertion by x.
        local m = k
        while m > 0 and xc[m] > x do
          xc[m + 1], wc[m + 1] = xc[m], wc[m]
          m = m - 1
        end
        xc[m + 1], wc[m + 1] = x, w
        k = k + 1
      end
    end
    local winding = 0
    for m = 1, k - 1 do
      winding = winding + wc[m]
      if winding ~= 0 then
        -- Pixels whose centers lie in [xc[m], xc[m + 1]).
        local a = floor(xc[m] + 0.5)
        local b = floor(xc[m + 1] + 0.5) - 1
        if a <= b then
          hspan(a, b, y, c)
        end
      end
    end
  end
end

function api.text(s, x, y, c)
  if not pixel then
    return V.text(s, x, y, c)
  end
  num(x, "text", 2)
  num(y, "text", 3)
  c = col(c)
  return ptext(s, floor(x) + ox, floor(y) + oy, c)
end

function api.image(img, x, y, w, h)
  if not pixel then
    return V.image(img, x, y, w, h)
  end
  num(x, "image", 2)
  num(y, "image", 3)
  return pimage(img, floor(x) + ox, floor(y) + oy, w, h)
end

-- text_line(): the line font (line_font.lua, or a set font_line() gave),
-- drawn with lines, so it scales smoothly to any size. Glyphs are keyed by
-- one character (a UTF-8 sequence); each glyph's width, the rightmost x of
-- its points in cells, is worked out when the set is.
local MAX_TEXT_BYTES = 100000
local MAX_GLYPHS = 4096

-- The byte length of the UTF-8 sequence starting with byte `b` (a stray
-- continuation byte counts as one).
local function seq_len(b)
  if b < 192 then
    return 1
  elseif b < 224 then
    return 2
  elseif b < 240 then
    return 3
  end
  return 4
end

local function widths_of(glyphs)
  local widths = {}
  for ch, glyph in pairs(glyphs) do
    local w = 0
    for _, pts in ipairs(glyph) do
      for p = 1, #pts, 2 do
        if pts[p] > w then
          w = pts[p]
        end
      end
    end
    widths[ch] = w
  end
  return widths
end
bundled_widths = widths_of(line_font)

-- font_line(glyphs): a checked copy of a glyph set, so changing the table
-- later changes nothing.
local function glyph_set(t)
  local copy, count = {}, 0
  for k, glyph in pairs(t) do
    if type(k) == "number" then
      k = tostring(k)
    end
    if type(k) ~= "string" or #k == 0 or #k ~= seq_len(byte(k, 1)) then
      raise(format("font_line(): glyph keys must be single characters, got %s", tostring(k)))
    end
    if type(glyph) ~= "table" then
      raise(format("font_line(): glyph %q must be a list of lines, got a %s", k, type(glyph)))
    end
    local g = {}
    for i = 1, #glyph do
      local pts = glyph[i]
      if type(pts) ~= "table" or #pts == 0 or #pts % 2 ~= 0 then
        raise(format("font_line(): glyph %q, line %d must be a list of x, y pairs", k, i))
      end
      local line = {}
      for j = 1, #pts do
        local v = pts[j]
        if type(v) ~= "number" or not finite(v) then
          raise(format("font_line(): glyph %q, line %d has a bad coordinate: %s", k, i, tostring(v)))
        end
        line[j] = v
      end
      g[i] = line
    end
    count = count + 1
    if count > MAX_GLYPHS then
      raise(format("font_line(): at most %d glyphs", MAX_GLYPHS))
    end
    copy[k] = g
  end
  return copy
end

function api.font_line(t)
  if not pixel then
    return V.font_line(t)
  end
  if t == nil then
    lf_glyphs, lf_widths = line_font, bundled_widths
    return
  end
  if type(t) ~= "table" then
    raise(format("bad argument #1 to 'font_line' (table or nil expected, got %s)", type(t)))
  end
  lf_glyphs = glyph_set(t)
  lf_widths = widths_of(lf_glyphs)
end

local function opt_num(opts, key)
  local v = opts[key]
  if v ~= nil and (type(v) ~= "number" or not finite(v)) then
    raise(format("text_line(): %s must be a number, got %s", key, tostring(v)))
  end
  return v
end

-- Draws one glyph with its cell's top-left at buffer pixel (gx, gy).
local function draw_glyph(glyph, gx, gy, size, c)
  for _, pts in ipairs(glyph) do
    local x0, y0 = floor(gx + size * pts[1]), floor(gy + size * pts[2])
    for p = 3, #pts, 2 do
      local x1, y1 = floor(gx + size * pts[p]), floor(gy + size * pts[p + 1])
      if all_finite(x0, y0, x1, y1) then
        draw_line(x0, y0, x1, y1, c)
      end
      x0, y0 = x1, y1
    end
  end
end

function api.text_line(s, x, y, size, c, opts)
  if not pixel then
    return V.text_line(s, x, y, size, c, opts)
  end
  if type(s) == "number" then
    s = tostring(s)
  elseif type(s) ~= "string" then
    raise(format("bad argument #1 to 'text_line' (string expected, got %s)", type(s)))
  end
  if #s > MAX_TEXT_BYTES then
    raise(format("text_line() got %d bytes of text (the limit is %d)", #s, MAX_TEXT_BYTES))
  end
  num(x, "text_line", 2)
  num(y, "text_line", 3)
  if size == nil then
    size = 8
  else
    num(size, "text_line", 4)
  end
  c = col(c)
  local spacing, leading, wrap_at
  if opts ~= nil then
    if type(opts) ~= "table" then
      raise(format("bad argument #6 to 'text_line' (table expected, got %s)", type(opts)))
    end
    spacing = opt_num(opts, "spacing")
    leading = opt_num(opts, "line_spacing")
    wrap_at = opt_num(opts, "wrap")
  end
  if not (size > 0 and finite(size)) then
    return 0, 0
  end
  if spacing == nil then
    spacing = size / 8 > 1 and size / 8 or 1
  end
  if leading == nil then
    leading = size / 2 > 2 and size / 2 or 2
  end
  local glyphs, widths = lf_glyphs, lf_widths
  local pitch = size + 1 + leading
  local gap = size / 2 -- a character without a glyph
  local bx, by = x + ox, y + oy -- the text's top-left in buffer pixels
  local px, line = 0, 0 -- the pen, from the top-left
  local w = 0
  local i, n = 1, #s
  while i <= n do
    local b = byte(s, i)
    local len = seq_len(b)
    local ch = sub(s, i, i + len - 1)
    i = i + len
    if b == 10 then
      px, line = 0, line + 1
    else
      -- The character, else its lowercase (the bundled set has only that).
      local glyph = glyphs[ch]
      if glyph == nil then
        ch = lower(ch)
        glyph = glyphs[ch]
      end
      local advance = glyph and size * widths[ch] + 1 or gap
      if wrap_at and px > 0 and px + advance > wrap_at then
        px, line = 0, line + 1
      end
      if glyph then
        draw_glyph(glyph, bx + px, by + line * pitch, size, c)
      end
      if px + advance > w then
        w = px + advance
      end
      px = px + advance + spacing
    end
  end
  return w, line * pitch + size + 1
end

-- Vector-only calls raise an error in pixel mode.
for _, name in ipairs({
  "stroke", "blend", "fade", "push", "pop", "translate", "rotate", "scale",
  "transform", "get_transform",
}) do
  local vector = V[name]
  local message = name .. "() only works in vector mode"
  api[name] = function(...)
    if pixel then
      raise(message)
    end
    return vector(...)
  end
end

return api, begin, finish
