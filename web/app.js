// The editor: modes, pointer handling, panels.
//
// The page keeps almost no state of its own. The board, the simulation and
// the undo history all live in the server's session; this file turns clicks
// into protocol commands and redraws whatever state the server pushes back.
// What it does keep (`ui` below) is what only this viewer cares about: the
// current mode, what is selected, and a gesture in progress.
//
// The three modes exist to make every click unambiguous:
//   component  parts react (place, move, remove); wires fade out of the way
//   wire       holes react (start and end wires); parts fade
//   interact   the circuit reacts (buttons, switches, signal drivers)
//
// There are two views of the one circuit. The breadboard is where it is
// built, and all of the above happens there. The circuit board is laid out
// from it by the server: it cannot be edited, but it is just as live.

import { connect } from "./api.js";
import { exportBoard } from "./export.js";
import { PcbView } from "./pcb.js";
import { BoardView, LED_COLORS, P, WIRE_COLORS, dipHoles, formatOhms } from "./view.js";

const $ = (selector) => document.querySelector(selector);

/** Lead field names of each two-lead part kind, in lead order. */
const LEADS = {
  resistor: ["a", "b"],
  led: ["anode", "cathode"],
  button: ["a", "b"],
  switch: ["a", "b"],
  power: ["vcc", "gnd"],
};

const BASIC_PARTS = [
  ["power", "Power supply", "5 V and ground, one lead each"],
  ["resistor", "Resistor", "1 kΩ; change the value after placing"],
  ["led", "LED", "First click is the anode (+)"],
  ["seven_segment", "7-segment display", "One digit, common cathode"],
  ["button", "Push button", "Closed only while held"],
  ["switch", "Toggle switch", "Stays where you put it"],
];

const HINTS = {
  component: "Pick a part on the left and click the board to place it. Drag a part to move it. R turns the selected chip around; Delete removes the selected part.",
  wire: "Click a hole, then another, to run a wire between them. Click a wire to select it; Delete removes it.",
  interact: "Press buttons and flip switches. Click a hole to drive it to 1, again for 0, again to let go. Shift-click for a 1 Hz clock.",
  pcb: "A circuit board laid out from the circuit: press buttons, flip switches, point at copper to see its net. Edit on the Breadboard.",
};

const ui = {
  /** @type {"breadboard" | "pcb"} which view of the circuit is showing */
  view: "breadboard",
  mode: "component",
  /** @type {string | null} id of the selected part */
  selected: null,
  /** @type {null | {kind: string, chip?: string, first: string | null}} a part being placed */
  tool: null,
  /** @type {null | {part: any, grab: "body" | number, start: {x: number, y: number}, moved: boolean, args: any}} */
  drag: null,
  /** @type {string | null} hole a wire is being drawn from */
  wireFrom: null,
  /** @type {string | null} id of the button being held down */
  pressed: null,
  /** @type {Map<string, any>} chip name → library entry */
  library: new Map(),
};

/** @type {any} */ let state = null;
/** @type {any} */ let layout = null;
/** @type {BoardView | null} */ let view = null;
/** @type {PcbView | null} */ let pcbView = null;
/** @type {any} the circuit board, as the server's `pcb` command returned it */
let pcb = null;
/** @type {number | null} the `version` of the state that `pcb` was laid out for */
let pcbFor = null;
let pcbSeq = 0;

// --------------------------------------------------------------- helpers

/** Create an HTML element. */
function h(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (value === true) node.setAttribute(key, "");
    else if (value !== false && value !== null && value !== undefined) node.setAttribute(key, String(value));
  }
  node.append(...children.filter((child) => child !== null && child !== undefined));
  return node;
}

function toast(message, kind = "info") {
  const node = h("div", { class: `toast ${kind}` }, message);
  $("#toasts").append(node);
  setTimeout(() => node.remove(), kind === "error" ? 7000 : 3500);
}

/** Send a command; failures become an error toast. Resolves to the result, or null. */
async function send(cmd, args = {}) {
  try {
    return await api.send(cmd, args);
  } catch (error) {
    toast(error.message, "error");
    return null;
  }
}

/** Simulated time for the toolbar: four significant digits and a unit. */
function shortTime(ps) {
  const units = [[1e12, "s"], [1e9, "ms"], [1e6, "µs"], [1e3, "ns"], [1, "ps"]];
  for (const [scale, unit] of units) {
    if (ps >= scale) return `${(ps / scale).toPrecision(4)} ${unit}`;
  }
  return "0 s";
}

const isFree = (hole) => Boolean(view) && !view.occupied.has(hole);
const partById = (id) => state?.parts.find((part) => part.id === id) ?? null;
const clamp = (value, low, high) => Math.min(Math.max(value, low), high);

