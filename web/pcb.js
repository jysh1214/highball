// The circuit board view: the layout that the server's `pcb` command
// returns, drawn as a board, with the live circuit on top of it.
//
// Like the breadboard view, nothing here decides anything. Where the parts
// sit and how the tracks run is worked out by the server; whether an LED is
// lit comes from its state pushes. The copper is drawn once per layout; the
// parts and the levels on the pads are redrawn on every state push.

import { LED_COLORS, P, drawDigit, el, formatOhms } from "./view.js";

/** Pixels per millimetre: the scale of the breadboard view (P per 0.1"). */
const MM = P / 2.54;
/** Room around the board. */
const MARGIN = 0.5 * P;

const px = (mm) => Math.round((mm * MM + MARGIN) * 100) / 100;
const scaled = (mm) => Math.round(mm * MM * 100) / 100;

export class PcbView {
  /** @param {SVGSVGElement} svg */
  constructor(svg) {
    this.svg = svg;
    /** @type {any} the server's `pcb` result */
    this.layout = null;
    /** @type {string | null} */
    this.highlighted = null;
  }

  /**
   * Draw a layout: the board, its copper and the outlines of its parts.
   * @param {any} layout the server's `pcb` result
   */
  draw(layout) {
    this.layout = layout;
    this.highlighted = null;
    const { svg } = this;
    const width = Math.round((layout.width * MM + 2 * MARGIN) * 100) / 100;
    const height = Math.round((layout.height * MM + 2 * MARGIN) * 100) / 100;
    svg.replaceChildren();
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
    // A small board is not blown up to fill the window.
    svg.style.maxWidth = `${width * 1.7}px`;
    svg.style.minWidth = `${Math.min(width, 360)}px`;

    const gBoard = el("g", { class: "layer-board" },
      el("rect", {
        class: "pcb-board",
        x: MARGIN, y: MARGIN, width: scaled(layout.width), height: scaled(layout.height), rx: 0.3 * P,
      }));
    const gBottom = el("g", { class: "layer-copper layer-bottom" });
    const gTop = el("g", { class: "layer-copper layer-top" });
    const gPads = el("g", { class: "layer-pads" });
    this.gParts = el("g", { class: "layer-parts" });
    const gRats = el("g", { class: "layer-rats" });
    // What the pointer finds of a track. Under the pads and the parts, so
    // that a button over a track is still a button.
    const gHits = el("g", { class: "layer-hits" });
    // What the pointer finds of a part that can be pressed (style.css says
    // which those are). The outline of a part is drawn over its pads and
    // would keep the pointer from them: so it is here once more, unseen and
    // under the pads.
    this.gAreas = el("g", { class: "layer-hits" });
    svg.append(gBoard, gBottom, gTop, gHits, this.gAreas, gPads, this.gParts, gRats);

    // Tracks: one path per net and layer, so that a net is one shape to
    // style, however many pieces it is in.
    /** @type {Map<string, {net: string, layer: string, width: number, d: string[]}>} */
    const runs = new Map();
    for (const track of layout.tracks) {
      const key = `${track.layer} ${track.net}`;
      if (!runs.has(key)) runs.set(key, { net: track.net, layer: track.layer, width: track.width, d: [] });
      runs.get(key).d.push(`M${track.points.map(([x, y]) => `${px(x)} ${px(y)}`).join("L")}`);
    }
    for (const run of runs.values()) {
      const d = run.d.join("");
      (run.layer === "top" ? gTop : gBottom).append(
        el("path", { class: "pcb-track", "data-net": run.net, d, "stroke-width": scaled(run.width) }));
      // Tracks are thin: a wider, invisible copy is easier to point at.
      gHits.append(el("path", { class: "pcb-hit", "data-net": run.net, d }));
    }

    for (const via of layout.vias) {
      gPads.append(
        el("circle", { class: "pcb-pad pcb-via", "data-net": via.net, cx: px(via.x), cy: px(via.y), r: scaled(via.size / 2) }),
        el("circle", { class: "pcb-drill", cx: px(via.x), cy: px(via.y), r: scaled(via.drill / 2) }),
      );
    }

    /** @type {Map<string, SVGElement>} "U1.3" → the hole of that pad */
    this.drills = new Map();
    for (const part of layout.parts) {
      for (const pad of part.pads) {
        const half = scaled(pad.size / 2);
        const copper = pad.shape === "square"
          ? el("rect", { x: px(pad.x) - half, y: px(pad.y) - half, width: 2 * half, height: 2 * half, rx: 1 })
          : el("circle", { cx: px(pad.x), cy: px(pad.y), r: half });
        copper.setAttribute("class", "pcb-pad");
        copper.dataset.pad = `${part.id}.${pad.n}`;
        if (pad.net) copper.dataset.net = pad.net;
        copper.append(el("title", {}, `${part.id}.${pad.n} ${pad.name}${pad.net ? ` · net ${pad.net}` : " · not connected"}`));
        const drill = el("circle", { class: "pcb-drill", cx: px(pad.x), cy: px(pad.y), r: scaled(pad.drill / 2) });
        this.drills.set(`${part.id}.${pad.n}`, drill);
        gPads.append(copper, drill);
      }
    }

    for (const gap of layout.unrouted) {
      gRats.append(el("line", {
        class: "pcb-rat", "data-net": gap.net,
        x1: px(gap.from.x), y1: px(gap.from.y), x2: px(gap.to.x), y2: px(gap.to.y),
      }));
    }
  }

