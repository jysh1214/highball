// Drawing: turns the board layout and the pushed state into SVG.
//
// Nothing here decides anything. Geometry comes from the server's `layout`,
// what is where comes from its `state`; this file only draws them. The board
// itself (body, rails, holes) is built once per layout; parts, wires and
// markers are redrawn from scratch on every state push, which at breadboard
// sizes is cheap and keeps the code free of incremental-update bookkeeping.

const SVG_NS = "http://www.w3.org/2000/svg";

/** Pixels per hole pitch (0.1"). */
export const P = 24;
const MARGIN_X = 2;
const MARGIN_Y = 2.2;
/** A hole, drawn as a square of this size, in hole pitches. */
const HOLE = 0.36;
/** How far from its middle, each way, a point is still on a hole itself: as
 * far as it is drawn with the outline it has while it is pointed at. */
const ON_HOLE = 0.23;

export const WIRE_COLORS = {
  red: "#e03131",
  black: "#2b2d31",
  yellow: "#f0b429",
  green: "#2f9e44",
  blue: "#1c7ed6",
  orange: "#f76707",
  white: "#f8f9fa",
  purple: "#9c36b5",
  brown: "#8d5524",
  gray: "#868e96",
};

export const LED_COLORS = {
  red: "#ff3b30",
  green: "#30d158",
  yellow: "#ffd60a",
  blue: "#3b82f6",
  white: "#ffffff",
  orange: "#ff9500",
};

/**
 * Create an SVG element.
 * @param {string} name
 * @param {Record<string, string | number | null | undefined>} [attrs]
 * @param {...(Node | string)} children
 */
export function el(name, attrs = {}, ...children) {
  const node = document.createElementNS(SVG_NS, name);
  for (const [key, value] of Object.entries(attrs)) {
    if (value !== undefined && value !== null) node.setAttribute(key, String(value));
  }
  node.append(...children);
  return node;
}

/** "330Ω", "4.7kΩ", "1MΩ". */
export function formatOhms(ohms) {
  const units = [[1e6, "M"], [1e3, "k"], [1, ""]];
  for (const [scale, prefix] of units) {
    if (ohms >= scale) return `${+(ohms / scale).toPrecision(3)}${prefix}Ω`;
  }
  return `${ohms}Ω`;
}

/** The three color bands of a resistor: two digits and a multiplier. */
export function resistorBands(ohms) {
  const digit = ["#1b1b1b", "#8d5524", "#e03131", "#f76707", "#ffd43b", "#2f9e44", "#1c7ed6", "#9c36b5", "#868e96", "#f8f9fa"];
  let exponent = Math.floor(Math.log10(ohms)) - 1;
  let significant = Math.round(ohms / 10 ** exponent);
  if (significant >= 100) {
    significant = Math.round(significant / 10);
    exponent += 1;
  }
  const multiplier = exponent >= 0 ? digit[Math.min(exponent, 9)] : exponent === -1 ? "#d4a017" : "#c0c0c0";
  return [digit[Math.floor(significant / 10)], digit[significant % 10], multiplier];
}

/**
 * The seven bars and the decimal point of a display digit, centred a little
 * left of (cx, cy) to leave room for the point. Bar a is the top one, then
 * clockwise b c d e f, and g lies across the middle.
 * @param {number} cx
 * @param {number} cy
 * @param {string} segments the lit segments, as the state gives them ("a b g")
 * @param {string} colorName
 * @returns {SVGGElement}
 */
export function drawDigit(cx, cy, segments, colorName) {
  cx -= 0.15 * P;
  const [w, hgt, t, gap] = [1.7 * P, 1.75 * P, 0.36 * P, 0.1 * P];
  const across = (y) => ({ x: cx - w / 2 + gap, y: y - t / 2, width: w - 2 * gap, height: t });
  const upright = (x, y) => ({ x: x - t / 2, y: y + gap, width: t, height: hgt - 2 * gap });
  const bars = {
    a: across(cy - hgt),
    b: upright(cx + w / 2, cy - hgt),
    c: upright(cx + w / 2, cy),
    d: across(cy + hgt),
    e: upright(cx - w / 2, cy),
    f: upright(cx - w / 2, cy - hgt),
    g: across(cy),
  };
  const lit = new Set((segments ?? "").split(" "));
  const color = LED_COLORS[colorName] ?? LED_COLORS.red;
  const digit = el("g");
  for (const [name, bar] of Object.entries(bars)) {
    const on = lit.has(name);
    digit.append(el("rect", { class: `segment ${on ? "on" : "off"}`, ...bar, rx: t / 2, fill: on ? color : null }));
  }
  const point = lit.has("dp");
  digit.append(el("circle", {
    class: `segment ${point ? "on" : "off"}`,
    cx: cx + w / 2 + 0.6 * P,
    cy: cy + hgt,
    r: 0.2 * P,
    fill: point ? color : null,
  }));
  return digit;
}

/** A screen's panel, in hole pitches: the picture, the frame round it, and
 * how far it hangs beyond the edge of the board. */
export const SCREEN = { width: 10, height: 7.5, frame: 0.35, gap: 1.3 };
/** Room a screen needs beyond the edge of the board, in hole pitches. */
const SCREEN_ROOM = SCREEN.height + 2 * SCREEN.frame + SCREEN.gap + 0.9;

/** Whether a screen with pin 1 in `hole` hangs off the top edge of the board. */
export const hangsAbove = (hole) => "ABCDE".includes(hole[0]);

/**
 * An ESP32-DevKitC V4, in hole pitches, from Espressif's drawing of it: the
 * board is 19 by 11 (48.26 mm by 27.94 mm), so it reaches half a pitch
 * beyond its pins all round. What stands on it is measured along the board
 * from the edge at the antenna's end, where pin 1 is, and across it from
 * the middle: the module's antenna, which hangs over that edge (by 6.04 mm,
 * and the module is 18 mm wide), its metal can, the USB socket at the other
 * end, and the two buttons beside that, each between four holes. A press on
 * a button may miss what is drawn of it by a little (`hit`): that is a
 * square of 24 of the window's pixels on a full-size board as small as the
 * page draws one.
 */
const ESP32 = {
  edge: 0.5,
  antenna: { reach: 2.38, half: 3.54 },
  can: { from: 0.4, to: 7.3, half: 3.12 },
  usb: { from: 17.1, to: 19.35, half: 1.5 },
  button: { at: 17, off: 3.5, size: 1.1, hit: 1.35 },
};

/**
 * Where a row of pins would land, for a preview: pin 1 in `pin1`, the rest
 * in the holes to its right.
 * @returns {string[] | null} hole ids in pin order, or null if off the board
 */
export function rowHoles(layout, pin1, pinCount) {
  const col = Number(pin1.slice(1));
  if (!layout.rows.includes(pin1[0]) || !Number.isInteger(col)) return null;
  if (col < 1 || col + pinCount - 1 > layout.cols) return null;
  return Array.from({ length: pinCount }, (_, i) => `${pin1[0]}${col + i}`);
}

