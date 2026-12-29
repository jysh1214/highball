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
//   wire       holes react (start and end wires, move an end); parts fade
//   interact   the circuit reacts (buttons, switches, signal drivers)
//
// There are two views of the one circuit. The breadboard is where it is
// built, and all of the above happens there. The circuit board is laid out
// from it by the server: it cannot be edited, but it is just as live.
//
// And there are three layouts of the page: the board alone, the console of
// a computer on the board alone (what it prints on its serial port, and its
// screen if it is of a kind that has one), or the two side by side. The
// console can be typed at: while it has the keyboard, keys are for the
// computer and not for the page.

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

/**
 * The two ends of a wire, by the names of its fields. An end is dragged to
 * another hole in Wire mode, as a lead of a part is in Component mode.
 */
const WIRE_ENDS = ["from", "to"];
/** The leads of a part that can be moved one at a time, by their field names. */
const leadsOf = (part) => LEADS[part.kind] ?? (part.kind === "wire" ? WIRE_ENDS : undefined);

const BASIC_PARTS = [
  ["power", "Power supply", "5 V and ground, one lead each"],
  ["resistor", "Resistor", "1 kΩ; change the value after placing"],
  ["led", "LED", "First click is the anode (+)"],
  ["seven_segment", "7-segment display", "One digit, common cathode"],
  ["button", "Push button", "Closed only while held"],
  ["switch", "Toggle switch", "Stays where you put it"],
  ["computer", "Computer", "A 64-bit RISC-V module: flash a program into it, or Linux"],
  ["raspberry_pi", "Raspberry Pi 4", "A real one, by the 40 pins of its header: Linux, or a program of its own. It brings its own power"],
  // Named as the library names it: an ESP32-DevKitC V4.
  ["esp32", null, "A real one, on its two rows of 19 pins: the image of its flash, or a program of its own. It brings its own power, and wires go under its board"],
  ["screen", "Screen", "640 × 480, for a computer's VIDEO pin. Double-click it for the console"],
];

const HINTS = {
  component: "Pick a part on the left and click the board to place it. Drag a part to move it. R turns the selected chip around; Delete removes the selected part.",
  wire: "Click a hole, then another, to run a wire between them. Click a wire to select it; Delete removes it, and dragging one of its ends moves that end.",
  interact: "Press buttons and flip switches. Click a hole to drive it to 1, again for 0, again to let go. Shift-click for a 1 Hz clock.",
  pcb: "A circuit board laid out from the circuit: press buttons, flip switches, point at copper to see its net. Edit on the Breadboard.",
  console: "The console of a computer on the board: its screen, and what it prints on its serial port. Click it to type. Board and Split, in the toolbar, bring the board back.",
  // The same for an ESP32, which has no screen.
  serial: "The console of a computer on the board: what it prints on its serial port. Click it to type. Board and Split, in the toolbar, bring the board back.",
};

/** The kinds of part that are computers: the module, a Raspberry Pi, an ESP32. */
const COMPUTERS = ["computer", "raspberry_pi", "esp32"];
/** Whether a part is a computer of some kind. */
const isComputer = (part) => COMPUTERS.includes(part?.kind);
/** A Raspberry Pi shows its picture by itself: it has no pin for a screen. */
const isPi = (part) => part?.kind === "raspberry_pi";
/** An ESP32 has no picture at all: its console is its serial port. */
const isEsp32 = (part) => part?.kind === "esp32";

/** The two buttons on an ESP32's own board, by the names that `press` has for them: what each does. */
const ESP32_BUTTONS = {
  en: "EN button: holds it in reset",
  boot: "Boot button: puts GPIO0 at ground",
};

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
  /**
   * The library's entries for the parts that are not chips: their pins, and
   * how wide they are.
   * @type {{computer?: any, raspberry_pi?: any, esp32?: any, screen?: any}}
   */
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
  /**
   * The buttons being held down, each by the pointer that holds it: one
   * finger may hold Boot while another presses EN. As `press` and `release`
   * name them: a push button by its id, one of the two on an ESP32's own
   * board by its name too.
   * @type {Map<number, {id: string, button?: string}>}
   */
  pressed: new Map(),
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
/**
 * Where the pointer is, in the window's own pixels, on a view or not: a view
 * can come to be under a pointer that rests. Null while there is none on the
 * page.
 * @type {null | {clientX: number, clientY: number}}
 */
let pointer = null;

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

/**
 * Give an element the contents that it is to have now. What it has of them
 * already stays where it is, and is only brought up to date.
 *
 * The panels are drawn afresh at every state push, which is many times a
 * second while a circuit runs. A button that is replaced by its like loses
 * what was going on with it: a press (the browser makes no click of it when
 * the pointer is let go), the keyboard, text that is marked.
 *
 * Something old is taken for something new if both have the same tag and the
 * same `data-key`, and it keeps the handlers that it has. So a key is needed
 * wherever the next redraw may have something else in the same place: it says
 * what the button there does, and to what, or what the line is about.
 */
function fill(node, ...wanted) {
  const old = [...node.childNodes];
  const now = wanted.map((next) => {
    const n = old.findIndex((one) => one.nodeName === next.nodeName && one.dataset?.key === next.dataset?.key);
    return n < 0 ? next : renew(old.splice(n, 1)[0], next);
  });
  for (const gone of old) gone.remove();
  now.forEach((one, n) => {
    if (node.childNodes[n] !== one) node.insertBefore(one, node.childNodes[n] ?? null);
  });
}