// --------------------------------------------------------------- previews

let previewKey = "";
let previewSeq = 0;
let previewValid = false;

function clearGhost() {
  previewKey = "";
  previewSeq += 1;
  view?.drawGhost(null);
  $("#hover").classList.remove("error");
}

/**
 * Show where a placement would go and ask the server (with a dry run)
 * whether it is allowed. The outline is drawn straight away from a local
 * guess; its color follows when the verdict arrives.
 */
async function preview(cmd, args, ghost) {
  const key = JSON.stringify([cmd, args]);
  if (key === previewKey) return;
  previewKey = key;
  const seq = ++previewSeq;
  view.drawGhost({ ...ghost, valid: previewValid });
  let verdict;
  try {
    const result = await api.send(cmd, { ...args, dry_run: true });
    verdict = { valid: true, holes: result.holes ?? ghost.holes, message: "" };
  } catch (error) {
    verdict = { valid: false, holes: ghost.holes, message: error.message };
  }
  if (seq !== previewSeq) return; // the pointer has moved on
  previewValid = verdict.valid;
  view.drawGhost({ ...ghost, holes: verdict.holes, valid: verdict.valid });
  const hover = $("#hover");
  hover.classList.toggle("error", !verdict.valid);
  if (!verdict.valid) hover.textContent = verdict.message;
}

// --------------------------------------------------------------- rendering

function render() {
  if (!view || !state) return;
  $("#board").dataset.mode = ui.mode;
  $("#board").classList.toggle("placing", Boolean(ui.tool));
  view.update(state, ui);
  if (ui.view === "pcb") pcbView?.update(state);
  renderToolbar();
  renderPaletteState();
  renderSelection();
  renderPcbInfo();
  renderDiagnostics();
  renderSignals();
  $("#hint").textContent = ui.view === "pcb" ? HINTS.pcb : ui.tool
    ? `Placing ${ui.tool.chip ?? ui.tool.kind}: ${packageOf(ui.tool.kind, ui.tool.chip) ? "click to drop it across the centre channel" : ui.tool.first ? "click the hole for the second lead" : "click the hole for the first lead"}. Esc cancels; Shift-click places several.`
    : HINTS[ui.mode];
}

function renderToolbar() {
  for (const button of document.querySelectorAll(".views button")) {
    button.setAttribute("aria-pressed", String(button.dataset.view === ui.view));
  }
  // The modes are ways of editing the breadboard.
  for (const button of document.querySelectorAll(".modes button")) {
    button.setAttribute("aria-pressed", String(ui.view === "breadboard" && button.dataset.mode === ui.mode));
    button.disabled = ui.view !== "breadboard";
  }
  $("#undo").disabled = !state.can_undo;
  $("#redo").disabled = !state.can_redo;
  $("#run").textContent = state.running ? "Pause" : "Run";
  $("#run").classList.toggle("paused", !state.running);
  $("#time").textContent = shortTime(state.time_ps);
  $("#time").title = `Simulated time: ${state.time}`;
  const speed = $("#speed");
  const match = [...speed.options].find((option) => Number(option.value) === state.speed);
  if (match) speed.value = match.value;
  $("#save").title = state.file ? `Save to ${state.file} (Ctrl+S)` : "Download the project as a file (Ctrl+S)";
  document.title = state.file ? `${state.file.split("/").pop()} · highball` : "highball";
}

function renderPalette() {
  const palette = $("#palette");
  palette.replaceChildren(h("h2", {}, "Parts"));
  for (const [kind, label, about] of BASIC_PARTS) {
    palette.append(h("button", { class: "palette-item", "data-kind": kind, title: about, onclick: () => startTool({ kind }) }, label));
  }
  palette.append(h("h2", {}, "Chips"));
  for (const chip of ui.library.values()) {
    palette.append(
      h("button", {
        class: "palette-item chip",
        "data-kind": "chip",
        "data-chip": chip.name,
        title: `${chip.title || chip.name} (${chip.package})`,
        onclick: () => startTool({ kind: "chip", chip: chip.name }),
      }, h("strong", {}, chip.name), h("small", {}, chip.title)),
    );
  }
  palette.append(
    h("button", { class: "palette-import", title: "Add a chip from a spec file (.toml)", onclick: () => $("#chip-file").click() }, "Import chip spec…"),
  );
}

function renderPaletteState() {
  for (const button of document.querySelectorAll(".palette-item")) {
    const active = ui.tool && button.dataset.kind === ui.tool.kind && (button.dataset.chip ?? null) === (ui.tool.chip ?? null);
    button.classList.toggle("active", Boolean(active));
  }
}