/**
 * Where a DIP's pins would land, for drawing a preview while the pointer
 * moves. This mirrors the server's rule but is never used to decide whether
 * a placement is allowed: the server's dry run does that.
 * @returns {string[] | null} hole ids in pin order, or null if off the board
 */
export function dipHoles(layout, pin1, pinCount, width) {
  const rows = layout.rows;
  const row = rows.indexOf(pin1[0]);
  const col = Number(pin1.slice(1));
  if (row < 0 || !Number.isInteger(col)) return null;
  const y = (r) => (r < 5 ? 3 + r : 5 + r);
  const lower = row >= 5;
  const otherY = lower ? y(row) - width : y(row) + width;
  const other = [...rows].findIndex((_, r) => y(r) === otherY);
  if (other < 0 || (other >= 5) === lower) return null;
  const half = pinCount / 2;
  const dir = lower ? 1 : -1;
  const last = col + dir * (half - 1);
  if (Math.min(col, last) < 1 || Math.max(col, last) > layout.cols) return null;
  const holes = [];
  for (let i = 0; i < half; i++) holes.push(`${rows[row]}${col + dir * i}`);
  for (let i = 0; i < half; i++) holes.push(`${rows[other]}${last - dir * i}`);
  return holes;
}

export class BoardView {
  /**
   * @param {SVGSVGElement} svg
   * @param {any} layout the server's `layout` result
   */
  constructor(svg, layout) {
    this.svg = svg;
    this.layout = layout;
    /** @type {Map<string, {id: string, strip: string, x: number, y: number, node: SVGElement}>} */
    this.holes = new Map();
    /** @type {Map<string, string[]>} */
    this.strips = new Map(layout.strips.map((strip) => [strip.id, strip.holes]));
    /** @type {Map<string, any>} hole id → net, from the last state */
    this.netOfHole = new Map();
    /** @type {Set<string>} the holes that hold a lead, from the last state */
    this.occupied = new Set();
    /** @type {Map<string, string>} hole id → the part whose board it is under, where only the end of a wire fits */
    this.under = new Map();
    /** @type {{id: string, x: number, y: number, width: number, height: number}[]} the boards that wires run under, as drawn */
    this.boards = [];
    /** @type {{name: string, x: number, y: number}[]} the buttons on those boards: which it is, and where its middle is */
    this.buttons = [];

    // Rounded, so that floating-point noise (513.5999999999999) does not
    // end up in the viewBox and in exported files.
    const tidy = (value) => Math.round(value * 100) / 100;
    const width = tidy((layout.extent.x_max - layout.extent.x_min + 2 * MARGIN_X) * P);
    const height = tidy((layout.extent.y_max - layout.extent.y_min + 2 * MARGIN_Y) * P);
    this.width = width;
    this.height = height;
    /** Room made beyond the edges, in pixels: above and below for screens,
     * at the ends for the antenna of an ESP32. */
    this.room = { top: 0, bottom: 0, left: 0, right: 0 };
    svg.replaceChildren();
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
    // Scale with the window, but never so small that holes are hard to hit:
    // a full-size board scrolls sideways instead.
    svg.style.maxWidth = `${width * 1.7}px`;
    svg.style.minWidth = `${width * 0.75}px`;

    this.gBoard = el("g", { class: "layer-board" });
    // A board that wires run under (an ESP32's) is drawn in two layers: the
    // board itself under the holes, which so show through it, and what is on
    // it over the wires, so that no wire hides the name of a pin.
    this.gUnder = el("g", { class: "layer-under" });
    this.gHoles = el("g", { class: "layer-holes" });
    this.gParts = el("g", { class: "layer-parts" });
    this.gWires = el("g", { class: "layer-wires" });
    this.gOver = el("g", { class: "layer-over" });
    this.gMarks = el("g", { class: "layer-marks" });
    this.gOverlay = el("g", { class: "layer-overlay" });
    svg.append(this.gBoard, this.gUnder, this.gHoles, this.gParts, this.gWires, this.gOver, this.gMarks, this.gOverlay);

    for (const hole of layout.holes) {
      const x = (hole.x - layout.extent.x_min + MARGIN_X) * P;
      const y = (hole.y - layout.extent.y_min + MARGIN_Y) * P;
      const size = HOLE * P;
      const node = el("rect", {
        class: "hole",
        "data-hole": hole.id,
        x: x - size / 2,
        y: y - size / 2,
        width: size,
        height: size,
        rx: size * 0.22,
      });
      this.holes.set(hole.id, { id: hole.id, strip: hole.strip, x, y, node });
      this.gHoles.append(node);
    }
    this.drawBoard();
  }

  /** Pixel position of a hole. */
  pos(holeId) {
    const hole = this.holes.get(holeId);
    return hole ? { x: hole.x, y: hole.y } : null;
  }

  drawBoard() {
    const { layout } = this;
    const first = (prefix) => this.pos(`${prefix}1`);
    const lastRail = (prefix) => this.pos(`${prefix}${layout.rail_holes}`);
    const lastCol = (row) => this.pos(`${row}${layout.cols}`);

    this.gBoard.append(el("rect", {
      class: "board-body",
      x: 0.5 * P, y: 0.5 * P, width: this.width - P, height: this.height - P, rx: 0.5 * P,
    }));

    // The centre channel that chips straddle.
    const e = first("E");
    const f = first("F");
    this.gBoard.append(el("rect", {
      class: "board-channel",
      x: 0.5 * P, y: e.y + 0.8 * P, width: this.width - P, height: f.y - e.y - 1.6 * P,
    }));

    // Rails: a red line along each + row, a blue one along each - row.
    const rails = [["T+", -0.62, "plus"], ["T-", 0.62, "minus"], ["B+", -0.62, "plus"], ["B-", 0.62, "minus"]];
    for (const [rail, offset, kind] of rails) {
      const a = first(rail);
      const b = lastRail(rail);
      const y = a.y + offset * P;
      this.gBoard.append(el("line", { class: `rail-line ${kind}`, x1: a.x - 0.4 * P, y1: y, x2: b.x + 0.4 * P, y2: y }));
      const sign = kind === "plus" ? "+" : "−";
      for (const x of [a.x - 1.0 * P, b.x + 1.0 * P]) {
        this.gBoard.append(el("text", { class: `rail-sign ${kind}`, x, y: a.y }, sign));
      }
    }

    // Row letters at both ends, column numbers above A and below J.
    for (const row of layout.rows) {
      const a = first(row);
      const b = lastCol(row);
      this.gBoard.append(el("text", { class: "board-label", x: a.x - 0.95 * P, y: a.y }, row));
      this.gBoard.append(el("text", { class: "board-label", x: b.x + 0.95 * P, y: b.y }, row));
    }
    for (let col = 1; col <= layout.cols; col++) {
      if (col !== 1 && col % 5 !== 0) continue;
      const top = this.pos(`A${col}`);
      const bottom = this.pos(`J${col}`);
      this.gBoard.append(el("text", { class: "board-label", x: top.x, y: top.y - 0.78 * P }, String(col)));
      this.gBoard.append(el("text", { class: "board-label", x: bottom.x, y: bottom.y + 0.78 * P }, String(col)));
    }
  }