/** Make an element, or a piece of text, look the same as another, which it stands in for from now on. */
function renew(node, next) {
  if (node instanceof Text) {
    // (To set it to what it is already would unmark what is marked in it.)
    if (node.data !== next.data) node.data = next.data;
    return node;
  }
  for (const name of node.getAttributeNames()) if (!next.hasAttribute(name)) node.removeAttribute(name);
  for (const name of next.getAttributeNames()) {
    const value = next.getAttribute(name);
    if (node.getAttribute(name) !== value) node.setAttribute(name, value);
  }
  // (What has been typed into a field is not in its attribute.)
  if (node instanceof HTMLInputElement && node.value !== next.value) node.value = next.value;
  fill(node, ...next.childNodes);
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
/** The part that a hole is under, by its id, if only the end of a wire fits there: an ESP32's board or its antenna. */
const boardOver = (hole) => view?.under.get(hole) ?? null;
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
 * Show where a placement or a wire would go and ask the server (with a dry
 * run) whether it is allowed. The outline is drawn straight away from a
 * local guess; its color follows when the verdict arrives.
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
    // (`wire_only`: the holes that an ESP32's board would stand over.)
    verdict = { valid: true, holes: result.holes ?? ghost.holes, under: result.wire_only, message: "" };
  } catch (error) {
    verdict = { valid: false, holes: ghost.holes, message: error.message };
  }
  if (seq !== previewSeq) return; // the pointer has moved on
  previewValid = verdict.valid;
  view.drawGhost({ ...ghost, holes: verdict.holes, under: verdict.under, valid: verdict.valid });
  const hover = $("#hover");
  hover.classList.toggle("error", !verdict.valid);
  if (!verdict.valid) hover.textContent = verdict.message;
  else showPointed(); // (why the last place was refused may still stand there)
}

// --------------------------------------------------------------- rendering

function render() {
  if (!view || !state) return;
  document.body.dataset.layout = ui.layout;
  $("#board").dataset.mode = ui.mode;
  $("#board").classList.toggle("placing", Boolean(ui.tool));
  view.update(state, ui);
  if (ui.view === "pcb") pcbView?.update(state, ui.shapes);
  renderToolbar();
  renderPaletteState();
  renderSelection();
  renderPcbInfo();
  renderDiagnostics();
  renderSignals();
  renderConsole();
  const hint = ui.layout === "console" ? (canHaveScreen() ? HINTS.console : HINTS.serial) : ui.view === "pcb" ? HINTS.pcb : ui.tool
    ? `Placing ${ui.tool.chip ?? ui.tool.kind}: ${placingHint(ui.tool)}. Esc cancels; Shift-click places several.`
    : modeHint();
  $("#hint").textContent = hint;
  // The status bar has one line, which cuts a long hint short in a narrow
  // window: all of it is here.
  $("#hint").title = hint;
  showPointed();
  // All of the parts have been drawn anew. A finger that is put down goes, in
  // Firefox, by what has been laid out, and finds none of them until they have
  // been: which is done here and now, by asking for their place.
  showing().getBoundingClientRect();
}

/**
 * The hint for the mode, and what the look of an ESP32 does not say by
 * itself: that the holes that show through its board are there to be
 * clicked, and that its two buttons are.
 */
function modeHint() {
  const hint = HINTS[ui.mode];
  if (!state.parts.some((part) => part.wire_only)) return hint;
  if (ui.mode === "wire") return `${hint} The holes under an ESP32's board take the end of a wire as well.`;
  if (ui.mode === "interact") return `${hint} The holes under an ESP32's board work too, and so do its EN and Boot buttons.`;
  return hint;
}

function placingHint(tool) {
  const shape = shapeOf(tool.kind, tool.chip);
  if (shape?.board) return `click to drop it across the board, pin 1 in row ${pinRows(shape).join(" or ")}; the holes under it stay open to wires`;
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
  $(".layouts [data-layout='console']").title =
    `The console of a computer on the board: ${canHaveScreen() ? "its screen and its serial port" : "its serial port"} (3)`;
  // The modes are ways of editing the breadboard.
  for (const button of document.querySelectorAll(".modes button")) {
    button.setAttribute("aria-pressed", String(ui.view === "breadboard" && button.dataset.mode === ui.mode));
    button.disabled = ui.view !== "breadboard";
  }
  $("#undo").disabled = !state.can_undo;
  $("#redo").disabled = !state.can_redo;
  $("#run").textContent = state.running ? "Pause" : "Run";
  $("#run").classList.toggle("paused", !state.running);
  renderTime();
  const speed = $("#speed");
  const match = [...speed.options].find((option) => Number(option.value) === state.speed);
  if (match) speed.value = match.value;
  $("#save").title = state.file ? `Save to ${state.file} (Ctrl+S)` : "Download the project as a file (Ctrl+S)";
  document.title = state.file ? `${state.file.split("/").pop()} · highball` : "highball";
}

/** The simulated time: the first digits of it, and in the tooltip all of them. */
function renderTime() {
  const time = $("#time");
  time.textContent = shortTime(state.time_ps);
  time.title = `Simulated time: ${state.time}`;
}

