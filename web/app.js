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
//
// And there are three layouts of the page: the board alone, the console of
// a computer on the board alone (its screen, and what it prints on its
// serial port), or the two side by side. The console can be typed at: while
// it has the keyboard, keys are for the computer and not for the page.

import { connect } from "./api.js";
import { exportBoard } from "./export.js";
import { PcbView } from "./pcb.js";
import { BoardView, LED_COLORS, P, WIRE_COLORS, dipHoles, formatOhms, rowHoles } from "./view.js";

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
  ["computer", "Computer", "A 64-bit RISC-V module: flash a program into it, or Linux"],
  ["raspberry_pi", "Raspberry Pi 4", "A real one, by the 40 pins of its header: Linux, or a program of its own. It brings its own power"],
  ["screen", "Screen", "640 × 480, for a computer's VIDEO pin. Double-click it for the console"],
];

const HINTS = {
  component: "Pick a part on the left and click the board to place it. Drag a part to move it. R turns the selected chip around; Delete removes the selected part.",
  wire: "Click a hole, then another, to run a wire between them. Click a wire to select it; Delete removes it.",
  interact: "Press buttons and flip switches. Click a hole to drive it to 1, again for 0, again to let go. Shift-click for a 1 Hz clock.",
  pcb: "A circuit board laid out from the circuit: press buttons, flip switches, point at copper to see its net. Edit on the Breadboard.",
  console: "The console of a computer on the board: its screen, and what it prints on its serial port. Click it to type. Board and Split, in the toolbar, bring the board back.",
};

/** Whether a part is a computer of some kind: the module, or a Raspberry Pi. */
const isComputer = (part) => part?.kind === "computer" || part?.kind === "raspberry_pi";
/** A Raspberry Pi shows its picture by itself: it has no pin for a screen. */
const isPi = (part) => part?.kind === "raspberry_pi";

/** What a computer is doing, in words. */
const STATUS = {
  off: "off",
  blank: "nothing flashed",
  ready: "ready to start",
  running: "running",
  halted: "stopped",
  failed: "cannot run",
};

const ui = {
  /** @type {"breadboard" | "pcb"} which view of the circuit is showing */
  view: "breadboard",
  /** @type {"board" | "split" | "console"} what the page shows: the board, the console, or both */
  layout: "board",
  /** @type {string | null} the screen the console was opened on, if it was opened on one */
  consoleScreen: null,
  /** @type {string | null} the computer the console was opened on, if it was opened on one */
  consoleComputer: null,
  /** @type {Map<string, {frame: string, url: string, pixels: ImageData}>} screen id → the picture it shows */
  pictures: new Map(),
  /** @type {{computer?: any, screen?: any}} the shapes of the parts that are not chips */
  shapes: {},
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
  document.body.dataset.layout = ui.layout;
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
  renderConsole();
  $("#hint").textContent = ui.layout === "console" ? HINTS.console : ui.view === "pcb" ? HINTS.pcb : ui.tool
    ? `Placing ${ui.tool.chip ?? ui.tool.kind}: ${placingHint(ui.tool)}. Esc cancels; Shift-click places several.`
    : HINTS[ui.mode];
}

function placingHint(tool) {
  const shape = shapeOf(tool.kind, tool.chip);
  if (shape?.rows === 2) return "click to drop it across the centre channel";
  if (shape?.rows === 1) return "click where its pins go; the panel hangs off the nearer edge of the board";
  return tool.first ? "click the hole for the second lead" : "click the hole for the first lead";
}