  /**
   * The hole nearest to a pointer position.
   * @param {{clientX: number, clientY: number}} event
   * @param {number} [reach] maximum distance in hole pitches
   * @param {(id: string) => boolean} [accept] consider only these holes
   * @returns {string | null}
   */
  holeAt(event, reach = Infinity, accept = () => true) {
    return this.nearest(this.toBoard(event), reach, accept);
  }

  /**
   * The hole nearest to a point given in board pixel coordinates.
   * @param {{x: number, y: number}} point
   * @param {number} [reach] maximum distance in hole pitches
   * @param {(id: string) => boolean} [accept] consider only these holes
   * @returns {string | null}
   */
  nearest(point, reach = Infinity, accept = () => true) {
    let best = null;
    let bestDistance = (reach * P) ** 2;
    for (const hole of this.holes.values()) {
      const distance = (hole.x - point.x) ** 2 + (hole.y - point.y) ** 2;
      if (distance <= bestDistance && accept(hole.id)) {
        best = hole.id;
        bestDistance = distance;
      }
    }
    return best;
  }

  /**
   * The hole that a point is on: on the hole itself, not merely nearest to
   * it. Between the holes under a board it is the board that is pointed at.
   * @param {{x: number, y: number}} point in the board's own pixel coordinates
   * @returns {string | null}
   */
  holeOn(point) {
    const hole = this.holes.get(this.nearest(point));
    const off = Math.max(Math.abs(hole.x - point.x), Math.abs(hole.y - point.y));
    return off <= ON_HOLE * P ? hole.id : null;
  }

  /** Pointer position in the board's own pixel coordinates. */
  toBoard(event) {
    const matrix = this.svg.getScreenCTM();
    if (!matrix) return { x: 0, y: 0 };
    const point = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
    return { x: point.x, y: point.y };
  }

  /** Every hole on the same net as `holeId`. */
  netHoles(holeId) {
    const hole = this.holes.get(holeId);
    if (!hole) return [];
    const net = this.netOfHole.get(holeId);
    const strips = net ? net.strips : [hole.strip];
    return strips.flatMap((strip) => this.strips.get(strip) ?? []);
  }

  /**
   * Make room beyond the top and bottom edges of the board for the screens
   * that hang there, and beyond its ends for the antenna of an ESP32 that
   * stands in the first columns or the last. The board itself stays where
   * it is in its own coordinates; the drawing grows around it.
   */
  makeRoom(parts) {
    const screens = parts.filter((part) => part.kind === "screen");
    const room = (above) => (screens.some((part) => hangsAbove(part.at) === above) ? SCREEN_ROOM * P : 0);
    const [top, bottom] = [room(true), room(false)];
    let [left, right] = [0, 0];
    for (const part of parts) {
      const frame = part.kind === "esp32" ? this.esp32Frame(part) : null;
      if (!frame) continue;
      const tip = frame.at(-ESP32.antenna.reach, 0).x;
      left = Math.max(left, Math.round(0.3 * P - tip));
      right = Math.max(right, Math.round(tip - this.width + 0.3 * P));
    }
    if (top === this.room.top && bottom === this.room.bottom && left === this.room.left && right === this.room.right) return;
    this.room = { top, bottom, left, right };
    this.svg.setAttribute("viewBox", `${-left} ${-top} ${this.width + left + right} ${this.height + top + bottom}`);
  }

  /**
   * Redraw everything that depends on the state.
   * @param {any} state
   * @param {{selected: string | null, library: Map<string, any>, shapes?: Record<string, any>, pictures?: Map<string, {url: string}>}} ui
   */
  update(state, ui) {
    this.makeRoom(state.parts);
    // Which holes hold a lead, which are under a board that only the end of
    // a wire goes under, and which net each hole is on.
    const occupied = new Set();
    const under = new Map();
    for (const part of state.parts) {
      if (part.kind === "wire") {
        occupied.add(part.from).add(part.to);
      } else {
        for (const pin of part.pins) occupied.add(pin.hole);
      }
      for (const hole of part.wire_only ?? []) under.set(hole, part.id);
    }
    this.occupied = occupied;
    this.under = under;
    this.netOfHole.clear();
    for (const net of state.nets) {
      for (const strip of net.strips) {
        for (const hole of this.strips.get(strip) ?? []) this.netOfHole.set(hole, net);
      }
    }
    const troubled = new Set(
      state.diagnostics.filter((d) => d.severity === "error").flatMap((d) => d.nets ?? []),
    );
    for (const hole of this.holes.values()) {
      const net = this.netOfHole.get(hole.id);
      const classes = ["hole", occupied.has(hole.id) ? "occupied" : "free"];
      if (under.has(hole.id)) classes.push("under-board");
      if (net && net.level !== "Z") {
        classes.push(`lv-${net.level.toLowerCase()}`);
        if (net.strength === "weak") classes.push("weak");
      }
      if (net && troubled.has(net.name)) classes.push("trouble");
      hole.node.setAttribute("class", classes.join(" "));
    }

    const severity = new Map();
    for (const diagnostic of state.diagnostics) {
      if (diagnostic.severity === "info") continue;
      for (const part of diagnostic.parts ?? []) {
        if (severity.get(part) !== "error") severity.set(part, diagnostic.severity);
      }
    }

    const parts = [];
    const wires = [];
    const unders = [];
    const overs = [];
    this.boards = [];
    this.buttons = [];
    // Chips first, so that the smaller parts are drawn over them.
    const big = (part) => ["chip", "seven_segment", "computer", "raspberry_pi", "screen"].includes(part.kind);
    const ordered = [...state.parts].sort((a, b) => big(b) - big(a));
    for (const part of ordered) {
      const node = this.drawPart(part, ui);
      if (!node) continue;
      node.dataset.part = part.id;
      node.classList.add(part.kind === "wire" ? "wire" : "part", `kind-${part.kind}`);
      if (part.id === ui.selected) node.classList.add("selected");
      if (severity.has(part.id)) node.classList.add(`diag-${severity.get(part.id)}`);
      // A board that wires run under has a layer under the holes as well,
      // and what is drawn of it as a part goes over the wires.
      const board = this.drawUnder(part);
      if (board) unders.push(board);
      (part.kind === "wire" ? wires : board ? overs : parts).push(node);
    }
    this.gUnder.replaceChildren(...unders);
    this.gParts.replaceChildren(...parts);
    this.gWires.replaceChildren(...wires);
    this.gOver.replaceChildren(...overs);

    const marks = [];
    for (const driver of state.drivers) {
      const label = driver.kind === "clock" ? "clk" : driver.value;
      marks.push(this.drawMark(driver.hole, label, `driver lv-${driver.value.toLowerCase()}`));
    }
    for (const probe of state.probes) {
      marks.push(this.drawMark(probe.hole, probe.name, "probe", -1));
    }
    this.gMarks.replaceChildren(...marks.filter(Boolean));
  }