function renderPalette() {
  const palette = h("div", {}, h("h2", {}, "Parts"));
  for (const [kind, label, about] of BASIC_PARTS) {
    const name = label ?? ui.shapes[kind]?.title ?? kind;
    palette.append(h("button", { class: "palette-item", "data-kind": kind, title: about, onclick: () => startTool({ kind }) }, name));
  }
  palette.append(h("h2", {}, "Chips"));
  for (const chip of ui.library.values()) {
    palette.append(
      h("button", {
        "data-key": `chip ${chip.name}`,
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
  fill($("#palette"), ...palette.childNodes);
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
 * How many projects have been opened, or begun, while the page was open. A
 * part is told from another by its name, but only within one project: the
 * next has a PWR1 of its own, as like as not in the same holes.
 */
let projects = 0;

function renderSelection() {
  const box = $("#selection");
  const part = partById(ui.selected);
  if (!part) {
    const said = !typedAbout ? "Nothing selected."
      : `${typedAbout} went while you were typing about it: what you type goes nowhere. Press Esc to have the keys back.`;
    fill(box, h("h2", {}, "Selection"), h("p", { class: "muted" }, said));
    return;
  }
  // Which part this is about, for the keys of what does something to it.
  const about = `${projects} ${part.id}`;
  // A state push must not put anything else in a field that somebody is
  // typing in. (Not so the firmware form's fields, which keep what is typed
  // into them: the rest of the panel can change around them.)
  if (document.activeElement?.dataset.key === `ohms ${about}`) return;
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
          "data-key": `ohms ${about}`,
          type: "number", min: "0.1", step: "any", value: part.ohms, class: "ohms",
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
    case "esp32": {
      const now = part.state;
      row("Board", ui.shapes.esp32?.title ?? "ESP32");
      row("Pin 1", part.at);
      row("Power", now.on ? "its own: 3.3 V, 5 V and ground are on its pins" : "its own; held in reset while EN reads 0");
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
    h("table", { "data-key": `fields ${about}`, class: "fields" }, ...rows),
  ];
  const below = [];
  if (isComputer(part) || part.kind === "screen") {
    below.push(h("button", { "data-key": `console ${about}`, class: "open-console", onclick: () => openConsole(part) }, "Open the console"));
  }
  if (shapeOf(part.kind, part.chip)) {
    // What is printed beside a pin on the board, where that is another
    // word than the pin's name (an ESP32's GPIO36 is marked VP).
    const printed = (pin) => {
      const label = ui.shapes[part.kind]?.pins?.[pin.n - 1]?.label;
      return label && !pin.name.includes(label) ? `${pin.name} (${label})` : pin.name;
    };
    below.push(
      h("table", { class: "pins" },
        h("tr", {}, h("th", {}, "Pin"), h("th", {}, "Name"), h("th", {}, "Hole"), h("th", {}, "Level")),
        ...part.pins.map((pin) =>
          h("tr", {}, h("td", {}, String(pin.n)), h("td", {}, printed(pin)), h("td", {}, pin.hole),
            h("td", { class: `level lv-${pin.level.toLowerCase()}` }, pin.level))),
      ),
    );
  }
  below.push(h("button", { "data-key": `remove ${about}`, class: "danger", onclick: () => send("remove", { id: part.id }) }, "Remove (Delete)"));

  if (!isComputer(part)) {
    fill(box, ...above, ...below);
    return;
  }
  // The same computer with the same firmware keeps the form that is showing,
  // as it is: with what has been typed into it, which is not to be lost to
  // the state pushes that arrive while a computer runs. And so does one that
  // somebody else has flashed meanwhile, for as long as the keyboard is in
  // the form: the rest of what is typed would go to the page, as shortcuts.
  // (With nothing typed yet, it names what the computer has now.)
  const key = `firmware ${about} ${JSON.stringify(part.firmware ?? {})}`;
  const shown = box.querySelector(".firmware-form");
  const same = shown?.dataset.key === key;
  const field = shown?.contains(document.activeElement) ? document.activeElement : null;
  const typing = field && shown.dataset.key.startsWith(`firmware ${about} `);
  if (typing && !same && !hasBeenTypedIn(shown)) {
    // All of a name may be marked, for another to be typed in its place.
    const marked = field.value && field.selectionStart === 0 && field.selectionEnd === field.value.length;
    renew(shown, firmwareForm(part, key));
    if (marked) field.select();
  }
  fill(box, ...above, same || typing ? shown : firmwareForm(part, key), ...below);
}

/** Whether a form says anything else than what it was made with. */
function hasBeenTypedIn(form) {
  return [...form.querySelectorAll("input")].some((input) => input.value !== input.defaultValue);
}

/**
 * What a computer runs: the names of the files, as the server will look
 * for them, and a button that flashes them and starts the computer afresh.
 */
function firmwareForm(part, key) {
  const firmware = part.firmware ?? {};
  const fields = isPi(part) ? [
    ["kernel", "Kernel", "A Linux kernel image for the Pi to start in (kernel8.img, Image)"],
    ["dtb", "Device tree", "The Pi's device tree, which a kernel needs (bcm2711-rpi-4-b.dtb)"],
    ["initrd", "File system", "The kernel's initial file system (optional)"],
    ["bootargs", "Boot args", "The kernel's command line (optional)"],
    ["sd", "SD card", "The image of the card in its slot (optional). It is read, never written"],
    ["elf", "Program", "Instead of a kernel: an ELF file, a program with no system under it"],
  ] : isEsp32(part) ? [
    ["image", "Image", "The image of its flash, as ESP-IDF, Arduino or MicroPython make it (merged-binary.bin, NAME.ino.merged.bin)"],
    ["elf", "Program", "Instead of an image: an ELF file, a program with nothing under it"],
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
    const something = args.elf || args.kernel || args.image;
    if (await send("flash", args)) toast(something ? `Flashed ${part.id}; it starts from the beginning.` : `Wiped ${part.id}.`);
  };
  const rows = fields.map(([name, label, about]) => {
    const input = h("input", {
      type: "text", class: "firmware", value: firmware[name] ?? "", title: about, spellcheck: "false",
      "data-field": name,
      onkeydown: (event) => {
        if (event.key === "Enter") flash();
      },
    });
    inputs.set(name, input);
    return h("tr", {}, h("th", {}, label), h("td", {}, input));
  });
  return h("div", { "data-key": key, class: "firmware-form" },
    h("h4", {}, "Firmware"),
    h("table", { class: "fields" }, ...rows),
    h("p", { class: "muted" }, "File names on the server's side; a relative one is looked for next to the project."),
    h("button", { class: "flash", onclick: flash }, "Flash and restart"));
}

function renderPcbInfo() {
  fill($("#pcb-info"), ...pcbInfo().childNodes);
}

/** What the circuit board came to: its size and how much copper it took. */
function pcbInfo() {
  const box = h("div", {}, h("h2", {}, "Circuit board"));
  if (ui.view !== "pcb") return box;
  if (!pcb) {
    box.append(h("p", { class: "muted" }, "Laying out the board…"));
    return box;
  }
  const stats = pcb.stats;
  if (stats.parts === 0) {
    box.append(h("p", { class: "muted" }, "Nothing to lay out yet: put some parts on the breadboard first."));
    return box;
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
  return box;
}

function renderDiagnostics() {
  const serious = state.diagnostics.filter((d) => d.severity !== "info").length;
  const heading = h("h2", {}, "Diagnostics", serious ? h("span", { class: "count" }, String(serious)) : null);
  if (state.diagnostics.length === 0) {
    fill($("#diagnostics"), heading, h("p", { class: "muted" }, "No problems found."));
    return;
  }
  fill($("#diagnostics"), heading,
    h("ul", {},
      ...state.diagnostics.map((diagnostic) =>
        h("li", {
          // What it is about, and not what it says: there can be levels in that.
          "data-key": JSON.stringify([diagnostic.code, diagnostic.parts, diagnostic.nets]),
          class: `sev-${diagnostic.severity}`,
          title: diagnostic.code,
          onclick: () => {
            const target = (diagnostic.parts ?? [])[0];
            if (!partById(target)) return;
            ui.selected = target;
            render();
          },
        }, diagnostic.message)),
    ),
  );
}

function renderSignals() {
  const heading = h("h2", {}, "Signals");
  if (state.drivers.length === 0 && state.probes.length === 0) {
    fill($("#signals"), heading, h("p", { class: "muted" }, "No drivers or probes. In Interact mode, click a hole to drive it."));
    return;
  }
  const list = h("ul", {});
  for (const driver of state.drivers) {
    const what = driver.kind === "clock" ? `clock, period ${driver.period}` : `driving ${driver.value}`;
    list.append(
      h("li", { "data-key": `driver ${driver.hole}` },
        h("span", { class: `level lv-${driver.value.toLowerCase()}` }, driver.value),
        ` ${driver.hole} (${driver.net}): ${what} `,
        h("button", { class: "small", title: "Stop driving", onclick: () => send("drive", { target: driver.hole, value: null }) }, "×")),
    );
  }
  for (const probe of state.probes) {
    list.append(
      h("li", { "data-key": `probe ${probe.name} ${probe.hole}` },
        h("span", { class: `level lv-${probe.level.toLowerCase()}` }, probe.level),
        ` ${probe.name} at ${probe.hole} (${probe.net}) `,
        h("button", { class: "small", title: "Stop watching", onclick: () => send("unwatch", { name: probe.name }) }, "×")),
    );
  }
  fill($("#signals"), heading, list);
}

/**
 * Say what the pointer is on, and mark the net of it. Done when the pointer
 * moves, and again after every update: the circuit goes on under a pointer
 * that rests, a net changes its level, and the holes and the parts are
 * drawn afresh.
 */
function showPointed() {
  if (!view || !state) return;
  // What is there now, which need not be what the pointer came to.
  const target = pointer ? document.elementFromPoint(pointer.clientX, pointer.clientY) : null;
  const event = target && showing().contains(target) ? { ...pointer, target } : null;
  if (ui.view === "pcb") {
    const copper = event && pcbView ? pcbView.copperAt(event) : null;
    pcbView?.highlightNet(copper?.dataset.net ?? null);
    // The hand is for a part that can be pressed, and is one over its pads too.
    $("#pcb").classList.toggle("on-part", Boolean(event && pcbView?.partAt(event)));
    showPcbHover(copper);
    return;
  }
  // Over an ESP32 what is shown is what a press there would be on.
  const esp32 = event && onEsp32(event);
  const hole = !event ? null : esp32 ? esp32.hole : view.holeAt(event, 0.8);
  if (esp32 && !hole) showEsp32Hover(esp32.part, esp32.button);
  else showHover(hole);
  view.highlightNet(ui.mode === "component" ? null : hole);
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
  // A hole under an ESP32 is said to be: it takes the end of a wire, and
  // no other lead.
  const under = boardOver(hole) ? `under ${boardOver(hole)}` : null;
  const level = net ? `${net.level}${net.strength === "weak" ? " (weak)" : net.strength === "supply" ? " (supply)" : ""}` : "Z";
  hover.textContent = [hole, lead, under, net ? `net ${net.name}` : "empty strip", level].filter(Boolean).join(" · ");
}

/** What of an ESP32 is under the pointer where that is on no hole: a button, or its board. */
function showEsp32Hover(part, button) {
  const what = button ? ESP32_BUTTONS[button] : "double-click for the console";
  $("#hover").textContent = `${part.id} · ${what}`;
}

/**
 * What is under the pointer on the circuit board: a pad and its net, or the
 * net of a track.
 * @param {SVGElement | null} node
 */
function showPcbHover(node) {
  const hover = $("#hover");
  hover.classList.remove("error");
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
  // (The view that has gone out of sight keeps no marks; `render` marks
  // what the pointer is on in the other one.)
  view?.highlightNet(null);
  pcbView?.highlightNet(null);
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

/** Whether the console is that of a computer that can have a screen. (With no computer on the board, one is still to come.) */
const canHaveScreen = () => !isEsp32(partById(consoleTarget().computer));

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

  // An ESP32 has no picture to show and no pin to send one from: with no
  // screen beside it, its console is its serial port and nothing else.
  const serialOnly = !screen && isEsp32(computer);
  $("#console-screen").hidden = serialOnly;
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
  words.textContent = serialOnly ? ""
    : !screen && !computer ? "Put a computer and a screen on the board."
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

/** Hold a button down, until the pointer that has pressed it is let go: see `letGo`. */
function holdDown(event, button) {
  letGo(event.pointerId);
  ui.pressed.set(event.pointerId, button);
  send("press", button);
}

/** Let go of the button that this pointer holds down, if it does; or of every one that is held. */
function letGo(pointerId = null) {
  for (const [holder, button] of ui.pressed) {
    if (pointerId !== null && holder !== pointerId) continue;
    ui.pressed.delete(holder);
    // (Two fingers may be on one button, which goes up with the last.)
    const held = [...ui.pressed.values()].some(({ id, button: name }) => id === button.id && name === button.button);
    if (!held) send("release", button);
  }
}

function cancelGesture() {
  letGo();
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
 * or one row of `pins` (a screen). An ESP32 is a `board` besides: it stands
 * over the holes between its rows and leaves them to wires, where a chip
 * or a module blocks the holes under it. Null for two-lead parts.
 */
function shapeOf(kind, chipName) {
  // A seven-segment display sits like a 10-pin, 0.6" wide DIP.
  if (kind === "seven_segment") return { rows: 2, pins: 10, width: 6 };
  if (COMPUTERS.includes(kind) && ui.shapes[kind]) {
    return { rows: 2, pins: ui.shapes[kind].pins.length, width: ui.shapes[kind].width, board: kind === "esp32" };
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
const ghostKind = (shape) => (shape.rows === 1 ? "row" : shape.board ? "board" : "chip");

/**
 * The rows that pin 1 of a two-row shape is offered when it is dropped:
 * those of the lower block from which its other row, `width` pitches away,
 * is a row of the upper block. A 0.3" package has only row F, a 0.6" one F
 * to I, and an ESP32, whose rows are a whole inch apart, I and J.
 */
function pinRows(shape) {
  return [...layout.rows].slice(5).filter((row) => dipHoles(layout, `${row}1`, 2, shape.width));
}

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
  // Pin 1 goes in the lower block, in the nearest of the rows from which
  // the part reaches across.
  const rows = pinRows(shape);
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
    // A lead goes neither where another is nor under a board that takes
    // only wires: the server would refuse both.
    view.drawGhost({ kind: tool.kind, holes: [hole], valid: isFree(hole) && !boardOver(hole) });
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
      if (boardOver(hole)) {
        toast(`Hole ${hole} is under ${boardOver(hole)}, where only the end of a wire fits.`, "error");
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

/**
 * How far from a hole, in hole pitches, a lead that is let go still goes in
 * it. That is anywhere on the board but its bare corners, and a little way
 * beyond its edge. Farther off there is no hole, and the part stays as it was.
 */
const LEAD_REACH = 2;

/**
 * Take hold of a part, or of one of its leads.
 * @param {string | null} [hole] the hole that a press in Wire mode was on:
 *   an end of the wire that is in it is what the press took hold of
 */
function startDrag(event, part, hole = null) {
  let grab = "body";
  const leads = leadsOf(part);
  if (leads) {
    // Grabbing near a lead moves just that lead; elsewhere, the whole part.
    const point = view.toBoard(event);
    leads.forEach((name, index) => {
      const lead = view.pos(part[name]);
      if (Math.hypot(lead.x - point.x, lead.y - point.y) < 0.55 * P) grab = index;
    });
    const end = leads.findIndex((name) => part[name] === hole);
    if (end >= 0) grab = end;
  }
  ui.drag = { part, grab, start: view.toBoard(event), moved: false, args: null };
}

/** @param {boolean} [onBoard] false when the pointer has left the board: no lead goes anywhere from there */
function moveDrag(event, onBoard = true) {
  const drag = ui.drag;
  const now = view.toBoard(event);
  const [dx, dy] = [now.x - drag.start.x, now.y - drag.start.y];
  if (!drag.moved) {
    if (Math.hypot(dx, dy) < 0.3 * P) return;
    drag.moved = true;
    if (ui.wireFrom) {
      // The press was on a hole with an end of a wire in it, and has begun
      // another wire there. It was not a click, though: it is that end that
      // is being moved.
      ui.wireFrom = null;
      ui.selected = drag.part.id;
      render();
    }
  }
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
    const leads = leadsOf(part);
    const under = (point) => (onBoard ? view.nearest(point, LEAD_REACH) : null);
    const target = leads.map((name, index) => {
      if (drag.grab !== "body" && drag.grab !== index) return part[name];
      if (drag.grab === index) return under(now);
      const from = view.pos(part[name]);
      return under({ x: from.x + dx, y: from.y + dy });
    });
    holes = target;
    args = { [leads[0]]: target[0], [leads[1]]: target[1] };
    // A lead that is over no hole has nowhere to go, and neither has the part.
    if (target.includes(null) || (target[0] === part[leads[0]] && target[1] === part[leads[1]])) args = null;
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
  // A press that has not been moved was a click, and a wire that it has
  // begun goes on.
  if (!drag.moved && ui.wireFrom) return;
  clearGhost();
  if (drag.moved && drag.args) await send("update", { id: drag.part.id, ...drag.args });
  render();
}

/** Give up a drag: the part stays where it is, whatever the pointer does next. */
function dropDrag() {
  const drag = ui.drag;
  ui.drag = null;
  if (drag?.moved) clearGhost();
}

/** What a part is and which holes it is in, to be compared. */
const placeOf = (part) => JSON.stringify([part.kind, part.chip, part.at, ...(leadsOf(part) ?? []).map((name) => part[name])]);

/**
 * Whether the part that is being dragged is no longer where it was taken
 * hold of: removed, or moved, by an undo or by another client. (That there
 * is a part of its name says nothing: a file that has been opened has a W1
 * of its own.)
 */
function dragIsOver() {
  const part = partById(ui.drag.part.id);
  return !part || placeOf(part) !== placeOf(ui.drag.part);
}

// --------------------------------------------------------------- wire mode

/** The wire that has an end in a hole, if one has. */
const wireAt = (hole) => state.parts.find((part) => part.kind === "wire" && WIRE_ENDS.some((end) => part[end] === hole)) ?? null;

/**
 * The command that runs a wire from one hole to another, and its arguments.
 * Between two free holes the wire goes exactly there. Otherwise the server
 * is let find free holes on the same strips, as `connect` does for scripts.
 */
function wireCommand(from, to) {
  return isFree(from) && isFree(to) ? ["place", { kind: "wire", from, to }] : ["connect", { a: from, b: to }];
}

/**
 * Draw a wire that has been begun and has no second hole yet, as far as `to`.
 * There is nothing in it that could be refused.
 */
function drawBegun(to) {
  clearGhost();
  previewValid = true;
  view.drawGhost({ kind: "wire", holes: [ui.wireFrom], valid: true, to });
}

function moveWire(event) {
  const hole = view.holeAt(event, 0.8);
  if (!hole || hole === ui.wireFrom) drawBegun(view.toBoard(event));
  else preview(...wireCommand(ui.wireFrom, hole), { kind: "wire", holes: [ui.wireFrom, hole] });
}

async function finishWire(from, to) {
  const wire = await send(...wireCommand(from, to));
  if (wire && wire.id === null) toast(`${from} and ${to} are already connected (net ${wire.net}).`);
  else if (wire) ui.selected = wire.id;
  render();
}

// --------------------------------------------------------------- pointer and keys

/** No press that another could make a double click of. */
const NO_PRESS = { id: null, time: -Infinity, x: 0, y: 0 };
/** The last press on a part: which part, when, and where in the window. */
let lastPress = NO_PRESS;

/**
 * Whether this press is the second of a double click on a screen or a
 * computer, which opens its console. (Told from the presses themselves:
 * the board is redrawn between them, so the browser's own double click
 * would have to find the same element twice, and there is none.)
 *
 * The two presses of a double click are in one place: within half a hole
 * of each other. Two quick presses in two places are two clicks, though
 * both be on the same part: on the board of an ESP32 they are the two ends
 * of a wire that runs under it.
 */
function opensConsole(part, event) {
  // (How many of the window's pixels a hole pitch comes to, as drawn.)
  const scale = /** @type {SVGSVGElement} */ (event.currentTarget).getScreenCTM?.()?.a ?? 1;
  const apart = Math.hypot(event.clientX - lastPress.x, event.clientY - lastPress.y);
  const twice = Boolean(part) && lastPress.id === part.id && event.timeStamp - lastPress.time < 450
    && apart <= Math.max(0.5 * P * scale, 4);
  // The second press of a pair is not the first of another.
  lastPress = { id: part?.id ?? null, time: twice ? -Infinity : event.timeStamp, x: event.clientX, y: event.clientY };
  if (!twice || (part.kind !== "screen" && !isComputer(part))) return false;
  cancelGesture();
  openConsole(part);
  return true;
}

/**
 * What of an ESP32 the pointer is on while the circuit is live: a hole, one
 * of the two buttons on its board, or neither, and then it is on the board
 * itself. Null if it is not on an ESP32, or in another mode.
 *
 * The holes under the board show through it, and are there to be driven as
 * any other is: one of its two rows of pins has none in the open. But only
 * the hole itself is the hole; between them is the board. A button is over
 * the corners of four holes, and leaves them what is theirs.
 */
function onEsp32(event) {
  if (ui.mode !== "interact") return null;
  const part = partById(event.target.closest?.("[data-part]")?.dataset.part);
  if (!isEsp32(part)) return null;
  const point = view.toBoard(event);
  const hole = view.holeOn(point);
  return { part, hole, button: hole ? null : view.buttonAt(point) };
}

/** A click on a hole of the live circuit: drive it to 1, to 0, let it go; or clip a clock onto it. */
function clickHole(hole, shift) {
  const driver = state.drivers.find((candidate) => candidate.hole === hole);
  if (shift) send("clock", { target: hole, freq: 1 });
  else if (!driver) send("drive", { target: hole, value: 1 });
  else if (driver.kind === "level" && driver.value === "1") send("drive", { target: hole, value: 0 });
  else send("drive", { target: hole, value: null });
}

/**
 * A press on the board is for the board: the console lets go of the keys,
 * and so does a field of the panel. (A resistor's then has the board take
 * what was typed into it; the names of a firmware wait for their button. It
 * has to be said, because the board keeps the browser from doing anything
 * of its own about a press.)
 */
function leaveField() {
  document.activeElement?.blur?.();
}

function onPointerDown(event) {
  if (!view || !state || event.button !== 0) return;
  event.preventDefault();
  leaveField();
  // A press on a hole under an ESP32 or on one of its buttons is just that,
  // and no half of a double click on its board.
  const esp32 = onEsp32(event);
  if (esp32?.hole || esp32?.button) {
    lastPress = NO_PRESS;
    if (esp32.hole) clickHole(esp32.hole, event.shiftKey);
    else holdDown(event, { id: esp32.part.id, button: esp32.button });
    return;
  }
  const node = event.target.closest?.("[data-part]");
  // In Wire mode the board of an ESP32 lets a press through to the holes
  // and the wires under it. One that lands on no part and no wire is a
  // press on that board all the same: it may be half of a double click.
  const part = node ? partById(node.dataset.part)
    : ui.mode === "wire" ? partById(view.boardAt(view.toBoard(event))) : null;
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
    const hole = view.holeAt(event, 0.8);
    if (part?.kind === "wire" && !ui.wireFrom) {
      ui.selected = part.id;
      // Taken by one of its ends, that end can be dragged to another hole.
      // A wire is not moved whole.
      startDrag(event, part, hole);
      if (ui.drag.grab === "body") ui.drag = null;
      render();
      return;
    }
    if (!hole) {
      ui.wireFrom = null;
      ui.selected = null;
      clearGhost();
      render();
    } else if (!ui.wireFrom) {
      ui.wireFrom = hole;
      ui.selected = null;
      // The end of a wire is much smaller than the reach of its hole. If
      // this press turns out to be a drag, it is of that end: see `moveDrag`.
      const there = wireAt(hole);
      if (there) startDrag(event, there, hole);
      render();
      drawBegun();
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
    holdDown(event, { id: part.id });
    return;
  }
  if (part?.kind === "switch") {
    send("set_switch", { id: part.id, closed: !part.state.closed });
    return;
  }
  // A click on a screen's panel or on a computer is not a click on a hole:
  // the first press of a double click would leave a signal clipped on.
  // (A press on a hole under an ESP32 has been dealt with above.)
  if (part?.kind === "screen" || isComputer(part)) return;
  const hole = view.holeAt(event, 0.6);
  if (hole) clickHole(hole, event.shiftKey);
}

/** Keep in mind where the pointer is. */
function notePointer(event) {
  pointer = { clientX: event.clientX, clientY: event.clientY };
}

function onPointerMove(event) {
  if (!view || !state) return;
  if (ui.mode === "component") {
    if (ui.drag) moveDrag(event);
    else if (ui.tool) moveTool(event);
  } else if (ui.mode === "wire" && ui.drag) {
    moveDrag(event);
  } else if (ui.mode === "wire" && ui.wireFrom) {
    moveWire(event);
  }
  showPointed();
}

function onPointerLeave(event) {
  notePointer(event);
  // A lead or the end of a wire that is dragged off the board has no hole to
  // go to there, and none that it passed on the way.
  if (ui.drag && leadsOf(ui.drag.part)) moveDrag(event, false);
  showPointed();
}

// On the circuit board only the circuit reacts: there is nothing to move.
function onPcbPointerDown(event) {
  if (!state || event.button !== 0) return;
  event.preventDefault();
  leaveField();
  const part = partById(pcbView?.partAt(event));
  if (opensConsole(part, event)) return;
  if (part?.kind === "button") {
    holdDown(event, { id: part.id });
  } else if (part?.kind === "switch") {
    send("set_switch", { id: part.id, closed: !part.state.closed });
  }
}

function onPointerUp(event) {
  letGo(event.pointerId);
  if (ui.drag) endDrag();
}

/**
 * The part that somebody was typing about in the panel when it went, by
 * itself or with the whole project. The rest of what is typed is for nobody:
 * as shortcuts it would stop the clock, or open the console and go on at a
 * computer. So the keys go nowhere until there is an end to it, which is
 * Enter or Esc, or until something is pressed; and the panel says so.
 * @type {string | null}
 */
let typedAbout = null;

function setTypedAbout(id) {
  if (id === typedAbout) return;
  typedAbout = id;
  renderSelection();
  // (Somebody may have scrolled down the panel to the field.)
  if (id) $("#selection").scrollIntoView({ block: "nearest" });
}

function onKeyDown(event) {
  const target = event.target;
  if (target instanceof HTMLInputElement || target instanceof HTMLSelectElement || target instanceof HTMLTextAreaElement) {
    // In a field of the panel, Esc gives up what has been typed into it.
    // (Not an input method's Esc, as in the console.)
    if (event.key === "Escape" && !event.isComposing && event.keyCode !== 229 && target.closest("#selection")) {
      target.value = target.defaultValue;
      target.blur();
    }
    return;
  }
  const key = event.key.toLowerCase();
  if (event.ctrlKey || event.metaKey) {
    if (typedAbout) {
      // In a field, an undo is of what was typed. Here it would be of what
      // was last done to the board, by whoever did it.
      if (key === "z" || key === "y" || key === "s") event.preventDefault();
      return;
    }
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
  if (typedAbout) {
    // (Nor to the browser, whose quick find a "/" would open.)
    if (key.length === 1 || key === "tab") event.preventDefault();
    if (key === "enter" || key === "escape") setTypedAbout(null);
    return;
  }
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
        if (ui.drag?.part.id === ui.selected) dropDrag();
        send("remove", { id: ui.selected });
      }
      break;
  }
}

// --------------------------------------------------------------- clicks in the panels

/** The button, or the line of a list, that an event is on. */
const controlOf = (event) => event.target.closest("button, li");

/**
 * What the pointer was put down on last, if it was one of those, and where
 * that was in the window.
 * @type {{control: HTMLElement | null, box: DOMRect | null}}
 */
let pressedOn = { control: null, box: null };

function onAnyPointerDown(event) {
  const control = controlOf(event);
  pressedOn = { control, box: control && control.getBoundingClientRect() };
  setTypedAbout(null);
}

/** Whether the pointer is over the place where that was then. */
function isOnTheSpot(event) {
  const { box } = pressedOn;
  return box !== null && event.clientX >= box.left && event.clientX <= box.right
    && event.clientY >= box.top && event.clientY <= box.bottom;
}

/**
 * A click is for what the pointer was put down on. The browser goes by what
 * is under the pointer when it is let go, and by then a redraw may have moved
 * what is in the panel: the warning about an LED without a resistor is there
 * only while the LED is lit, and all that is below it goes up and down with
 * that. Then a mouse clicks on nothing, and a finger on whatever is there now.
 */
function onPanelClick(event) {
  const { control } = pressedOn;
  // (A click by a key, by a script or by a screen reader is no pointer's.)
  if (!event.pointerType || controlOf(event) === control) return;
  event.stopPropagation();
  if (control?.isConnected && isOnTheSpot(event)) control.click();
}

/**
 * That warning can itself be what was pressed, and be over by now. No click
 * follows on a line that has gone, but the part that it names is still there
 * to be shown. (A button that has gone does nothing: what it was about has
 * gone too.)
 */
function onPanelPointerUp(event) {
  const { control } = pressedOn;
  if (event.button === 0 && control?.localName === "li" && !control.isConnected && isOnTheSpot(event)) control.click();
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
  ui.shapes = Object.fromEntries([...COMPUTERS, "screen"].map((kind) => [kind, library[kind]]));
  renderPalette();
}

// --------------------------------------------------------------- wiring it up

/** State pushes are applied one at a time, in order. */
let applying = Promise.resolve();

async function applyState(next) {
  const boardChanged = !state || state.board !== next.board;
  // After an edit there is something to undo, and after an undo something to
  // redo. Where there is neither, the project has just been opened, or begun.
  // (A server that is started anew counts its versions from nothing again:
  // then it is by the file that one project is told from another.)
  const begun = next.version !== state?.version && !next.can_undo && !next.can_redo;
  // The part that somebody is typing about in the panel, if somebody is.
  const typing = document.activeElement?.closest("#selection input") ? ui.selected : null;
  if (begun || next.file !== state?.file) {
    projects += 1;
    // What is being typed is not for the part of that name in this project.
    if (typing) ui.selected = null;
  }
  state = next;
  // Forget a selection whose part is gone. This is checked only against a
  // fresh state: the reply to "place" arrives just before the push that
  // contains the new part, and that part is selected in between.
  if (ui.selected && !partById(ui.selected)) ui.selected = null;
  // (At once: further down there are things to wait for, and until then that
  // field would still be there to type in.)
  if (typing && !ui.selected) setTypedAbout(typing);
  if (ui.drag && dragIsOver()) dropDrag();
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
    // What goes wrong in applying one state must not stop the next from
    // being applied. It is reported as any uncaught error is: to the
    // browser's console, where a test can find it too.
    applying = applying.then(() => applyState(next)).catch((error) => reportError(error));
  },
  onTime: (tick) => {
    if (!state) return;
    Object.assign(state, { time: tick.time, time_ps: tick.time_ps });
    renderTime();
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
board.addEventListener("pointerleave", onPointerLeave);
const circuitBoard = $("#pcb");
circuitBoard.addEventListener("pointerdown", onPcbPointerDown);
// A finger that rests on a button holds it down, for as long as it likes. For
// the browser it is a long press: it would open a menu, and take the finger
// from the page.
for (const drawing of [board, circuitBoard]) {
  drawing.addEventListener("contextmenu", (event) => {
    if (event.pointerType === "touch") event.preventDefault();
  });
}
circuitBoard.addEventListener("pointermove", () => showPointed());
circuitBoard.addEventListener("pointerleave", (event) => {
  notePointer(event);
  showPointed();
});
// (On its way down to whatever the pointer is on, so that a view that hears
// of a move finds it noted.)
window.addEventListener("pointermove", notePointer, { capture: true });
document.documentElement.addEventListener("pointerleave", () => {
  pointer = null;
  showPointed();
});
window.addEventListener("pointerup", onPointerUp);
window.addEventListener("pointercancel", onPointerUp);
window.addEventListener("keydown", onKeyDown);
// (Anywhere: a press on the board is not one on what was pressed before it.)
window.addEventListener("pointerdown", onAnyPointerDown, { capture: true });
// (A screen reader may press something without a pointer.)
window.addEventListener("click", () => setTypedAbout(null), { capture: true });
for (const panel of [$("#palette"), $("#inspector")]) {
  panel.addEventListener("pointerup", onPanelPointerUp);
  // (On its way down: before the button that it is on has it.)
  panel.addEventListener("click", onPanelClick, { capture: true });
  // What is scrolled away from under the pointer has not been moved by a redraw.
  panel.addEventListener("wheel", () => { pressedOn.box = null; }, { passive: true });
}

for (const button of document.querySelectorAll(".views button")) {
  button.addEventListener("click", () => setView(button.dataset.view));
}
for (const button of document.querySelectorAll(".modes button")) {
  button.addEventListener("click", () => setMode(button.dataset.mode));
}
for (const button of document.querySelectorAll(".layouts button")) {
  button.addEventListener("click", () => setLayout(button.dataset.layout));
}
// A form that was kept because the keyboard was in it is kept no longer when
// the keyboard has gone somewhere else (which it has not yet at this moment).
$("#selection").addEventListener("focusout", () => setTimeout(render));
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