function renderToolbar() {
  for (const button of document.querySelectorAll(".views button")) {
    button.setAttribute("aria-pressed", String(button.dataset.view === ui.view));
  }
  for (const button of document.querySelectorAll(".layouts button")) {
    button.setAttribute("aria-pressed", String(button.dataset.layout === ui.layout));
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

/**
 * The firmware form that is showing, and what it is a form of. It is kept
 * from one redraw to the next for as long as that stays the same: what has
 * been typed into it, and a press on its button, have to outlast the state
 * pushes that arrive several times a second while a computer runs.
 */
let firmwareShown = { id: null, firmware: "", node: null };

function renderSelection() {
  const box = $("#selection");
  // A state push must not pull a field out from under whoever is typing in
  // it. (Not so the firmware form's fields, which are never rebuilt under
  // anyone: the rest of the panel can change around them.)
  const active = document.activeElement;
  if (active instanceof HTMLInputElement && box.contains(active) && active.dataset.part === ui.selected
    && !active.closest(".firmware-form")) return;
  const part = partById(ui.selected);
  if (!part) {
    firmwareShown = { id: null, firmware: "", node: null };
    box.replaceChildren(h("h2", {}, "Selection"), h("p", { class: "muted" }, "Nothing selected."));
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
          type: "number", min: "0.1", step: "any", value: part.ohms, class: "ohms", "data-part": part.id,
          onchange: (event) => {
            event.target.blur();
            update({ ohms: Number(event.target.value) });
          },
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
    case "computer": {
      const now = part.state;
      row("Pin 1", part.at);
      row("Power", now.on ? "on" : now.powered ? "held in reset" : "not powered");
      row("Status", STATUS[now.status] ?? now.status);
      if (now.message) row("", h("span", { class: "detail" }, now.message));
      break;
    }
    case "raspberry_pi": {
      const now = part.state;
      row("Model", "Raspberry Pi 4 Model B");
      row("Pin 1", part.at);
      row("Power", "its own: 5 V, 3.3 V and ground are on its header");
      row("Status", STATUS[now.status] ?? now.status);
      if (now.message) row("", h("span", { class: "detail" }, now.message));
      break;
    }
    case "screen":
      row("Pin 1", part.at);
      row("Power", part.state.powered ? "on" : "not powered");
      row("Picture", part.state.source ? `from ${part.state.source}` : "no signal");
      break;
  }
  const above = [
    h("h2", {}, "Selection"),
    h("h3", {}, `${part.id} `, h("small", {}, part.kind)),
    h("table", { class: "fields" }, ...rows),
  ];
  const below = [];
  if (isComputer(part) || part.kind === "screen") {
    below.push(h("button", { class: "open-console", onclick: () => openConsole(part) }, "Open the console"));
  }
  if (shapeOf(part.kind, part.chip)) {
    below.push(
      h("table", { class: "pins" },
        h("tr", {}, h("th", {}, "Pin"), h("th", {}, "Name"), h("th", {}, "Hole"), h("th", {}, "Level")),
        ...part.pins.map((pin) =>
          h("tr", {}, h("td", {}, String(pin.n)), h("td", {}, pin.name), h("td", {}, pin.hole),
            h("td", { class: `level lv-${pin.level.toLowerCase()}` }, pin.level))),
      ),
    );
  }
  below.push(h("button", { class: "danger", onclick: () => send("remove", { id: part.id }) }, "Remove (Delete)"));

  if (!isComputer(part)) {
    firmwareShown = { id: null, firmware: "", node: null };
    box.replaceChildren(...above, ...below);
    return;
  }
  // The same computer with the same firmware keeps the form it has, which
  // stays where it is in the page: only what is around it is replaced.
  const firmware = JSON.stringify(part.firmware ?? {});
  const form = firmwareShown.node;
  if (form?.parentNode === box && firmwareShown.id === part.id && firmwareShown.firmware === firmware) {
    while (form.previousSibling) form.previousSibling.remove();
    while (form.nextSibling) form.nextSibling.remove();
    form.before(...above);
    form.after(...below);
  } else {
    firmwareShown = { id: part.id, firmware, node: firmwareForm(part) };
    box.replaceChildren(...above, firmwareShown.node, ...below);
  }
}

/**
 * What a computer runs: the names of the files, as the server will look
 * for them, and a button that flashes them and starts the computer afresh.
 */
function firmwareForm(part) {
  const firmware = part.firmware ?? {};
  const fields = isPi(part) ? [
    ["kernel", "Kernel", "A Linux kernel image for the Pi to start in (kernel8.img, Image)"],
    ["dtb", "Device tree", "The Pi's device tree, which a kernel needs (bcm2711-rpi-4-b.dtb)"],
    ["initrd", "File system", "The kernel's initial file system (optional)"],
    ["bootargs", "Boot args", "The kernel's command line (optional)"],
    ["sd", "SD card", "The image of the card in its slot (optional). It is read, never written"],
    ["elf", "Program", "Instead of a kernel: an ELF file, a program with no system under it"],
  ] : [
    ["elf", "Program", "An ELF file: a bare-metal program, or the boot firmware (OpenSBI) for a kernel"],
    ["kernel", "Kernel", "A kernel image for the boot firmware to start (optional)"],
    ["initrd", "File system", "The kernel's initial file system (optional)"],
    ["bootargs", "Boot args", "The kernel's command line (optional)"],
  ];
  const inputs = new Map();
  const flash = async () => {
    const args = { id: part.id };
    for (const [name, input] of inputs) if (input.value.trim()) args[name] = input.value.trim();
    document.activeElement?.blur?.();
    const something = args.elf || args.kernel;
    if (await send("flash", args)) toast(something ? `Flashed ${part.id}; it starts from the beginning.` : `Wiped ${part.id}.`);
  };
  const rows = fields.map(([name, label, about]) => {
    const input = h("input", {
      type: "text", class: "firmware", value: firmware[name] ?? "", title: about, spellcheck: "false",
      "data-part": part.id, "data-field": name,
      onkeydown: (event) => {
        if (event.key === "Enter") flash();
      },
    });
    inputs.set(name, input);
    return h("tr", {}, h("th", {}, label), h("td", {}, input));
  });
  return h("div", { class: "firmware-form" },
    h("h4", {}, "Firmware"),
    h("table", { class: "fields" }, ...rows),
    h("p", { class: "muted" }, "File names on the server's side; a relative one is looked for next to the project."),
    h("button", { class: "flash", onclick: flash }, "Flash and restart"));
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

// --------------------------------------------------------------- console

/** How often the screens and the console are looked at again, in milliseconds. */
const POLL_MS = 150;
/** The most serial output kept on the page, in characters. */
const SERIAL_KEEP = 200_000;

/**
 * What the computer in the console has printed, as far as it has been
 * fetched: of which computer, in which of its starts (`boot`, which the
 * server counts), and up to where.
 */
const serial = { computer: null, boot: null, next: 0, raw: "" };
let connected = false;
let polling = false;
/** Pictures are drawn here on their way to becoming an image on the board. */
const scratch = document.createElement("canvas");

/** Show the board, the console, or both. */
function setLayout(next) {
  if (next === ui.layout || !["board", "split", "console"].includes(next)) return;
  cancelGesture();
  ui.layout = next;
  render();
  // The text has been laid out afresh: go back to its end.
  const text = $("#console-text");
  text.scrollTop = text.scrollHeight;
  // The console alone is there to be typed at; beside the board it waits
  // to be clicked, and without it there is nothing to type at.
  if (next === "console") takeKeys();
  else giveKeysBack();
  pollMachines();
}

/** Open the console on a screen, or on a computer, ready to be typed at. */
function openConsole(part) {
  ui.consoleScreen = part.kind === "screen" ? part.id : null;
  ui.consoleComputer = isComputer(part) ? part.id : null;
  if (ui.layout === "board") {
    setLayout("console");
  } else {
    render();
    takeKeys();
    pollMachines();
  }
}

// ------------------------------------------------------------- typing

/** The computer that would be typed at, if it is running. */
function listener() {
  const computer = partById(consoleTarget().computer);
  return computer?.state.status === "running" ? computer : null;
}

const isTyping = () => document.activeElement === $("#console-keys");

/**
 * The computer that was given the keyboard, by id. Keys go to that one and
 * to no other: if it stops, or the console turns to another computer, they
 * go nowhere until the console is clicked again. (They do not go back to
 * the page by themselves either: whoever is typing a command would find
 * the rest of it deleting parts and pausing the clock.)
 */
let typingAt = null;

/** The computer that keys go to right now, if there is one. */
function typed() {
  const computer = listener();
  return computer && computer.id === typingAt ? computer : null;
}

/** Give the keyboard to the console, if there is a computer to type at. */
function takeKeys() {
  const computer = listener();
  if (ui.layout === "board" || !computer) return;
  typingAt = computer.id;
  $("#console-keys").focus({ preventScroll: true });
  renderTyping();
}

/** Give the keyboard back to the page. */
function giveKeysBack() {
  $("#console-keys").blur();
}

/**
 * What a key sends, as a terminal would send it. Null for the keys that
 * write a character (those arrive as text, whatever the keyboard layout)
 * and for those that are the browser's own.
 */
function keyBytes(event) {
  if (event.metaKey || event.altKey) return null;
  if (event.ctrlKey) {
    // Ctrl+Shift+C and Ctrl+V copy and paste, as they do everywhere on a
    // page; the other control keys are the terminal's: Ctrl+C interrupts.
    const key = event.key.toLowerCase();
    if (event.shiftKey || key === "v" || event.key.length !== 1) return null;
    const code = event.key.toUpperCase().charCodeAt(0);
    return code >= 64 && code <= 95 ? String.fromCharCode(code - 64) : null;
  }
  const named = {
    Enter: "\r", Backspace: "\x7f", Tab: "\t", Escape: "\x1b",
    ArrowUp: "\x1b[A", ArrowDown: "\x1b[B", ArrowRight: "\x1b[C", ArrowLeft: "\x1b[D",
    Home: "\x1b[H", End: "\x1b[F", Insert: "\x1b[2~", Delete: "\x1b[3~", PageUp: "\x1b[5~", PageDown: "\x1b[6~",
  };
  return named[event.key] ?? null;
}

/** Type at the console's computer: the text goes to its serial port. */
async function typeAt(text) {
  const computer = typed();
  if (!computer || !text) return;
  try {
    await api.send("type", { id: computer.id, text });
  } catch (error) {
    // It stopped between the key and its arrival: nothing to say.
    if (error.code !== "not_running") toast(error.message, "error");
    return;
  }
  // What comes back is the computer's own echo: look for it soon, not
  // only when the timer next comes round.
  for (const wait of [40, 110]) setTimeout(pollMachines, wait);
}

function onConsoleKeyDown(event) {
  // A key that an input method is using to put a character together (to
  // pick a candidate, to rub out part of it) is the input method's.
  if (event.isComposing || event.keyCode === 229) return;
  // With nobody listening, Escape is the way out.
  if (event.key === "Escape" && !typed()) {
    event.preventDefault();
    giveKeysBack();
    return;
  }
  const bytes = keyBytes(event);
  if (bytes === null) return; // a character: it arrives as text
  event.preventDefault();
  typeAt(bytes);
}

function onConsoleInput(event) {
  if (event.isComposing) return; // a character still being put together
  const field = $("#console-keys");
  // A terminal's Enter is a carriage return, in pasted text as well.
  const text = field.value.replace(/\r?\n/g, "\r");
  field.value = "";
  typeAt(text);
}

/** Say whether the console has the keyboard, and what would make it so. */
function renderTyping() {
  const typing = isTyping();
  $("#console").classList.toggle("typing", typing);
  const computer = partById(consoleTarget().computer);
  const hint = $("#console-hint");
  if (typing && !typed()) {
    // The keyboard is still here, and what it was given to is not.
    const was = partById(typingAt);
    const what = !typingAt ? "There is no computer to type at"
      : !was ? `${typingAt} is gone`
        : was.state.status !== "running" ? `${typingAt} is not running` : `${typingAt} is not the one showing`;
    hint.textContent = `${what}: what you type goes nowhere. Press Esc to have the keys back`
      + (listener() ? `, or click the console to type at ${listener().id}.` : ".");
  } else if (!computer) hint.textContent = "";
  else if (computer.state.status !== "running") hint.textContent = `${computer.id} is not running: there is nothing to type at.`;
  else if (!typing) hint.textContent = `Click the console to type at ${computer.id}.`;
  else if (!state.running) hint.textContent = `The clock is paused: what you type at ${computer.id} waits.`;
  else hint.textContent = `Keys go to ${computer.id}. Click outside the console to have them back.`;
}

/**
 * The screen and the computer that the console shows, by id. Opened on a
 * screen, it shows that screen and whichever computer sends it a picture;
 * opened on a computer, that computer and a screen wired to it. Opened on
 * neither, the first of each that has anything to show.
 * @returns {{screen: string | null, computer: string | null}}
 */
function consoleTarget() {
  if (!state) return { screen: null, computer: null };
  const screens = state.parts.filter((part) => part.kind === "screen");
  const computers = state.parts.filter(isComputer);
  const showing = (computer) => screens.find((part) => part.state.source === computer.id);
  let screen = screens.find((part) => part.id === ui.consoleScreen) ?? null;
  let computer = computers.find((part) => part.id === ui.consoleComputer) ?? null;
  if (!screen && !computer) screen = screens.find((part) => part.state.source) ?? null;
  if (screen && !computer) computer = computers.find((part) => part.id === screen.state.source) ?? null;
  // A screen with no picture still has a computer's serial port beside it.
  computer ??= computers.find((part) => part.state.status === "running") ?? computers[0] ?? null;
  screen ??= (computer && showing(computer)) ?? (ui.consoleComputer ? null : screens[0]) ?? null;
  return { screen: screen?.id ?? null, computer: computer?.id ?? null };
}

// What a terminal would not show as text: color and cursor sequences, a
// window title, and the other things that start with an escape.
const ESCAPES = /(\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-Z\\^-~])/;
// The start of one of those, at the very end: the rest is yet to come.
const HALF_ESCAPE = /\x1b(?:\[[0-?]{0,32}[ -/]{0,4}|\][^\x07\x1b]{0,256}\x1b?|[ -/]{0,4})?$/;
// The few of them that change what the text is: rubbing out (the rest of
// the line, its start, all of it, the rest of the screen), and the cursor
// moving: along its row, and from row to row.
const EDIT = /^\x1b\[(\d{0,4})([KJABCD])$/;
// In the text itself: what moves the cursor, and what shows nothing.
const MOVES = /([\n\r\x08])/;
const UNSHOWN = /[\x00-\x08\x0a-\x1f]/g;
// How wide a terminal is, as far as anything that prints to one can tell
// when nothing says otherwise (and on a serial port nothing does). A shell
// goes by it: when what is typed reaches the last column it carries on in
// the next row, and comes back up to change what was typed.
const COLUMNS = 80;

/** Serial output as the text a terminal would end up showing. */
function plainText(raw) {
  // A terminal's rows, as many as have been printed on; whether each
  // carries on from the one above, which is one line of text too long for a
  // row; and the cursor. `held` is the cursor after the last column has been
  // printed in: it waits there, and the next character begins the next row.
  const rows = [[]];
  const carries = [false];
  let at = 0;
  let column = 0;
  let held = false;
  // What has arrived may stop in the middle of an escape sequence: that is
  // not shown by halves.
  raw.replace(HALF_ESCAPE, "").split(ESCAPES).forEach((piece, n) => {
    if (n % 2) {
      const edit = EDIT.exec(piece);
      if (!edit) return;
      const [, count, what] = edit;
      const times = Math.max(Number(count || 1), 1);
      const row = rows[at];
      if ("ABCD".includes(what)) {
        held = false;
        if (what === "A") at = Math.max(at - times, 0);
        else if (what === "B") at = Math.min(at + times, rows.length - 1); // down, as far as there are rows
        else if (what === "C") column = Math.min(column + times, COLUMNS - 1);
        else column = Math.max(column - times, 0);
      } else if (count === "" || count === "0") { // K or J: from the cursor on, and for J the rows below
        row.length = Math.min(row.length, column);
        if (what === "J") {
          rows.length = at + 1;
          carries.length = at + 1;
        }
      } else if (what === "K" && count === "1") { // up to the cursor
        row.fill(" ", 0, column + 1);
      } else if (what === "K" && count === "2") { // the whole row; the cursor stays
        row.length = 0;
      }
      if ("KJ".includes(what) && row.length < COLUMNS && at + 1 < rows.length) {
        // A row that no longer reaches the last column does not go on in
        // the next one: that is a line of its own again.
        carries[at + 1] = false;
      }
      return;
    }
    piece.split(MOVES).forEach((part, m) => {
      if (m % 2 === 0) {
        // Text goes where the cursor is, over what is there, and on into
        // the next row when this one is full.
        for (const character of part.replace(UNSHOWN, "")) {
          if (held) {
            at += 1;
            column = 0;
            held = false;
            if (at === rows.length) {
              rows.push([]);
              carries.push(true);
            }
            carries[at] = true;
          }
          const row = rows[at];
          while (row.length < column) row.push(" "); // the cursor was moved out past the text
          row[column] = character;
          if (column === COLUMNS - 1) held = true;
          else column += 1;
        }
      } else if (part === "\n") { // down a row, a new one at the bottom, and to its start
        at += 1;
        column = 0;
        held = false;
        if (at === rows.length) {
          rows.push([]);
          carries.push(false);
        }
      } else if (part === "\r") { // back to the start of the row, which stays as it is
        column = 0;
        held = false;
      } else { // a backspace: one back, rubbing nothing out
        column = Math.max(column - 1, 0);
        held = false;
      }
    });
  });
  const lines = [];
  rows.forEach((row, n) => {
    if (carries[n] && lines.length) lines[lines.length - 1] += row.join("");
    else lines.push(row.join(""));
  });
  return lines.join("\n");
}

function renderConsole() {
  if (ui.layout === "board") return;
  const target = consoleTarget();
  const screen = partById(target.screen);
  const computer = partById(target.computer);

  const computers = state.parts.filter(isComputer);
  const picker = $("#console-computer");
  picker.hidden = computers.length < 2;
  if (picker !== document.activeElement) {
    picker.replaceChildren(...computers.map((part) => h("option", { value: part.id, selected: part.id === target.computer }, part.id)));
  }
  const status = $("#console-status");
  status.className = computer ? `status-${computer.state.status}` : "";
  status.textContent = computer
    ? `${computer.id}: ${STATUS[computer.state.status] ?? computer.state.status}`
    : "There is no computer on the board.";
  status.title = computer?.state.message ?? "";

  // A screen shows what it is sent; a Raspberry Pi shows its own display,
  // which is not wired through the board.
  const own = !screen && isPi(computer);
  const shown = own ? computer : screen;
  const picture = own ? ui.pictures.get(computer.id) : screen?.state.source ? ui.pictures.get(screen.id) : null;
  const canvas = /** @type {HTMLCanvasElement} */ ($("#console-canvas"));
  const words = $("#console-words");
  canvas.hidden = !picture?.pixels;
  words.hidden = !canvas.hidden;
  if (picture?.pixels && canvas.dataset.frame !== `${shown.id} ${picture.frame}`) {
    canvas.dataset.frame = `${shown.id} ${picture.frame}`;
    canvas.width = picture.pixels.width;
    canvas.height = picture.pixels.height;
    canvas.getContext("2d").putImageData(picture.pixels, 0, 0);
  }
  words.textContent = !screen && !computer ? "Put a computer and a screen on the board."
    : own ? (computer.state.status === "running" ? "Waiting for the picture…" : `${computer.id} is not running: its display is dark.`)
      : !screen ? `No screen is wired to the VIDEO pin of ${computer.id}.`
        : !screen.state.powered ? `${screen.id} has no power.`
          : !screen.state.source ? `${screen.id} has no signal.`
            : "Waiting for the picture…";
  $("#console-screen-name").textContent = own ? `${computer.id}'s own display`
    : screen ? `${screen.id}${screen.state.source ? `, showing ${screen.state.source}` : ""}` : "";
  renderTyping();
  renderSerial();
}

function renderSerial() {
  const pre = $("#console-text");
  const text = plainText(serial.raw);
  if (pre.dataset.shown === text) return;
  // Follow the output, unless the reader has scrolled back up it.
  const following = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 40;
  pre.dataset.shown = text;
  pre.textContent = text || "Nothing has been printed on the serial port yet.";
  pre.classList.toggle("empty", !text);
  if (following) pre.scrollTop = pre.scrollHeight;
}

/** Fetch the picture on a screen, if it is another one than is showing. */
async function fetchPicture(id) {
  const had = ui.pictures.get(id);
  const response = await fetch(`/api/screen/${encodeURIComponent(id)}?seen=${had?.frame ?? ""}`, { cache: "no-store" });
  if (response.status === 304) return;
  if (response.status !== 200) {
    if (ui.pictures.delete(id)) render();
    return;
  }
  const [width, height] = ["x-width", "x-height"].map((name) => Number(response.headers.get(name)));
  const pixels = new ImageData(new Uint8ClampedArray(await response.arrayBuffer()), width, height);
  // The board draws with SVG, which takes an image, not pixels. (Made even
  // while the board is out of sight: an export is of the board.)
  scratch.width = width;
  scratch.height = height;
  scratch.getContext("2d").putImageData(pixels, 0, 0);
  const picture = { frame: response.headers.get("x-frame") ?? "", pixels, url: scratch.toDataURL("image/png") };
  ui.pictures.set(id, picture);
  // Swap the new picture in where the old one is drawn; redraw only if
  // there was none.
  const drawn = document.querySelector(`#board [data-part="${CSS.escape(id)}"] .screen-picture`);
  if (drawn) {
    drawn.setAttribute("href", picture.url);
    if (ui.layout !== "board") renderConsole();
  } else if (partById(id)?.kind === "screen") {
    render();
  } else if (ui.layout !== "board") {
    // A Pi's own picture: it is in the console and nowhere on the board.
    renderConsole();
  }
}

/** Fetch what the console's computer has printed since the last look. */
async function fetchSerial() {
  const computer = partById(consoleTarget().computer);
  const boot = computer?.state.boot ?? null;
  if (serial.computer !== (computer?.id ?? null) || serial.boot !== boot) {
    Object.assign(serial, { computer: computer?.id ?? null, boot, next: 0, raw: "" });
  }
  if (computer && boot !== null) {
    const asked = { computer: computer.id, boot, from: serial.next };
    const reply = await api.send("console", { id: asked.computer, from: asked.from });
    // The console may have been turned to something else while this was on
    // its way, and the computer may have started over: then the answer is
    // to a question nobody is asking any more.
    if (serial.computer !== asked.computer || serial.boot !== asked.boot || serial.next !== asked.from) return;
    if (reply.boot !== asked.boot) {
      Object.assign(serial, { next: 0, raw: "" });
    } else {
      if (reply.from !== asked.from) serial.raw = ""; // some of it is gone: start from what there is
      serial.raw = (serial.raw + reply.text).slice(-SERIAL_KEEP);
      serial.next = reply.next;
    }
  }
  renderSerial();
}

/** Look at the screens and the console again. Runs on a timer. */
async function pollMachines() {
  if (polling || !state || !connected) return;
  polling = true;
  try {
    for (const part of state.parts) {
      if (part.kind === "screen" && part.state.source) await fetchPicture(part.id);
      // A Pi's picture is for its console: nothing on the board shows it.
      if (isPi(part) && part.state.status === "running" && ui.layout !== "board"
        && part.id === consoleTarget().computer) await fetchPicture(part.id);
    }
    if (ui.layout !== "board") await fetchSerial();
  } catch {
    // The server has gone away; the connection says so, and comes back.
  } finally {
    polling = false;
  }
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

/** A hole in the terminal area, as opposed to one on a power rail. */
const isTerminal = (id) => /^[A-J]\d+$/.test(id);

/**
 * The shape of a part that is placed whole, by the hole of its pin 1,
 * rather than lead by lead. Two rows of pins across the centre channel (a
 * chip, a display, a computer: `pins` in all, `width` hole pitches apart),
 * or one row of `pins` (a screen). Null for two-lead parts.
 */
function shapeOf(kind, chipName) {
  // A seven-segment display sits like a 10-pin, 0.6" wide DIP.
  if (kind === "seven_segment") return { rows: 2, pins: 10, width: 6 };
  if ((kind === "computer" || kind === "raspberry_pi") && ui.shapes[kind]) {
    return { rows: 2, pins: ui.shapes[kind].pins.length, width: ui.shapes[kind].width };
  }
  if (kind === "screen" && ui.shapes.screen) return { rows: 1, pins: ui.shapes.screen.pins.length };
  if (kind !== "chip") return null;
  const chip = ui.library.get(chipName);
  return chip ? { rows: 2, pins: chip.pins.length, width: chip.width } : null;
}

/** Where the pins of a shape land when pin 1 is in `at`. */
function shapeHoles(shape, at) {
  return shape.rows === 2 ? dipHoles(layout, at, shape.pins, shape.width) : rowHoles(layout, at, shape.pins);
}

/** What the preview of a shape is drawn as. */
const ghostKind = (shape) => (shape.rows === 2 ? "chip" : "row");

/** The `place` arguments for dropping a shaped part with pin 1 in `at`. */
function shapePlacement(tool, at) {
  return tool.kind === "chip" ? { kind: "chip", chip: tool.chip, at } : { kind: tool.kind, at };
}

/** Pin-1 hole for a shaped part dropped with its middle under the pointer. */
function shapeAnchor(event, shape) {
  if (shape.rows === 1) {
    const under = view.holeAt(event, Infinity, isTerminal);
    if (!under) return null;
    const column = clamp(Number(under.slice(1)) - Math.floor((shape.pins - 1) / 2), 1, layout.cols - shape.pins + 1);
    return `${under[0]}${column}`;
  }
  // Pin 1 goes in the lower block; a 0.3" package has only row F to offer.
  const rows = shape.width === 3 ? ["F"] : ["F", "G", "H", "I"];
  const under = view.holeAt(event, Infinity, (id) => rows.includes(id[0]) && isTerminal(id));
  if (!under) return null;
  const half = shape.pins / 2;
  const column = clamp(Number(under.slice(1)) - Math.floor((half - 1) / 2), 1, layout.cols - half + 1);
  return `${under[0]}${column}`;
}

function moveTool(event) {
  const tool = ui.tool;
  const shape = shapeOf(tool.kind, tool.chip);
  if (shape) {
    const at = shapeAnchor(event, shape);
    if (!at) return;
    const holes = shapeHoles(shape, at) ?? [at];
    preview("place", shapePlacement(tool, at), { kind: ghostKind(shape), holes });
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
  const shape = shapeOf(tool.kind, tool.chip);
  if (shape) {
    const at = shapeAnchor(event, shape);
    if (!at) return;
    args = shapePlacement(tool, at);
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

  const shape = shapeOf(part.kind, part.chip);
  if (shape?.rows === 1) {
    // A row of pins goes wherever it is dragged: any row, any column it fits.
    const from = view.pos(part.at);
    const under = view.nearest({ x: from.x + dx, y: from.y + dy }, Infinity, isTerminal);
    const column = clamp(Number(under.slice(1)), 1, layout.cols - shape.pins + 1);
    args = { at: `${under[0]}${column}` };
    holes = shapeHoles(shape, args.at) ?? [];
    if (args.at === part.at) args = null;
  } else if (shape) {
    const half = shape.pins / 2;
    const row = part.at[0];
    // Pins count rightwards from pin 1 in the lower block, leftwards in the upper.
    const [low, high] = "FGHIJ".includes(row) ? [1, layout.cols - half + 1] : [half, layout.cols];
    const column = clamp(Number(part.at.slice(1)) + Math.round(dx / P), low, high);
    args = { at: `${row}${column}` };
    holes = shapeHoles(shape, args.at) ?? [];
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
  preview("update", { id: part.id, ...args }, { kind: shape ? ghostKind(shape) : part.kind, holes });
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

/** The last press on a part: which part, and when. */
let lastPress = { id: null, time: -Infinity };

/**
 * Whether this press is the second of a double click on a screen or a
 * computer, which opens its console. (Told from the presses themselves:
 * the board is redrawn between them, so the browser's own double click
 * would have to find the same element twice, and there is none.)
 */
function opensConsole(part, event) {
  const twice = Boolean(part) && lastPress.id === part.id && event.timeStamp - lastPress.time < 450;
  // The second press of a pair is not the first of another.
  lastPress = { id: part?.id ?? null, time: twice ? -Infinity : event.timeStamp };
  if (!twice || (part.kind !== "screen" && !isComputer(part))) return false;
  cancelGesture();
  openConsole(part);
  return true;
}

function onPointerDown(event) {
  if (!view || !state || event.button !== 0) return;
  event.preventDefault();
  // A press on the board is for the board: the console lets go of the keys.
  // (Said here, because preventDefault above keeps the browser from saying it.)
  giveKeysBack();
  const node = event.target.closest?.("[data-part]");
  const part = node ? partById(node.dataset.part) : null;
  if (opensConsole(part, event)) return;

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
    if (part?.kind === "wire" && !ui.wireFrom) {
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
  // A click on a screen's panel or on a computer is not a click on a hole:
  // the first press of a double click would leave a signal clipped on.
  if (part?.kind === "screen" || isComputer(part)) return;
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
  giveKeysBack();
  const node = event.target.closest?.("[data-part]");
  const part = node ? partById(node.dataset.part) : null;
  if (opensConsole(part, event)) return;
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
  if (key === "1" || key === "2" || key === "3") {
    // The console may take the keyboard as it opens: this key is not for it.
    event.preventDefault();
    setLayout(["board", "split", "console"][Number(key) - 1]);
    return;
  }
  if (key === "escape" && ui.layout === "console") {
    setLayout("board");
    return;
  }
  if (key === "b" || key === "p") {
    setView(key === "p" ? "pcb" : "breadboard");
    return;
  }
  if (key === " ") {
    event.preventDefault();
    toggleRun();
    return;
  }
  if (ui.view !== "breadboard" || ui.layout === "console") return; // the rest are for editing the breadboard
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
      if (ui.mode === "component" && part && shapeOf(part.kind, part.chip)?.rows === 2) {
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
  ui.shapes = { computer: library.computer, raspberry_pi: library.raspberry_pi, screen: library.screen };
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
  // A screen that has lost its signal shows nothing, at once.
  for (const id of [...ui.pictures.keys()]) {
    const part = partById(id);
    const has = isPi(part) ? part.state.status === "running" : Boolean(part?.state?.source);
    if (!has) ui.pictures.delete(id);
  }
  render();
  pollMachines();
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
    setConnected(connected);
    const status = $("#status");
    status.className = connected ? "connected" : "disconnected";
    status.textContent = connected ? "" : "reconnecting…";
    status.title = connected ? "Connected to the server" : "Lost the connection to the server; retrying";
  },
});

function setConnected(now) {
  connected = now;
  // The server that comes back may be another one, whose computers count
  // their starts from one again: nothing fetched so far says anything
  // about what it has. (What is showing stays until there is something new.)
  if (!now) Object.assign(serial, { computer: null, boot: null, next: 0, raw: "" });
}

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
for (const button of document.querySelectorAll(".layouts button")) {
  button.addEventListener("click", () => setLayout(button.dataset.layout));
}
const consoleKeys = $("#console-keys");
consoleKeys.addEventListener("keydown", onConsoleKeyDown);
consoleKeys.addEventListener("input", onConsoleInput);
consoleKeys.addEventListener("compositionend", onConsoleInput);
consoleKeys.addEventListener("focus", () => {
  // Reached some other way than by a click on the console (the Tab key):
  // then it is the computer that is showing that is typed at.
  if (!typed()) typingAt = listener()?.id ?? null;
  renderTyping();
});
consoleKeys.addEventListener("blur", renderTyping);
// A click anywhere in the console gives it the keyboard, unless the click
// was the end of selecting some of its text, or was on the computer picker.
$("#console").addEventListener("click", (event) => {
  if (event.target instanceof HTMLSelectElement || !getSelection()?.isCollapsed) return;
  takeKeys();
});
$("#console-computer").addEventListener("change", (event) => {
  ui.consoleComputer = event.target.value;
  ui.consoleScreen = null;
  render();
  pollMachines();
});
setInterval(pollMachines, POLL_MS);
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
    setLayout,
    openConsole,
    startTool,
    exportBoard: (format) => exportBoard(showing(), format),
    get state() { return state; },
    get view() { return view; },
    get pcb() { return pcb; },
    get console() { return { ...consoleTarget(), text: plainText(serial.raw), typing: isTyping(), typed: typed()?.id ?? null }; },
    plainText,
  },
});