function swatches(colors, current, onPick) {
  return h("div", { class: "swatches" },
    ...Object.entries(colors).map(([name, value]) =>
      h("button", {
        class: `swatch ${name === current ? "current" : ""}`,
        style: `background:${value}`,
        title: name,
        onclick: () => onPick(name),
      })),
  );
}

function renderSelection() {
  const box = $("#selection");
  box.replaceChildren(h("h2", {}, "Selection"));
  const part = partById(ui.selected);
  if (!part) {
    box.append(h("p", { class: "muted" }, "Nothing selected."));
    return;
  }
  const update = (fields) => send("update", { id: part.id, ...fields });
  const rows = [];
  const row = (label, value) => rows.push(h("tr", {}, h("th", {}, label), h("td", {}, value)));

  switch (part.kind) {
    case "wire":
      row("From", part.from);
      row("To", part.to);
      row("Color", swatches(WIRE_COLORS, part.color, (color) => update({ color })));
      break;
    case "resistor":
      row("Leads", `${part.a} – ${part.b}`);
      row("Value", h("span", {},
        h("input", {
          type: "number", min: "0.1", step: "any", value: part.ohms, class: "ohms",
          onchange: (event) => update({ ohms: Number(event.target.value) }),
        }),
        ` Ω  (${formatOhms(part.ohms)})`));
      break;
    case "led":
      row("Anode (+)", part.anode);
      row("Cathode", part.cathode);
      row("Color", swatches(LED_COLORS, part.color, (color) => update({ color })));
      row("State", part.state.lit ? "on" : "off");
      break;
    case "button":
    case "switch":
      row("Leads", `${part.a} – ${part.b}`);
      row("State", part.state.closed ? "closed" : "open");
      break;
    case "power":
      row("+", part.vcc);
      row("Ground", part.gnd);
      row("Voltage", `${part.volts} V`);
      break;
    case "chip": {
      const chip = ui.library.get(part.chip);
      row("Chip", `${part.chip}${chip?.title ? `: ${chip.title}` : ""}`);
      row("Pin 1", part.at);
      row("Power", part.state.powered ? "on" : "not powered");
      break;
    }
    case "seven_segment": {
      const shows = part.state.shows;
      row("Pin 1", part.at);
      row("Color", swatches(LED_COLORS, part.color, (color) => update({ color })));
      row("Shows", shows === null ? "not a digit" : shows === "" ? "nothing" : shows);
      row("Lit", part.state.segments || "none");
      break;
    }
  }
  box.append(h("h3", {}, `${part.id} `, h("small", {}, part.kind)), h("table", { class: "fields" }, ...rows));

  if (packageOf(part.kind, part.chip)) {
    box.append(
      h("table", { class: "pins" },
        h("tr", {}, h("th", {}, "Pin"), h("th", {}, "Name"), h("th", {}, "Hole"), h("th", {}, "Level")),
        ...part.pins.map((pin) =>
          h("tr", {}, h("td", {}, String(pin.n)), h("td", {}, pin.name), h("td", {}, pin.hole),
            h("td", { class: `level lv-${pin.level.toLowerCase()}` }, pin.level))),
      ),
    );
  }
  box.append(h("button", { class: "danger", onclick: () => send("remove", { id: part.id }) }, "Remove (Delete)"));
}

/** What the circuit board came to: its size and how much copper it took. */
function renderPcbInfo() {
  const box = $("#pcb-info");
  box.replaceChildren(h("h2", {}, "Circuit board"));
  if (ui.view !== "pcb") return;
  if (!pcb) {
    box.append(h("p", { class: "muted" }, "Laying out the board…"));
    return;
  }
  const stats = pcb.stats;
  if (stats.parts === 0) {
    box.append(h("p", { class: "muted" }, "Nothing to lay out yet: put some parts on the breadboard first."));
    return;
  }
  const rows = [
    ["Size", `${pcb.width} × ${pcb.height} mm`],
    ["Parts", stats.parts],
    ["Nets", stats.nets],
    ["Tracks", `${stats.track_length} mm, on two layers`],
    ["Vias", stats.vias],
  ];
  box.append(h("table", { class: "fields" }, ...rows.map(([name, value]) => h("tr", {}, h("th", {}, name), h("td", {}, String(value))))));
  if (stats.unrouted) {
    const nets = [...new Set(pcb.unrouted.map((gap) => gap.net))].join(", ");
    box.append(h("p", { class: "warning" },
      `${stats.unrouted} connection${stats.unrouted === 1 ? "" : "s"} could not be routed (${nets}). The dashed lines show what is missing.`));
  } else {
    box.append(h("p", { class: "muted" }, "Every net is routed."));
  }
}