  drawPart(part, ui) {
    switch (part.kind) {
      case "wire": return this.drawWire(part);
      case "chip": return this.drawChip(part);
      case "computer": return this.drawComputer(part);
      case "raspberry_pi": return this.drawPi(part);
      case "esp32": return this.drawEsp32(part, ui.shapes?.esp32);
      case "screen": return this.drawScreen(part, ui.pictures?.get(part.id));
      case "seven_segment": return this.drawDisplay(part);
      case "resistor": return this.drawResistor(part);
      case "led": return this.drawLed(part);
      case "button":
      case "switch": return this.drawButton(part);
      case "power": return this.drawPower(part);
      default: return null;
    }
  }

  /** What is drawn of a part under the holes: the board of an ESP32. Where
   * it lies is kept (`boards`), for `boardAt`. */
  drawUnder(part) {
    if (part.kind !== "esp32") return null;
    const frame = this.esp32Frame(part);
    if (!frame) return null;
    this.boards.push({ id: part.id, ...frame.board });
    return el("rect", { class: "esp32-board", ...frame.board, rx: 3 });
  }

  /**
   * The board that a point of the drawing is on, by its id, if wires run
   * under that board. In Wire mode such a board lets a press through to
   * the holes under it; this says that the press was on the board as well.
   * @param {{x: number, y: number}} point in the board's own pixel coordinates
   * @returns {string | null}
   */
  boardAt(point) {
    const inside = (box) => point.x >= box.x && point.x <= box.x + box.width && point.y >= box.y && point.y <= box.y + box.height;
    return this.boards.find(inside)?.id ?? null;
  }

  /**
   * Which of the two buttons on an ESP32's board a point is on, by the name
   * that the `press` command has for it. (A button is over the corners of
   * the four holes it is between: ask for the hole first, see `holeOn`.)
   * @param {{x: number, y: number}} point in the board's own pixel coordinates
   * @returns {string | null}
   */
  buttonAt(point) {
    const reach = (ESP32.button.hit / 2) * P;
    const near = ({ x, y }) => Math.max(Math.abs(point.x - x), Math.abs(point.y - y)) <= reach;
    return this.buttons.find(near)?.name ?? null;
  }

  drawWire(part) {
    const a = this.pos(part.from);
    const b = this.pos(part.to);
    if (!a || !b) return null;
    const color = WIRE_COLORS[part.color] ?? WIRE_COLORS.gray;
    const line = { x1: a.x, y1: a.y, x2: b.x, y2: b.y };
    const g = el("g", {},
      el("line", { class: "wire-edge", ...line }),
      el("line", { class: "wire-core", stroke: color, ...line }),
    );
    for (const end of [a, b]) g.append(el("circle", { class: "wire-end", cx: end.x, cy: end.y, r: 0.2 * P, fill: color }));
    g.append(el("title", {}, `${part.id}: ${part.from} – ${part.to}`));
    return g;
  }

  drawChip(part) {
    const points = part.pins.map((pin) => this.pos(pin.hole));
    if (points.some((point) => !point)) return null;
    const xs = points.map((point) => point.x);
    const ys = points.map((point) => point.y);
    const [left, right] = [Math.min(...xs), Math.max(...xs)];
    const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
    const g = el("g");

    // Legs, from the body edge down into each hole.
    for (const [index, point] of points.entries()) {
      const upper = point.y === top;
      const pin = part.pins[index];
      const leg = el("rect", {
        class: `chip-leg lv-${pin.level.toLowerCase()}`,
        x: point.x - 0.16 * P,
        y: upper ? point.y - 0.2 * P : point.y - 0.34 * P,
        width: 0.32 * P,
        height: 0.54 * P,
        rx: 2,
      });
      leg.append(el("title", {}, `${part.id}.${pin.n} ${pin.name} (${pin.hole}): ${pin.level}`));
      g.append(leg);
    }

    const body = { x: left - 0.48 * P, y: top + 0.3 * P, width: right - left + 0.96 * P, height: bottom - top - 0.6 * P };
    g.append(el("rect", { class: "body chip-body", ...body, rx: 3 }));

    // The notch and the dot mark the end where pin 1 is.
    const pin1 = points[0];
    const notchLeft = pin1.x === left;
    const notchX = notchLeft ? body.x : body.x + body.width;
    const middle = body.y + body.height / 2;
    const sweep = notchLeft ? 1 : 0;
    g.append(el("path", {
      class: "chip-notch",
      d: `M ${notchX} ${middle - 0.28 * P} A ${0.28 * P} ${0.28 * P} 0 0 ${sweep} ${notchX} ${middle + 0.28 * P} Z`,
    }));
    g.append(el("circle", {
      class: "chip-dot",
      cx: pin1.x,
      cy: pin1.y === top ? body.y + 0.28 * P : body.y + body.height - 0.28 * P,
      r: 0.1 * P,
    }));

    const centre = body.x + body.width / 2;
    g.append(el("text", { class: "chip-name", x: centre, y: middle - 0.08 * P }, part.chip));
    g.append(el("text", { class: "chip-id", x: centre, y: middle + 0.62 * P }, part.id));
    if (part.state && !part.state.powered) g.classList.add("unpowered");
    return g;
  }