  /**
   * Redraw what depends on the circuit's state.
   * @param {any} state
   * @param {Record<string, any>} [shapes] the library's entries for the parts that are not chips
   */
  update(state, shapes = {}) {
    if (!this.layout) return;
    const live = new Map(state.parts.map((part) => [part.id, part]));
    const nodes = [];
    const areas = [];
    for (const placed of this.layout.parts) {
      const part = live.get(placed.id);
      // The layout is a moment behind the state right after an edit.
      if (!part || part.kind !== placed.kind) continue;
      const node = this.drawPart(placed, part, shapes);
      node.dataset.part = placed.id;
      node.classList.add("pcb-part", `kind-${placed.kind}`);
      nodes.push(node);
      const outline = node.querySelector(".silk-body");
      if (outline) {
        const area = /** @type {SVGElement} */ (outline.cloneNode());
        area.setAttribute("class", `pcb-area kind-${placed.kind}`);
        area.dataset.area = placed.id;
        area.append(node.querySelector("title").cloneNode(true));
        areas.push(area);
      }
      for (const pin of part.pins ?? []) {
        const drill = this.drills.get(`${placed.id}.${pin.n}`);
        if (drill) drill.setAttribute("class", `pcb-drill lv-${pin.level.toLowerCase()}`);
      }
    }
    this.gParts.replaceChildren(...nodes);
    this.gAreas.replaceChildren(...areas);
  }