function renderDiagnostics() {
  const box = $("#diagnostics");
  const serious = state.diagnostics.filter((d) => d.severity !== "info").length;
  box.replaceChildren(h("h2", {}, "Diagnostics", serious ? h("span", { class: "count" }, String(serious)) : null));
  if (state.diagnostics.length === 0) {
    box.append(h("p", { class: "muted" }, "No problems found."));
    return;
  }
  box.append(
    h("ul", {},
      ...state.diagnostics.map((diagnostic) =>
        h("li", {
          class: `sev-${diagnostic.severity}`,
          title: diagnostic.code,
          onclick: () => {
            const target = (diagnostic.parts ?? [])[0];
            if (!target) return;
            ui.selected = target;
            render();
          },
        }, diagnostic.message)),
    ),
  );
}

function renderSignals() {
  const box = $("#signals");
  box.replaceChildren(h("h2", {}, "Signals"));
  if (state.drivers.length === 0 && state.probes.length === 0) {
    box.append(h("p", { class: "muted" }, "No drivers or probes. In Interact mode, click a hole to drive it."));
    return;
  }
  const list = h("ul", {});
  for (const driver of state.drivers) {
    const what = driver.kind === "clock" ? `clock, period ${driver.period}` : `driving ${driver.value}`;
    list.append(
      h("li", {},
        h("span", { class: `level lv-${driver.value.toLowerCase()}` }, driver.value),
        ` ${driver.hole} (${driver.net}): ${what} `,
        h("button", { class: "small", title: "Stop driving", onclick: () => send("drive", { target: driver.hole, value: null }) }, "×")),
    );
  }
  for (const probe of state.probes) {
    list.append(
      h("li", {},
        h("span", { class: `level lv-${probe.level.toLowerCase()}` }, probe.level),
        ` ${probe.name} at ${probe.hole} (${probe.net}) `,
        h("button", { class: "small", title: "Stop watching", onclick: () => send("unwatch", { name: probe.name }) }, "×")),
    );
  }
  box.append(list);
}

function showHover(hole) {
  const hover = $("#hover");
  if (hover.classList.contains("error")) return; // a placement problem is showing
  if (!hole || !view) {
    hover.textContent = "";
    return;
  }
  const net = view.netOfHole.get(hole);
  const lead = state.parts.flatMap((part) => (part.pins ?? []).filter((pin) => pin.hole === hole).map((pin) => `${part.id}.${pin.name}`))[0];
  const level = net ? `${net.level}${net.strength === "weak" ? " (weak)" : net.strength === "supply" ? " (supply)" : ""}` : "Z";
  hover.textContent = [hole, lead, net ? `net ${net.name}` : "empty strip", level].filter(Boolean).join(" · ");
}

/** What is under the pointer on the circuit board: a pad, and its net. */
function showPcbHover(event) {
  const hover = $("#hover");
  hover.classList.remove("error");
  const node = event?.target.closest?.("[data-net], [data-pad]");
  if (!node || !pcb || !state) {
    hover.textContent = "";
    return;
  }
  const name = node.dataset.net;
  const net = state.nets.find((candidate) => candidate.name === name);
  const laid = pcb.nets.find((candidate) => candidate.name === name);
  const level = net ? `${net.level}${net.strength === "weak" ? " (weak)" : net.strength === "supply" ? " (supply)" : ""}` : name ? "Z" : null;
  const copper = laid ? `${laid.pads.length} pads · ${laid.length} mm of track` : null;
  hover.textContent = [node.dataset.pad, name ? `net ${name}` : "not connected", level, copper].filter(Boolean).join(" · ");
}

// --------------------------------------------------------------- views

/** Ask the server for the circuit board of the circuit as it now stands. */
async function refreshPcb() {
  if (!state) return;
  const seq = ++pcbSeq;
  const version = state.version;
  let board;
  try {
    board = await api.send("pcb");
  } catch (error) {
    if (seq === pcbSeq) toast(`Could not lay out the circuit board: ${error.message}`, "error");
    return;
  }
  if (seq !== pcbSeq) return; // the circuit has changed again since
  pcb = board;
  pcbFor = version;
  pcbView ??= new PcbView(/** @type {SVGSVGElement} */ ($("#pcb")));
  pcbView.draw(board);
  render();
}

/** Show the breadboard or the circuit board. */
function setView(next) {
  if (next === ui.view || (next !== "breadboard" && next !== "pcb")) return;
  cancelGesture();
  ui.view = next;
  ui.selected = null;
  document.body.dataset.view = next;
  view?.highlightNet(null);
  pcbView?.highlightNet(null);
  $("#hover").textContent = "";
  if (next === "pcb" && state && pcbFor !== state.version) refreshPcb();
  render();
}