  /**
   * A Raspberry Pi, as much of it as is on the board: the forty pins of its
   * header, brought there by a ribbon, each named as the Pi names it (a
   * general-purpose pin by its GPIO number). A lamp is lit while it runs.
   */
  drawPi(part) {
    const points = part.pins.map((pin) => this.pos(pin.hole));
    if (points.some((point) => !point)) return null;
    const xs = points.map((point) => point.x);
    const ys = points.map((point) => point.y);
    const [left, right] = [Math.min(...xs), Math.max(...xs)];
    const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
    const g = el("g");
    const body = { x: left - 0.48 * P, y: top - 0.3 * P, width: right - left + 0.96 * P, height: bottom - top + 0.6 * P };
    g.append(el("rect", { class: "body pi-body", ...body, rx: 4 }));

    for (const [index, point] of points.entries()) {
      const pin = part.pins[index];
      const upper = point.y === top;
      const pad = el("circle", { class: `computer-pin chip-leg lv-${pin.level.toLowerCase()}`, cx: point.x, cy: point.y, r: 0.2 * P });
      pad.append(el("title", {}, `${part.id}.${pin.n} ${pin.name} (${pin.hole}): ${pin.level}`));
      // GPIO17 is written 17; of the grounds and supplies, what they are.
      const name = pin.name.replace(/^GPIO/, "").replace(/_\d+$/, "");
      const kind = /^\d+$/.test(name) ? "gpio" : name === "GND" ? "ground" : "other";
      g.append(pad, el("text", { class: `computer-pin-name pi-pin-name ${kind}`, x: point.x, y: point.y + (upper ? 0.62 : -0.62) * P }, name));
    }

    const centre = { x: body.x + body.width / 2, y: body.y + body.height / 2 };
    g.append(
      el("text", { class: "chip-name pi-name", x: centre.x, y: centre.y - 0.12 * P }, "Raspberry Pi 4"),
      el("text", { class: "chip-id", x: centre.x, y: centre.y + 0.5 * P }, part.id),
      el("text", { class: "computer-legend", x: body.x + 2.4 * P, y: centre.y }, "pins by GPIO number"),
    );
    // The end where pin 1 is.
    const pin1 = points[0];
    g.append(el("circle", { class: "computer-mark", cx: pin1.x === left ? body.x + 0.3 * P : body.x + body.width - 0.3 * P, cy: centre.y, r: 0.13 * P }));

    const status = part.state?.status ?? "ready";
    g.append(
      el("circle", { class: `computer-lamp ${status}`, cx: body.x + body.width - 1.5 * P, cy: centre.y - 0.25 * P, r: 0.2 * P }),
      el("text", { class: "computer-legend", x: body.x + body.width - 1.5 * P, y: centre.y + 0.4 * P }, status),
    );
    g.append(el("title", {}, `${part.id}: Raspberry Pi 4, ${status}${part.state?.message ? ` (${part.state.message})` : ""}. Double-click for the console`));
    return g;
  }

