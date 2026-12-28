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

    // Rounded, so that floating-point noise (513.5999999999999) does not
    // end up in the viewBox and in exported files.
    const tidy = (value) => Math.round(value * 100) / 100;
    const width = tidy((layout.extent.x_max - layout.extent.x_min + 2 * MARGIN_X) * P);
    const height = tidy((layout.extent.y_max - layout.extent.y_min + 2 * MARGIN_Y) * P);
    this.width = width;
    this.height = height;
    /** Room made beyond the top and bottom edges, for screens, in pixels. */
    this.room = { top: 0, bottom: 0 };
    svg.replaceChildren();
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
    // Scale with the window, but never so small that holes are hard to hit:
    // a full-size board scrolls sideways instead.
    svg.style.maxWidth = `${width * 1.7}px`;
    svg.style.minWidth = `${width * 0.75}px`;

    this.gBoard = el("g", { class: "layer-board" });
    this.gHoles = el("g", { class: "layer-holes" });
    this.gParts = el("g", { class: "layer-parts" });
    this.gWires = el("g", { class: "layer-wires" });
    this.gMarks = el("g", { class: "layer-marks" });
    this.gOverlay = el("g", { class: "layer-overlay" });
    svg.append(this.gBoard, this.gHoles, this.gParts, this.gWires, this.gMarks, this.gOverlay);

    for (const hole of layout.holes) {
      const x = (hole.x - layout.extent.x_min + MARGIN_X) * P;
      const y = (hole.y - layout.extent.y_min + MARGIN_Y) * P;
      const size = 0.36 * P;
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
   * that hang there. The board itself stays where it is in its own
   * coordinates; the drawing grows around it.
   */
  makeRoom(parts) {
    const screens = parts.filter((part) => part.kind === "screen");
    const room = (above) => (screens.some((part) => hangsAbove(part.at) === above) ? SCREEN_ROOM * P : 0);
    const [top, bottom] = [room(true), room(false)];
    if (top === this.room.top && bottom === this.room.bottom) return;
    this.room = { top, bottom };
    this.svg.setAttribute("viewBox", `0 ${-top} ${this.width} ${this.height + top + bottom}`);
  }

  /**
   * Redraw everything that depends on the state.
   * @param {any} state
   * @param {{selected: string | null, library: Map<string, any>, pictures?: Map<string, {url: string}>}} ui
   */
  update(state, ui) {
    this.makeRoom(state.parts);
    // Which holes hold a lead, and which net each hole is on.
    const occupied = new Set();
    for (const part of state.parts) {
      if (part.kind === "wire") {
        occupied.add(part.from).add(part.to);
      } else {
        for (const pin of part.pins) occupied.add(pin.hole);
      }
    }
    this.occupied = occupied;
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
      (part.kind === "wire" ? wires : parts).push(node);
    }
    this.gParts.replaceChildren(...parts);
    this.gWires.replaceChildren(...wires);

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
   * drawn; `null` clears it.
   * @param {null | {kind: string, holes: string[], valid: boolean, to?: {x: number, y: number}}} ghost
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
    } else {
      const end = points[1] ?? ghost.to;
      if (end) g.append(el("line", { class: "ghost-line", x1: points[0].x, y1: points[0].y, x2: end.x, y2: end.y }));
    }
    for (const point of points) g.append(el("circle", { class: "ghost-pin", cx: point.x, cy: point.y, r: 0.24 * P }));
    this.gOverlay.append(g);
  }
}