// --------------------------------------------------------------- modes and tools

function cancelGesture() {
  if (ui.pressed) {
    send("release", { id: ui.pressed });
    ui.pressed = null;
  }
  ui.tool = null;
  ui.drag = null;
  ui.wireFrom = null;
  clearGhost();
}

function setMode(mode) {
  cancelGesture();
  ui.mode = mode;
  // A wire can only be selected in wire mode, a part only in component mode.
  const selected = partById(ui.selected);
  if (selected && (mode === "interact" || (selected.kind === "wire") !== (mode === "wire"))) ui.selected = null;
  view?.highlightNet(null);
  render();
}

function startTool(tool) {
  setMode("component");
  ui.tool = { ...tool, first: null };
  ui.selected = null;
  render();
}

/** A seven-segment display sits like a 10-pin, 0.6" wide DIP. */
const DISPLAY_PACKAGE = { pins: 10, width: 6 };

/**
 * The DIP-shaped package of a chip or a display: its pin count and its row
 * spacing in hole pitches. Null for two-lead parts.
 */
function packageOf(kind, chipName) {
  if (kind === "seven_segment") return DISPLAY_PACKAGE;
  if (kind !== "chip") return null;
  const chip = ui.library.get(chipName);
  return chip ? { pins: chip.pins.length, width: chip.width } : null;
}

/** The `place` arguments for dropping a DIP-shaped part with pin 1 in `at`. */
function dipPlacement(tool, at) {
  return tool.kind === "chip" ? { kind: "chip", chip: tool.chip, at } : { kind: tool.kind, at };
}

/** Pin-1 hole for a DIP dropped with its middle under the pointer. */
function chipAnchor(event, pack) {
  // Pin 1 goes in the lower block; a 0.3" package has only row F to offer.
  const rows = pack.width === 3 ? ["F"] : ["F", "G", "H", "I"];
  const under = view.holeAt(event, Infinity, (id) => rows.includes(id[0]) && /^[A-J]\d+$/.test(id));
  if (!under) return null;
  const half = pack.pins / 2;
  const column = clamp(Number(under.slice(1)) - Math.floor((half - 1) / 2), 1, layout.cols - half + 1);
  return `${under[0]}${column}`;
}

function moveTool(event) {
  const tool = ui.tool;
  const pack = packageOf(tool.kind, tool.chip);
  if (pack) {
    const at = chipAnchor(event, pack);
    if (!at) return;
    const holes = dipHoles(layout, at, pack.pins, pack.width) ?? [at];
    preview("place", dipPlacement(tool, at), { kind: "chip", holes });
    return;
  }
  const hole = view.holeAt(event);
  const [first, second] = LEADS[tool.kind];
  if (!tool.first) {
    clearGhost();
    view.drawGhost({ kind: tool.kind, holes: [hole], valid: isFree(hole) });
  } else if (hole === tool.first) {
    clearGhost();
    view.drawGhost({ kind: tool.kind, holes: [hole], valid: true });
  } else {
    preview("place", { kind: tool.kind, [first]: tool.first, [second]: hole }, { kind: tool.kind, holes: [tool.first, hole] });
  }
}

async function clickTool(event) {
  const tool = ui.tool;
  let args;
  const pack = packageOf(tool.kind, tool.chip);
  if (pack) {
    const at = chipAnchor(event, pack);
    if (!at) return;
    args = dipPlacement(tool, at);
  } else {
    const hole = view.holeAt(event);
    const [first, second] = LEADS[tool.kind];
    if (!tool.first) {
      if (!isFree(hole)) {
        toast(`Hole ${hole} is already taken.`, "error");
        return;
      }
      tool.first = hole;
      render();
      moveTool(event);
      return;
    }
    if (hole === tool.first) return;
    args = { kind: tool.kind, [first]: tool.first, [second]: hole };
  }
  const placed = await send("place", args);
  clearGhost();
  if (placed) {
    ui.selected = placed.id;
    // Shift keeps the tool for placing another of the same.
    ui.tool = event.shiftKey ? { ...tool, first: null } : null;
  } else if (ui.tool) {
    ui.tool.first = null;
  }
  render();
}

// --------------------------------------------------------------- component mode: move

function startDrag(event, part) {
  let grab = "body";
  const leads = LEADS[part.kind];
  if (leads) {
    // Grabbing near a lead moves just that lead; elsewhere, the whole part.
    const point = view.toBoard(event);
    leads.forEach((name, index) => {
      const lead = view.pos(part[name]);
      if (Math.hypot(lead.x - point.x, lead.y - point.y) < 0.55 * P) grab = index;
    });
  }
  ui.drag = { part, grab, start: view.toBoard(event), moved: false, args: null };
}