  /**
   * Where the board of an ESP32 lies, in pixels, and a way to places on it:
   * `at(along, across)` is so many hole pitches along the board from its
   * edge at the antenna's end, and across it from its middle towards the
   * row that pin 1 is in. A board that is turned round is the same board:
   * what is on it turns with it.
   */
  esp32Frame(part) {
    const points = part.pins.map((pin) => this.pos(pin.hole));
    if (points.some((point) => !point)) return null;
    const xs = points.map((point) => point.x);
    const ys = points.map((point) => point.y);
    const [left, right] = [Math.min(...xs), Math.max(...xs)];
    const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
    const edge = ESP32.edge * P;
    const board = { x: left - edge, y: top - edge, width: right - left + 2 * edge, height: bottom - top + 2 * edge };
    const forward = points[0].x === left ? 1 : -1;
    const down = points[0].y === bottom ? 1 : -1;
    const origin = { x: forward === 1 ? board.x : board.x + board.width, y: board.y + board.height / 2 };
    // (Rounded, as the drawing's own size is: see the constructor.)
    const tidy = (value) => Math.round(value * 100) / 100;
    const at = (along, across) => ({ x: tidy(origin.x + forward * along * P), y: tidy(origin.y + down * across * P) });
    /** The rectangle from one such place to another. */
    const box = (from, to) => {
      const [a, b] = [at(...from), at(...to)];
      return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), width: tidy(Math.abs(b.x - a.x)), height: tidy(Math.abs(b.y - a.y)) };
    };
    // The middle of the centre channel, where there is no hole to cover:
    // half a pitch to one side of the board's own middle.
    const channel = (this.pos("E1").y + this.pos("F1").y) / 2;
    return { points, board, at, box, top, channel };
  }

  /**
   * An ESP32-DevKitC: a black board on two rows of nineteen pins, with the
   * module's metal can and its antenna at the end where pin 1 is, the USB
   * socket at the other, and the EN and Boot buttons beside that. Every pin
   * has beside it what is printed beside it on the real board.
   *
   * The board stands over the holes between its rows of pins, and wires run
   * under it. So it is drawn to be seen through: the board itself lies
   * under the holes (`drawUnder`), and what is drawn here lies over the
   * wires, each piece no more solid than lets a wire under it be followed.
   * @param {any} part
   * @param {{title: string, pins: {label: string}[]} | undefined} shape the library's entry for the kind
   */
  drawEsp32(part, shape) {
    const frame = this.esp32Frame(part);
    if (!frame) return null;
    const { points, board, at, box, top, channel } = frame;
    const { antenna, can, usb, button } = ESP32;
    const g = el("g");
    g.append(el("rect", { class: "body esp32-body", ...board, rx: 3 }));

    // The module: its own small board hangs over the edge with the antenna
    // on it, a trace that runs to and fro; the rest is under the can.
    const [near, far] = [-0.85, -1.95];
    const trace = [[0, 3], [far, 3]];
    for (let across = 2; across >= -3; across--) {
      const side = trace[trace.length - 1][0];
      trace.push([side, across], [side === far ? near : far, across]);
    }
    const path = trace.map((place) => at(...place)).map(({ x, y }) => `${x} ${y}`).join(" L ");
    g.append(
      el("g", { class: "esp32-overhang" },
        el("rect", { class: "esp32-antenna", ...box([-antenna.reach, -antenna.half], [0, antenna.half]), rx: 2 }),
        el("path", { class: "esp32-antenna-trace", d: `M ${path}` })),
      el("rect", { class: "esp32-can", ...box([can.from, -can.half], [can.to, can.half]), rx: 3 }),
    );
    const middle = (from, to) => (at(from, 0).x + at(to, 0).x) / 2;
    g.append(
      el("text", { class: "chip-name esp32-can-name", x: middle(can.from, can.to), y: channel - 0.42 * P }, "ESP32-WROOM-32E"),
      el("text", { class: "chip-id esp32-id", x: middle(can.from, can.to), y: channel + 0.42 * P }, part.id),
    );

    g.append(
      el("rect", { class: "esp32-usb", ...box([usb.from, -usb.half], [usb.to, usb.half]), rx: 2 }),
      el("text", { class: "esp32-usb-name", x: middle(usb.from, usb.to), y: channel }, "USB"),
    );
    // The two buttons, EN on the side of pin 1. Each is an element of its
    // own, to be found by its name, and its cap sits lower while it is held,
    // as a push button's does. Where they are is kept, for `buttonAt`.
    for (const [name, printed, side] of [["en", "EN", 1], ["boot", "Boot", -1]]) {
      const centre = at(button.at, side * button.off);
      const size = button.size * P;
      const held = Boolean(part.state?.buttons?.[name]);
      this.buttons.push({ name, ...centre });
      g.append(el("g", { class: "esp32-button", "data-button": name },
        el("rect", { class: "esp32-button-body", x: centre.x - size / 2, y: centre.y - size / 2, width: size, height: size, rx: 3 }),
        el("circle", { class: `esp32-button-cap ${held ? "down" : "up"}`, cx: centre.x, cy: centre.y, r: held ? 0.25 * P : 0.3 * P }),
        el("text", { class: "esp32-button-name", ...at(button.at - 1, side * button.off) }, printed),
        el("title", {}, `${part.id}: ${printed} button, ${held ? "held" : "released"}`)));
    }

    // Between the can and the socket: what board it is, and the lamp.
    const status = part.state?.status ?? "blank";
    const lamp = at(14.5, 0).x;
    g.append(
      el("text", { class: "computer-legend esp32-legend", x: at(10.9, 0).x, y: channel }, shape?.title ?? "ESP32"),
      el("circle", { class: `computer-lamp ${status}`, cx: lamp, cy: channel - 0.3 * P, r: 0.2 * P }),
      el("text", { class: "computer-legend esp32-legend", x: lamp, y: channel + 0.42 * P }, status),
    );

    for (const [index, point] of points.entries()) {
      const pin = part.pins[index];
      const upper = point.y === top;
      const level = `lv-${pin.level.toLowerCase()}`;
      // Pin 1 has a square pad, as it has on a circuit board.
      const pad = index === 0
        ? el("rect", { class: `computer-pin chip-leg esp32-pin-1 ${level}`, x: point.x - 0.2 * P, y: point.y - 0.2 * P, width: 0.4 * P, height: 0.4 * P, rx: 1 })
        : el("circle", { class: `computer-pin chip-leg ${level}`, cx: point.x, cy: point.y, r: 0.2 * P });
      pad.append(el("title", {}, `${part.id}.${pin.n} ${pin.name} (${pin.hole}): ${pin.level}`));
      // What is printed beside the pin: 34 for GPIO34, VP for GPIO36. It
      // goes between the pin and the first hole under the board.
      const printed = shape?.pins[index]?.label ?? pin.name.replace(/^GPIO/, "").replace(/_\d+$/, "");
      const kind = /^\d+$/.test(printed) ? "gpio" : printed === "GND" ? "ground" : "other";
      g.append(pad, el("text", { class: `computer-pin-name esp32-pin-name ${kind}`, x: point.x, y: point.y + (upper ? 0.52 : -0.52) * P }, printed));
    }

    // Pin 1 has a dot in the corner of the board beside it as well.
    const corner = at(0.17, 5.33);
    g.append(el("circle", { class: "computer-mark", cx: corner.x, cy: corner.y, r: 0.09 * P }));

    g.append(el("title", {}, `${part.id}: ${shape?.title ?? "ESP32"}, ${status}${part.state?.message ? ` (${part.state.message})` : ""}. Double-click for the console`));
    return g;
  }

  /**
   * A computer module: a small circuit board on two rows of pins, with the
   * processor in the middle, every pin named along the edges, and a lamp
   * that is lit while it runs.
   */
  drawComputer(part) {
    const points = part.pins.map((pin) => this.pos(pin.hole));
    if (points.some((point) => !point)) return null;
    const xs = points.map((point) => point.x);
    const ys = points.map((point) => point.y);
    const [left, right] = [Math.min(...xs), Math.max(...xs)];
    const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
    const g = el("g");
    const body = { x: left - 0.48 * P, y: top - 0.3 * P, width: right - left + 0.96 * P, height: bottom - top + 0.6 * P };
    g.append(el("rect", { class: "body computer-body", ...body, rx: 4 }));

    for (const [index, point] of points.entries()) {
      const pin = part.pins[index];
      const upper = point.y === top;
      const pad = el("circle", { class: `computer-pin chip-leg lv-${pin.level.toLowerCase()}`, cx: point.x, cy: point.y, r: 0.2 * P });
      pad.append(el("title", {}, `${part.id}.${pin.n} ${pin.name} (${pin.hole}): ${pin.level}`));
      // The name of each pin, just inside its pad. GP7 is written 7.
      const name = pin.name.replace(/^GP/, "").replace("VIDEO", "VID");
      const kind = /^\d+$/.test(name) ? "gpio" : "other";
      g.append(pad, el("text", { class: `computer-pin-name ${kind}`, x: point.x, y: point.y + (upper ? 0.62 : -0.62) * P }, name));
    }

    const centre = { x: body.x + body.width / 2, y: body.y + body.height / 2 };
    const chip = 1.9 * P;
    g.append(
      el("rect", { class: "computer-chip", x: centre.x - chip / 2, y: centre.y - chip / 2, width: chip, height: chip, rx: 2 }),
      el("text", { class: "chip-name", x: centre.x, y: centre.y - 0.12 * P }, "RV64"),
      el("text", { class: "chip-id", x: centre.x, y: centre.y + 0.5 * P }, part.id),
      el("text", { class: "computer-legend", x: body.x + 1.7 * P, y: centre.y }, "GP0 – GP15"),
    );
    // The end where pin 1 is.
    const pin1 = points[0];
    g.append(el("circle", { class: "computer-mark", cx: pin1.x === left ? body.x + 0.3 * P : body.x + body.width - 0.3 * P, cy: centre.y, r: 0.13 * P }));

    const status = part.state?.status ?? "off";
    g.append(
      el("circle", { class: `computer-lamp ${status}`, cx: body.x + body.width - 1.5 * P, cy: centre.y - 0.25 * P, r: 0.2 * P }),
      el("text", { class: "computer-legend", x: body.x + body.width - 1.5 * P, y: centre.y + 0.4 * P }, status),
    );
    if (!part.state?.on) g.classList.add("unpowered");
    g.append(el("title", {}, `${part.id}: computer, ${status}${part.state?.message ? ` (${part.state.message})` : ""}`));
    return g;
  }

  /**
   * A screen: three pins in the board, and the panel on a short ribbon
   * beyond the nearer edge, where it covers nothing.
   * @param {any} part
   * @param {{url: string} | undefined} picture what it shows, if anything
   */
  drawScreen(part, picture) {
    const points = part.pins.map((pin) => this.pos(pin.hole));
    if (points.some((point) => !point)) return null;
    const above = hangsAbove(part.pins[0].hole);
    const frame = SCREEN.frame * P;
    const [width, height] = [SCREEN.width * P, SCREEN.height * P];
    const middle = points[1].x;
    // Kept within the width of the board, whatever column the pins are in.
    const centre = Math.min(Math.max(middle, 0.5 * P + frame + width / 2), this.width - 0.5 * P - frame - width / 2);
    // The edge of the panel that faces the board.
    const near = above ? 0.5 * P - SCREEN.gap * P : this.height - 0.5 * P + SCREEN.gap * P;
    const top = above ? near - height - 2 * frame : near;
    const g = el("g");

    const ribbon = ["#e03131", "#2b2d31", "#f0b429"];
    for (const [index, point] of points.entries()) {
      const pin = part.pins[index];
      const x = centre + (index - 1) * 0.42 * P;
      g.append(el("path", {
        class: "screen-ribbon",
        stroke: ribbon[index],
        d: `M ${point.x} ${point.y} C ${point.x} ${(point.y + near) / 2}, ${x} ${(point.y + near) / 2}, ${x} ${near}`,
      }));
      const leg = el("circle", { class: `chip-leg lv-${pin.level.toLowerCase()}`, cx: point.x, cy: point.y, r: 0.2 * P });
      leg.append(el("title", {}, `${part.id}.${pin.n} ${pin.name} (${pin.hole}): ${pin.level}`));
      g.append(leg);
    }
    const first = points[0];
    g.append(el("rect", {
      class: "body screen-header",
      x: first.x - 0.42 * P, y: first.y - 0.42 * P, width: points[2].x - first.x + 0.84 * P, height: 0.84 * P, rx: 3,
    }));
    for (const [index, point] of points.entries()) {
      g.append(el("circle", { class: "screen-header-pin", cx: point.x, cy: point.y, r: 0.13 * P }));
      g.append(el("text", { class: "screen-pin-name", x: point.x, y: point.y + (above ? 0.78 : -0.78) * P }, part.pins[index].name));
    }

    const panel = el("g", { class: "screen-panel" });
    const glass = { x: centre - width / 2, y: top + frame, width, height };
    panel.append(
      el("rect", { class: "body screen-frame", x: glass.x - frame, y: top, width: width + 2 * frame, height: height + 2 * frame, rx: 6 }),
      el("rect", { class: "screen-glass", ...glass }),
    );
    const powered = Boolean(part.state?.powered);
    const source = part.state?.source ?? null;
    if (picture && source) {
      panel.append(el("image", { class: "screen-picture", ...glass, href: picture.url, preserveAspectRatio: "none" }));
    } else {
      const words = !powered ? "no power" : source ? "" : "no signal";
      panel.append(el("text", { class: "screen-words", x: centre, y: glass.y + height / 2 }, words));
    }
    panel.append(
      el("circle", { class: `screen-lamp ${powered ? "on" : "off"}`, cx: glass.x + width - 0.1 * P, cy: above ? top + frame / 2 : top + height + 1.5 * frame, r: 0.09 * P }),
      el("text", { class: "screen-name", x: glass.x + 0.2 * P, y: above ? top + frame / 2 : top + height + 1.5 * frame }, part.id),
    );
    g.append(panel);
    const what = !powered ? "no power" : source ? `showing ${source}` : "no signal";
    g.append(el("title", {}, `${part.id}: screen, ${what}. Double-click for the console`));
    return g;
  }

  /** A seven-segment display: a body like a wide chip, with the digit on it. */
  drawDisplay(part) {
    const points = part.pins.map((pin) => this.pos(pin.hole));
    if (points.some((point) => !point)) return null;
    const xs = points.map((point) => point.x);
    const ys = points.map((point) => point.y);
    const [left, right] = [Math.min(...xs), Math.max(...xs)];
    const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
    const g = el("g");
    for (const [index, point] of points.entries()) {
      const pin = part.pins[index];
      const leg = el("rect", {
        class: "chip-leg",
        x: point.x - 0.16 * P,
        y: point.y === top ? point.y - 0.2 * P : point.y - 0.34 * P,
        width: 0.32 * P,
        height: 0.54 * P,
        rx: 2,
      });
      leg.append(el("title", {}, `${part.id}.${pin.n} ${pin.name} (${pin.hole})`));
      g.append(leg);
    }
    const body = { x: left - 0.48 * P, y: top + 0.3 * P, width: right - left + 0.96 * P, height: bottom - top - 0.6 * P };
    g.append(el("rect", { class: "body display-body", ...body, rx: 4 }));

    // The digit. Pin 1 is bottom left when the part is the right way up.
    const centre = { x: body.x + body.width / 2, y: body.y + body.height / 2 };
    const digit = drawDigit(centre.x, centre.y, part.state?.segments, part.color);
    if (points[0].y === top) digit.setAttribute("transform", `rotate(180 ${centre.x} ${centre.y})`);
    g.append(digit);
    if (part.state?.overcurrent) g.classList.add("overcurrent");
    const shows = part.state?.shows;
    g.append(el("title", {}, `${part.id}: ${shows ? `shows ${shows}` : shows === "" ? "blank" : "not a digit"}`));
    return g;
  }

  /**
   * The frame shared by two-lead parts: the two leads as one line, and a
   * group at the midpoint, turned to lie along the leads, to draw the body in.
   * `turn` maps the angle of the leads to the angle the body is drawn at.
   */
  twoLead(part, holeA, holeB, turn = (angle) => angle) {
    const a = this.pos(holeA);
    const b = this.pos(holeB);
    if (!a || !b) return null;
    const length = Math.hypot(b.x - a.x, b.y - a.y);
    const angle = (Math.atan2(b.y - a.y, b.x - a.x) * 180) / Math.PI;
    const g = el("g", {},
      el("line", { class: "lead", x1: a.x, y1: a.y, x2: b.x, y2: b.y }),
      el("circle", { class: "lead-end", cx: a.x, cy: a.y, r: 0.14 * P }),
      el("circle", { class: "lead-end", cx: b.x, cy: b.y, r: 0.14 * P }),
    );
    const body = el("g", { transform: `translate(${(a.x + b.x) / 2} ${(a.y + b.y) / 2}) rotate(${turn(angle)})` });
    g.append(body);
    return { g, body, length, a, b };
  }

  drawResistor(part) {
    const frame = this.twoLead(part, part.a, part.b);
    if (!frame) return null;
    const length = Math.min(1.7 * P, frame.length * 0.72);
    const height = 0.56 * P;
    frame.body.append(el("rect", { class: "body resistor-body", x: -length / 2, y: -height / 2, width: length, height, rx: height / 2.4 }));
    const bands = resistorBands(part.ohms);
    bands.forEach((color, index) => {
      const x = -length / 2 + length * (0.24 + index * 0.2);
      frame.body.append(el("rect", { x: x - length * 0.045, y: -height / 2, width: length * 0.09, height, fill: color }));
    });
    frame.g.append(el("title", {}, `${part.id}: ${formatOhms(part.ohms)} (${part.a} – ${part.b})`));
    return frame.g;
  }

  drawLed(part) {
    const frame = this.twoLead(part, part.anode, part.cathode);
    if (!frame) return null;
    const color = LED_COLORS[part.color] ?? LED_COLORS.red;
    const lit = Boolean(part.state?.lit);
    const radius = 0.46 * P;
    if (lit) frame.body.append(el("circle", { class: "led-glow", r: radius * 2.6, fill: color }));
    frame.body.append(el("circle", { class: `body led-dome ${lit ? "lit" : "off"}`, r: radius, fill: color }));
    // The flat edge of the case is on the cathode side; "+" marks the anode.
    frame.body.append(el("line", { class: "led-flat", x1: radius * 0.86, y1: -radius * 0.62, x2: radius * 0.86, y2: radius * 0.62 }));
    frame.g.append(el("text", { class: "polarity", x: frame.a.x, y: frame.a.y - 0.5 * P }, "+"));
    if (part.state?.overcurrent) frame.g.classList.add("overcurrent");
    frame.g.append(el("title", {}, `${part.id}: ${lit ? "on" : "off"} (anode ${part.anode}, cathode ${part.cathode})`));
    return frame.g;
  }

  /**
   * A push button, and a toggle switch too: both are drawn as a square body
   * with a round cap that sits lower while the contact is closed. The
   * difference is in how they behave: a button springs back when it is let
   * go, a switch stays down until it is clicked again.
   */
  drawButton(part) {
    // A square body looks tidier upright than turned to follow its leads.
    const frame = this.twoLead(part, part.a, part.b, () => 0);
    if (!frame) return null;
    const closed = Boolean(part.state?.closed);
    const size = 0.98 * P;
    frame.body.append(el("rect", { class: "body button-body", x: -size / 2, y: -size / 2, width: size, height: size, rx: 3 }));
    frame.body.append(el("circle", { class: `button-cap ${closed ? "down" : "up"}`, r: closed ? 0.27 * P : 0.32 * P }));
    const what = part.kind === "switch"
      ? `toggle switch, ${closed ? "closed" : "open"}`
      : `push button, ${closed ? "held" : "released"}`;
    frame.g.append(el("title", {}, `${part.id}: ${what}`));
    return frame.g;
  }

  drawPower(part) {
    const vcc = this.pos(part.vcc);
    const gnd = this.pos(part.gnd);
    if (!vcc || !gnd) return null;
    const g = el("g", {}, el("line", { class: "power-link", x1: vcc.x, y1: vcc.y, x2: gnd.x, y2: gnd.y }));
    g.append(el("circle", { class: "body power-terminal plus", cx: vcc.x, cy: vcc.y, r: 0.36 * P }));
    g.append(el("circle", { class: "body power-terminal minus", cx: gnd.x, cy: gnd.y, r: 0.36 * P }));
    // One tag, by the + terminal, on the side facing away from ground.
    const away = vcc.y <= gnd.y ? -1 : 1;
    g.append(el("text", { class: "power-label", x: vcc.x, y: vcc.y + away * 0.95 * P }, `+${part.volts} V`));
    g.append(el("title", {}, `${part.id}: ${part.volts} V supply (red ring +, black ring ground)`));
    return g;
  }

  /** A small flag next to a hole: a signal driver or a probe. */
  drawMark(holeId, label, className, side = 1) {
    const point = this.pos(holeId);
    if (!point) return null;
    const width = Math.max(0.7 * P, label.length * 0.3 * P + 0.3 * P);
    const tip = { x: point.x + side * 0.55 * P, y: point.y - 0.75 * P };
    const g = el("g", { class: `mark ${className}` },
      el("line", { x1: point.x, y1: point.y, x2: tip.x, y2: tip.y }),
      el("rect", { x: tip.x - width / 2, y: tip.y - 0.56 * P, width, height: 0.56 * P, rx: 3 }),
      el("text", { x: tip.x, y: tip.y - 0.27 * P }, label),
    );
    return g;
  }

  /** Mark the holes of one net (or clear the marks with `null`). */
  highlightNet(holeId) {
    for (const node of this.gHoles.querySelectorAll(".same-net")) node.classList.remove("same-net");
    if (!holeId) return;
    for (const id of this.netHoles(holeId)) this.holes.get(id)?.node.classList.add("same-net");
  }

  /**
   * Draw the preview of a part being placed or moved, or of a wire being
   * drawn; `null` clears it. For a board that wires run under, `under` is
   * the holes it would stand over, as the server's dry run names them.
   * @param {null | {kind: string, holes: string[], valid: boolean, to?: {x: number, y: number}, under?: string[]}} ghost
   */
  drawGhost(ghost) {
    this.gOverlay.replaceChildren();
    if (!ghost) return;
    const points = ghost.holes.map((hole) => this.pos(hole)).filter(Boolean);
    if (points.length === 0) return;
    const g = el("g", { class: `ghost ${ghost.valid ? "valid" : "invalid"}` });
    if (ghost.kind === "row") {
      // A row of pins: the strip of plastic they stand in.
      g.append(el("rect", {
        class: "ghost-body",
        x: points[0].x - 0.42 * P,
        y: points[0].y - 0.42 * P,
        width: points[points.length - 1].x - points[0].x + 0.84 * P,
        height: 0.84 * P,
        rx: 3,
      }));
    } else if (ghost.kind === "chip" && points.length > 2) {
      const xs = points.map((point) => point.x);
      const ys = points.map((point) => point.y);
      g.append(el("rect", {
        class: "ghost-body",
        x: Math.min(...xs) - 0.48 * P,
        y: Math.min(...ys) + 0.3 * P,
        width: Math.max(...xs) - Math.min(...xs) + 0.96 * P,
        height: Math.max(...ys) - Math.min(...ys) - 0.6 * P,
        rx: 3,
      }));
    } else if (ghost.kind === "board" && points.length > 2) {
      // An ESP32's board: over its own pins, with the antenna beyond the
      // end where pin 1 is, and the holes under it left open for wires.
      const xs = points.map((point) => point.x);
      const ys = points.map((point) => point.y);
      const [left, right] = [Math.min(...xs), Math.max(...xs)];
      const [top, bottom] = [Math.min(...ys), Math.max(...ys)];
      const edge = ESP32.edge * P;
      const [length, half] = [ESP32.antenna.reach * P, ESP32.antenna.half * P];
      const body = { x: left - edge, y: top - edge, width: right - left + 2 * edge, height: bottom - top + 2 * edge };
      const antenna = {
        x: points[0].x === left ? left - edge - length : right + edge,
        y: (top + bottom) / 2 - half,
        width: length,
        height: 2 * half,
      };
      g.append(
        el("rect", { class: "ghost-body", ...body, rx: 3 }),
        el("rect", { class: "ghost-body ghost-overhang", ...antenna, rx: 2 }),
      );
      // Until the server has said which holes those are, they are taken to
      // be all that either of the two is over, if only in part, but for
      // those of the pins.
      const reach = (HOLE / 2) * P;
      const isOver = (box, { x, y }) =>
        x + reach > box.x && x - reach < box.x + box.width && y + reach > box.y && y - reach < box.y + box.height;
      const covered = () => [...this.holes.values()]
        .filter((hole) => (isOver(body, hole) || isOver(antenna, hole)) && !ghost.holes.includes(hole.id))
        .map((hole) => hole.id);
      for (const point of (ghost.under ?? covered()).map((hole) => this.pos(hole)).filter(Boolean)) {
        g.append(el("rect", { class: "ghost-open", x: point.x - 0.3 * P, y: point.y - 0.3 * P, width: 0.6 * P, height: 0.6 * P, rx: 3 }));
      }
    } else {
      const end = points[1] ?? ghost.to;
      if (end) g.append(el("line", { class: "ghost-line", x1: points[0].x, y1: points[0].y, x2: end.x, y2: end.y }));
    }
    for (const point of points) g.append(el("circle", { class: "ghost-pin", cx: point.x, cy: point.y, r: 0.24 * P }));
    this.gOverlay.append(g);
  }
}