  /**
   * One part: its outline as printed on the board, and whatever of it is
   * alive (a lit LED, a button's cap, a digit).
   * @param {any} placed the part as the layout has it
   * @param {any} part the part as the state has it
   * @param {Record<string, any>} shapes the library's entries for the parts that are not chips
   */
  drawPart(placed, part, shapes) {
    const body = {
      x: px(placed.body.x), y: px(placed.body.y),
      width: scaled(placed.body.width), height: scaled(placed.body.height),
    };
    const centre = { x: body.x + body.width / 2, y: body.y + body.height / 2 };
    const at = (pad) => ({ x: px(pad.x), y: px(pad.y) });
    const g = el("g");
    /** Text along the longer side of the body. */
    const label = (text, className, dy = 0) => {
      const upright = body.height > body.width * 1.2;
      return el("text", {
        class: className,
        x: centre.x,
        y: centre.y,
        dy,
        transform: upright ? `rotate(-90 ${centre.x} ${centre.y})` : null,
      }, text);
    };

    switch (placed.kind) {
      case "chip": {
        g.append(el("rect", { class: "silk", ...body, rx: 2 }));
        // The notch is at the end where pin 1 is: the top, before any turn.
        const r = 0.24 * P;
        const [nx, ny, start, end] = {
          0: [centre.x, body.y, [-r, 0], [r, 0]],
          90: [body.x + body.width, centre.y, [0, -r], [0, r]],
          180: [centre.x, body.y + body.height, [r, 0], [-r, 0]],
          270: [body.x, centre.y, [0, r], [0, -r]],
        }[placed.rotation];
        g.append(el("path", {
          class: "silk",
          d: `M ${nx + start[0]} ${ny + start[1]} A ${r} ${r} 0 0 0 ${nx + end[0]} ${ny + end[1]}`,
        }));
        g.append(label(part.chip, "silk-text chip-name", -0.26 * P), label(placed.id, "silk-text small", 0.3 * P));
        if (part.state && !part.state.powered) g.classList.add("unpowered");
        g.append(el("title", {}, `${placed.id}: ${part.chip} (${placed.footprint})`));
        break;
      }
      case "computer": {
        // The module's socket: an outline, filled so that all of it is
        // there to be double-clicked.
        g.append(el("rect", { class: "silk silk-body", ...body, rx: 2 }));
        g.append(label("RV64", "silk-text chip-name", -0.26 * P), label(placed.id, "silk-text small", 0.3 * P));
        if (!part.state?.on) g.classList.add("unpowered");
        g.append(el("title", {}, `${placed.id}: computer, ${part.state?.status ?? "off"} (${placed.footprint}). Double-click for the console`));
        break;
      }
      case "raspberry_pi": {
        // The header that the Pi's ribbon plugs into: two rows of twenty.
        const name = { x: centre.x, y: body.y - 0.5 * P };
        g.append(
          el("rect", { class: "silk silk-body", ...body, rx: 2 }),
          el("text", { class: "silk-text small", ...name }, `${placed.id}  Raspberry Pi 4`),
          el("title", {}, `${placed.id}: Raspberry Pi 4, ${part.state?.status ?? "ready"} (${placed.footprint}). Double-click for the console`),
        );
        break;
      }
      case "esp32": {
        // The two rows of sockets that an ESP32's board plugs into, inside
        // the outline of that board. Which way round it goes is printed at
        // the ends: the antenna is at the end where pad 1 is.
        const name = shapes.esp32?.title ?? "ESP32";
        const upright = body.height > body.width;
        const first = at(placed.pads.find((pad) => pad.n === 1) ?? placed.pads[0]);
        const towards = (upright ? first.y < centre.y : first.x < centre.x) ? -1 : 1;
        const reach = (upright ? body.height : body.width) / 2 - 0.7 * P;
        const end = (side, text) => {
          const [x, y] = upright ? [centre.x, centre.y + side * towards * reach] : [centre.x + side * towards * reach, centre.y];
          return el("text", { class: "silk-text small", x, y, transform: upright ? null : `rotate(-90 ${x} ${y})` }, text);
        };
        g.append(
          el("rect", { class: "silk silk-body", ...body, rx: 2 }),
          label(name, "silk-text chip-name", -0.26 * P),
          label(placed.id, "silk-text small", 0.3 * P),
          end(1, "antenna"),
          end(-1, "USB"),
          el("title", {}, `${placed.id}: ${name}, ${part.state?.status ?? "blank"} (${placed.footprint}). Double-click for the console`),
        );
        // The antenna itself hangs over that end, and nothing is put under it.
        if (placed.antenna) {
          const { x, y, width, height } = placed.antenna;
          g.append(el("rect", { class: "silk pcb-antenna", x: px(x), y: px(y), width: scaled(width), height: scaled(height), rx: 1 }));
        }
        break;
      }
      case "screen": {
        // The header the screen's ribbon plugs into.
        const upright = body.height > body.width;
        const name = upright
          ? { x: body.x - 0.5 * P, y: centre.y, transform: `rotate(-90 ${body.x - 0.5 * P} ${centre.y})` }
          : { x: centre.x, y: body.y - 0.5 * P };
        g.append(
          el("rect", { class: "silk silk-body", ...body, rx: 2 }),
          el("text", { class: "silk-text small", ...name }, placed.id),
          el("title", {}, `${placed.id}: screen (${placed.footprint}). Double-click for the console`),
        );
        break;
      }
      case "resistor": {
        // A lead from each pad to the nearer end of the body.
        for (const pad of placed.pads.map(at)) {
          const end = {
            x: Math.min(Math.max(pad.x, body.x), body.x + body.width),
            y: Math.min(Math.max(pad.y, body.y), body.y + body.height),
          };
          g.append(el("line", { class: "silk", x1: pad.x, y1: pad.y, x2: end.x, y2: end.y }));
        }
        g.append(
          el("rect", { class: "silk silk-body", ...body, rx: 3 }),
          label(placed.id, "silk-text small"),
          el("title", {}, `${placed.id}: ${formatOhms(part.ohms)}`),
        );
        break;
      }
      case "led": {
        const [anode, cathode] = placed.pads.map(at);
        const radius = Math.min(body.width, body.height) / 2;
        const color = LED_COLORS[part.color] ?? LED_COLORS.red;
        const lit = Boolean(part.state?.lit);
        if (lit) g.append(el("circle", { class: "led-glow", cx: centre.x, cy: centre.y, r: radius * 1.5, fill: color }));
        g.append(el("circle", { class: `led-dome ${lit ? "lit" : "off"}`, cx: centre.x, cy: centre.y, r: radius * 0.86, fill: color }));
        // The flat of the case is on the cathode side; "+" marks the anode.
        const [ux, uy] = [Math.sign(cathode.x - anode.x), Math.sign(cathode.y - anode.y)];
        // A chord of the outline: 0.8 of the way out, its ends on the circle.
        const flat = { x: centre.x + ux * radius * 0.8, y: centre.y + uy * radius * 0.8 };
        g.append(
          el("circle", { class: "silk", cx: centre.x, cy: centre.y, r: radius }),
          el("line", {
            class: "silk",
            x1: flat.x - uy * radius * 0.6, y1: flat.y - ux * radius * 0.6,
            x2: flat.x + uy * radius * 0.6, y2: flat.y + ux * radius * 0.6,
          }),
          // In the corner on the anode's side, clear of the round case.
          el("text", {
            class: "silk-text small",
            x: centre.x + (uy - ux) * radius * 0.95,
            y: centre.y - (ux + uy) * radius * 0.95,
          }, "+"),
          el("title", {}, `${placed.id}: ${lit ? "on" : "off"}`),
        );
        if (part.state?.overcurrent) g.classList.add("overcurrent");
        break;
      }
      case "button":
      case "switch": {
        const closed = Boolean(part.state?.closed);
        const what = placed.kind === "switch"
          ? `toggle switch, ${closed ? "closed" : "open"}`
          : `push button, ${closed ? "held" : "released"}`;
        // The name goes beside the cap, on a side where there is no pad.
        const [a, b] = placed.pads.map(at);
        const upright = Math.abs(a.y - b.y) > Math.abs(a.x - b.x);
        const name = upright
          ? { x: centre.x + 0.8 * P, y: centre.y, transform: `rotate(-90 ${centre.x + 0.8 * P} ${centre.y})` }
          : { x: centre.x, y: centre.y + 0.8 * P };
        g.append(
          el("rect", { class: "silk silk-body", ...body, rx: 3 }),
          el("circle", { class: `button-cap ${closed ? "down" : "up"}`, cx: centre.x, cy: centre.y, r: closed ? 0.3 * P : 0.36 * P }),
          el("text", { class: "silk-text small", ...name }, placed.id),
          el("title", {}, `${placed.id}: ${what}`),
        );
        break;
      }
      case "seven_segment": {
        const shows = part.state?.shows;
        g.append(
          el("rect", { class: "display-body", ...body, rx: 4 }),
          drawDigit(centre.x, centre.y, part.state?.segments, part.color),
          el("rect", { class: "silk", ...body, rx: 4 }),
          el("title", {}, `${placed.id}: ${shows ? `shows ${shows}` : shows === "" ? "blank" : "not a digit"}`),
        );
        if (part.state?.overcurrent) g.classList.add("overcurrent");
        break;
      }
      case "power": {
        const [plus, minus] = placed.pads.map(at);
        const upright = Math.abs(plus.y - minus.y) > Math.abs(plus.x - minus.x);
        // A name beside each screw, and the part's own on the other side.
        const beside = (point, text, side) => {
          const x = upright ? point.x + side * 0.9 * P : point.x;
          const y = upright ? point.y : point.y + side * 0.9 * P;
          return el("text", { class: "silk-text small", x, y, transform: upright ? `rotate(-90 ${x} ${y})` : null }, text);
        };
        g.append(
          el("rect", { class: "silk silk-body", ...body, rx: 3 }),
          beside(plus, `+${part.volts} V`, -1),
          beside(minus, "GND", -1),
          beside(centre, placed.id, 1),
          el("title", {}, `${placed.id}: ${part.volts} V supply`),
        );
        break;
      }
    }
    return g;
  }