function moveDrag(event) {
  const drag = ui.drag;
  const now = view.toBoard(event);
  const [dx, dy] = [now.x - drag.start.x, now.y - drag.start.y];
  if (!drag.moved && Math.hypot(dx, dy) < 0.3 * P) return;
  drag.moved = true;
  const part = drag.part;
  let args;
  let holes;

  const pack = packageOf(part.kind, part.chip);
  if (pack) {
    const half = pack.pins / 2;
    const row = part.at[0];
    // Pins count rightwards from pin 1 in the lower block, leftwards in the upper.
    const [low, high] = "FGHIJ".includes(row) ? [1, layout.cols - half + 1] : [half, layout.cols];
    const column = clamp(Number(part.at.slice(1)) + Math.round(dx / P), low, high);
    args = { at: `${row}${column}` };
    holes = dipHoles(layout, args.at, pack.pins, pack.width) ?? [];
    if (args.at === part.at) args = null;
  } else {
    const leads = LEADS[part.kind];
    const target = leads.map((name, index) => {
      if (drag.grab !== "body" && drag.grab !== index) return part[name];
      if (drag.grab === index) return view.nearest(now);
      const from = view.pos(part[name]);
      return view.nearest({ x: from.x + dx, y: from.y + dy });
    });
    holes = target;
    args = { [leads[0]]: target[0], [leads[1]]: target[1] };
    if (target[0] === part[leads[0]] && target[1] === part[leads[1]]) args = null;
  }

  drag.args = args;
  if (!args) {
    clearGhost();
    return;
  }
  preview("update", { id: part.id, ...args }, { kind: pack ? "chip" : part.kind, holes });
}

async function endDrag() {
  const drag = ui.drag;
  ui.drag = null;
  clearGhost();
  if (drag.moved && drag.args) await send("update", { id: drag.part.id, ...drag.args });
  render();
}

// --------------------------------------------------------------- wire mode

async function finishWire(from, to) {
  // Two free holes: the wire goes exactly there. Otherwise let the server
  // find free holes on the same strips, as `connect` does for scripts.
  if (isFree(from) && isFree(to)) {
    const placed = await send("place", { kind: "wire", from, to });
    if (placed) ui.selected = placed.id;
  } else {
    const wire = await send("connect", { a: from, b: to });
    if (wire && wire.id === null) toast(`${from} and ${to} are already connected (net ${wire.net}).`);
    else if (wire) ui.selected = wire.id;
  }
  render();
}

// --------------------------------------------------------------- pointer and keys

function onPointerDown(event) {
  if (!view || !state || event.button !== 0) return;
  event.preventDefault();
  const node = event.target.closest?.("[data-part]");
  const part = node ? partById(node.dataset.part) : null;

  if (ui.mode === "component") {
    if (ui.tool) {
      clickTool(event);
    } else if (part) {
      ui.selected = part.id;
      startDrag(event, part);
      render();
    } else if (ui.selected) {
      ui.selected = null;
      render();
    }
    return;
  }

  if (ui.mode === "wire") {
    if (part && !ui.wireFrom) {
      ui.selected = part.id;
      render();
      return;
    }
    const hole = view.holeAt(event, 0.8);
    if (!hole) {
      ui.wireFrom = null;
      ui.selected = null;
      clearGhost();
      render();
    } else if (!ui.wireFrom) {
      ui.wireFrom = hole;
      ui.selected = null;
      render();
      view.drawGhost({ kind: "wire", holes: [hole], valid: true });
    } else {
      const from = ui.wireFrom;
      ui.wireFrom = null;
      clearGhost();
      if (hole !== from) finishWire(from, hole);
    }
    return;
  }

  // Interact mode.
  if (part?.kind === "button") {
    ui.pressed = part.id;
    send("press", { id: part.id });
    return;
  }
  if (part?.kind === "switch") {
    send("set_switch", { id: part.id, closed: !part.state.closed });
    return;
  }
  const hole = view.holeAt(event, 0.6);
  if (!hole) return;
  const driver = state.drivers.find((candidate) => candidate.hole === hole);
  if (event.shiftKey) send("clock", { target: hole, freq: 1 });
  else if (!driver) send("drive", { target: hole, value: 1 });
  else if (driver.kind === "level" && driver.value === "1") send("drive", { target: hole, value: 0 });
  else send("drive", { target: hole, value: null });
}

function onPointerMove(event) {
  if (!view || !state) return;
  const hole = view.holeAt(event, 0.8);
  showHover(hole);
  if (ui.mode !== "component") view.highlightNet(hole);

  if (ui.mode === "component") {
    if (ui.drag) moveDrag(event);
    else if (ui.tool) moveTool(event);
  } else if (ui.mode === "wire" && ui.wireFrom) {
    const holes = hole && hole !== ui.wireFrom ? [ui.wireFrom, hole] : [ui.wireFrom];
    view.drawGhost({ kind: "wire", holes, valid: true, to: view.toBoard(event) });
  }
}

// On the circuit board only the circuit reacts: there is nothing to move.
function onPcbPointerDown(event) {
  if (!state || event.button !== 0) return;
  event.preventDefault();
  const node = event.target.closest?.("[data-part]");
  const part = node ? partById(node.dataset.part) : null;
  if (part?.kind === "button") {
    ui.pressed = part.id;
    send("press", { id: part.id });
  } else if (part?.kind === "switch") {
    send("set_switch", { id: part.id, closed: !part.state.closed });
  }
}

function onPcbPointerMove(event) {
  if (!pcbView) return;
  pcbView.highlightNet(pcbView.netAt(event));
  showPcbHover(event);
}

function onPointerUp() {
  if (ui.pressed) {
    send("release", { id: ui.pressed });
    ui.pressed = null;
  }
  if (ui.drag) endDrag();
}

function onKeyDown(event) {
  const target = event.target;
  if (target instanceof HTMLInputElement || target instanceof HTMLSelectElement || target instanceof HTMLTextAreaElement) return;
  const key = event.key.toLowerCase();
  if (event.ctrlKey || event.metaKey) {
    if (key === "z") {
      event.preventDefault();
      send(event.shiftKey ? "redo" : "undo");
    } else if (key === "y") {
      event.preventDefault();
      send("redo");
    } else if (key === "s") {
      event.preventDefault();
      save();
    }
    return;
  }
  if (event.altKey) return;
  if (key === "b" || key === "p") {
    setView(key === "p" ? "pcb" : "breadboard");
    return;
  }
  if (key === " ") {
    event.preventDefault();
    toggleRun();
    return;
  }
  if (ui.view !== "breadboard") return; // the rest are for editing the breadboard
  switch (key) {
    case "c": setMode("component"); break;
    case "w": setMode("wire"); break;
    case "i": setMode("interact"); break;
    case "escape":
      cancelGesture();
      ui.selected = null;
      render();
      break;
    case "r": {
      // Half a turn: pin 1 goes where the first pin of the other row was.
      const part = partById(ui.selected);
      if (ui.mode === "component" && part && packageOf(part.kind, part.chip)) {
        send("update", { id: part.id, at: part.pins[part.pins.length / 2].hole });
      }
      break;
    }
    case "delete":
    case "backspace":
      if (ui.selected) {
        event.preventDefault();
        send("remove", { id: ui.selected });
      }
      break;
  }
}

// --------------------------------------------------------------- toolbar actions

function toggleRun() {
  if (state) send(state.running ? "pause" : "run");
}

async function save() {
  if (!state) return;
  if (state.file) {
    const saved = await send("save_file");
    if (saved) toast(`Saved to ${saved.file}.`);
    return;
  }
  const saved = await send("save");
  if (!saved) return;
  download(new Blob([saved.text], { type: "application/json" }), "board.json");
}

/** Hand a file to the browser to save. */
function download(blob, name) {
  const link = h("a", { href: URL.createObjectURL(blob), download: name });
  link.click();
  // Give the browser a moment to start reading before the URL goes away.
  setTimeout(() => URL.revokeObjectURL(link.href), 10_000);
}

/** The drawing that is showing: the breadboard's, or the circuit board's. */
const showing = () => /** @type {SVGSVGElement} */ ($(ui.view === "pcb" ? "#pcb" : "#board"));

/** Save a picture of the view that is showing: "svg", "png" or "jpeg". */
async function exportAs(format) {
  if (!view || !state) return;
  // Named after the project file when there is one: board.json -> board.png,
  // or board-pcb.png for the circuit board.
  const project = state.file ? state.file.split("/").pop().replace(/\.json$/i, "") : "board";
  const stem = ui.view === "pcb" ? `${project}-pcb` : project;
  try {
    download(await exportBoard(showing(), format), `${stem}.${format}`);
    toast(`Exported ${stem}.${format}.`);
  } catch (error) {
    toast(`Could not export the board: ${error.message}`, "error");
  }
}

async function openProject(file) {
  let project;
  try {
    project = JSON.parse(await file.text());
  } catch (error) {
    toast(`${file.name} is not a project file: ${error.message}`, "error");
    return;
  }
  cancelGesture();
  if (await send("load", { project })) toast(`Opened ${file.name}.`);
}