  /**
   * The pad or the track under the pointer, if any. The outline of a part
   * that can be pressed lies over the tracks that run under it, and hides
   * none of them from this.
   * @param {{clientX: number, clientY: number}} event
   * @returns {SVGElement | null}
   */
  copperAt(event) {
    for (const node of document.elementsFromPoint(event.clientX, event.clientY)) {
      const copper = /** @type {SVGElement | null} */ (node.closest("#pcb [data-pad], #pcb [data-net]"));
      if (copper) return copper;
    }
    return null;
  }

  /**
   * The id of the part that a press there would be on, if any. A pad answers
   * the pointer for itself, but one inside the outline of a part that can be
   * pressed is a place on that part all the same.
   * @param {{clientX: number, clientY: number}} event
   * @returns {string | null}
   */
  partAt(event) {
    for (const node of document.elementsFromPoint(event.clientX, event.clientY)) {
      const part = /** @type {SVGElement | null} */ (node.closest("#pcb [data-part], #pcb [data-area]"));
      if (part) return part.dataset.part ?? part.dataset.area ?? null;
    }
    return null;
  }

  /** Mark the copper of one net (or clear the marks with `null`). */
  highlightNet(name) {
    if (name === this.highlighted) return;
    this.highlighted = name;
    for (const node of this.svg.querySelectorAll(".same-net")) node.classList.remove("same-net");
    if (!name) return;
    for (const node of this.svg.querySelectorAll("[data-net]")) {
      if (/** @type {SVGElement} */ (node).dataset.net === name) node.classList.add("same-net");
    }
  }
}