async function importChip(file) {
  const text = await file.text();
  let args;
  if (file.name.endsWith(".json")) {
    try {
      args = { spec: JSON.parse(text) };
    } catch (error) {
      toast(`${file.name} is not valid JSON: ${error.message}`, "error");
      return;
    }
  } else {
    args = { toml: text };
  }
  const defined = await send("define_chip", args);
  if (!defined) return;
  toast(defined.warning ? `Added ${defined.name}, but ${defined.warning}.` : `Added ${defined.name}: ${defined.tests_passed} test vectors passed.`);
  await loadLibrary();
  render();
}

async function loadLibrary() {
  const library = await api.send("library");
  ui.library = new Map(library.chips.map((chip) => [chip.name, chip]));
  renderPalette();
}

// --------------------------------------------------------------- wiring it up

/** State pushes are applied one at a time, in order. */
let applying = Promise.resolve();

async function applyState(next) {
  const boardChanged = !state || state.board !== next.board;
  state = next;
  // Forget a selection whose part is gone. This is checked only against a
  // fresh state: the reply to "place" arrives just before the push that
  // contains the new part, and that part is selected in between.
  if (ui.selected && !partById(ui.selected)) ui.selected = null;
  if (boardChanged || !view) {
    layout = await api.send("layout");
    view = new BoardView(/** @type {SVGSVGElement} */ ($("#board")), layout);
    $("#board-size").value = next.board;
  }
  const unknownChip = next.parts.some((part) => part.kind === "chip" && !ui.library.has(part.chip));
  if (ui.library.size === 0 || unknownChip) await loadLibrary();
  // The circuit board follows the circuit: lay it out again after an edit.
  if (ui.view === "pcb" && next.version !== pcbFor) refreshPcb();
  render();
}

const api = connect({
  onState: (next) => {
    applying = applying.then(() => applyState(next)).catch((error) => console.error(error));
  },
  onTime: (tick) => {
    if (state) Object.assign(state, { time: tick.time, time_ps: tick.time_ps });
    $("#time").textContent = shortTime(tick.time_ps);
  },
  onStatus: (connected) => {
    // The server may come back with another circuit under the same version
    // number: whatever board was laid out is no longer to be trusted.
    if (!connected) pcbFor = null;
    const status = $("#status");
    status.className = connected ? "connected" : "disconnected";
    status.textContent = connected ? "" : "reconnecting…";
    status.title = connected ? "Connected to the server" : "Lost the connection to the server; retrying";
  },
});

const board = $("#board");
board.addEventListener("pointerdown", onPointerDown);
board.addEventListener("pointermove", onPointerMove);
board.addEventListener("pointerleave", () => {
  view?.highlightNet(null);
  showHover(null);
});
const circuitBoard = $("#pcb");
circuitBoard.addEventListener("pointerdown", onPcbPointerDown);
circuitBoard.addEventListener("pointermove", onPcbPointerMove);
circuitBoard.addEventListener("pointerleave", () => {
  pcbView?.highlightNet(null);
  showPcbHover(null);
});
window.addEventListener("pointerup", onPointerUp);
window.addEventListener("pointercancel", onPointerUp);
window.addEventListener("keydown", onKeyDown);

for (const button of document.querySelectorAll(".views button")) {
  button.addEventListener("click", () => setView(button.dataset.view));
}
for (const button of document.querySelectorAll(".modes button")) {
  button.addEventListener("click", () => setMode(button.dataset.mode));
}
$("#undo").addEventListener("click", () => send("undo"));
$("#redo").addEventListener("click", () => send("redo"));
$("#run").addEventListener("click", toggleRun);
$("#speed").addEventListener("change", (event) => send("run", { speed: Number(event.target.value) }));
$("#save").addEventListener("click", save);
$("#export").addEventListener("change", (event) => {
  const format = event.target.value;
  event.target.value = ""; // back to the "Export…" label
  if (format) exportAs(format);
});
$("#open").addEventListener("click", () => $("#open-file").click());
$("#new").addEventListener("click", () => {
  if (state?.parts.length && !confirm("Start an empty board? The current one is discarded unless you saved it.")) return;
  cancelGesture();
  send("new", { board: $("#board-size").value });
});
$("#open-file").addEventListener("change", (event) => {
  const [file] = event.target.files;
  event.target.value = "";
  if (file) openProject(file);
});
$("#chip-file").addEventListener("change", (event) => {
  const [file] = event.target.files;
  event.target.value = "";
  if (file) importChip(file);
});

// For the browser console and for automated UI tests.
Object.assign(window, {
  highball: {
    ui,
    api,
    setMode,
    setView,
    startTool,
    exportBoard: (format) => exportBoard(showing(), format),
    get state() { return state; },
    get view() { return view; },
    get pcb() { return pcb; },
  },
});
