// Pictures of the board: SVG, PNG or JPEG.
//
// An export is the drawing that is on screen (the breadboard, or the circuit
// board), copied and made to stand on its own. The drawing rules (board.css
// and pcb.css) are embedded in it, and everything that belongs to the editor
// rather than to the board is left out: the current mode's dimming and level
// tints, the selection, hover marks and previews. What the circuit is doing
// stays in: a lit LED is lit in the picture.

const SVG_NS = "http://www.w3.org/2000/svg";

/** Pixels of a PNG or JPEG per pixel of the drawing, so that it stays sharp. */
const RASTER_SCALE = 2;

/** Classes that mark editor state on parts and holes. */
const EDITOR_CLASSES = ["selected", "same-net", "trouble", "diag-error", "diag-warning", "overcurrent"];

export const FORMATS = {
  svg: "image/svg+xml",
  png: "image/png",
  jpeg: "image/jpeg",
};

/** @type {string | null} */
let drawingRules = null;

async function rules() {
  if (drawingRules === null) {
    const sheets = [];
    for (const name of ["board.css", "pcb.css"]) {
      const response = await fetch(name);
      if (!response.ok) throw new Error(`cannot load ${name} (HTTP ${response.status})`);
      sheets.push(await response.text());
    }
    drawingRules = sheets.join("\n");
  }
  return drawingRules;
}

/**
 * The board as a standalone SVG document.
 * @param {SVGSVGElement} svg the board as drawn on the page
 * @param {{background?: string | null}} [options] a color to paint behind
 *   the board; by default the margin around it is transparent
 * @returns {Promise<{text: string, width: number, height: number}>}
 */
export async function boardSvg(svg, { background = null } = {}) {
  const copy = /** @type {SVGSVGElement} */ (svg.cloneNode(true));
  const viewBox = copy.getAttribute("viewBox") ?? "";
  // Not always from (0, 0): a screen above the board makes room upwards.
  const [left, top, width, height] = viewBox.trim().split(/[\s,]+/).map(Number);
  if (!width || !height) throw new Error("there is no board to export yet");

  for (const name of copy.getAttributeNames()) copy.removeAttribute(name);
  copy.setAttribute("viewBox", viewBox);
  copy.setAttribute("width", String(width));
  copy.setAttribute("height", String(height));
  copy.setAttribute("class", svg.classList.contains("pcb") ? "board pcb" : "board");

  for (const node of copy.querySelectorAll(".layer-overlay, .layer-hits")) node.remove();
  for (const node of copy.querySelectorAll("[class]")) node.classList.remove(...EDITOR_CLASSES);

  const style = document.createElementNS(SVG_NS, "style");
  style.textContent = await rules();
  copy.prepend(style);
  if (background) {
    const backdrop = document.createElementNS(SVG_NS, "rect");
    backdrop.setAttribute("x", String(left));
    backdrop.setAttribute("y", String(top));
    backdrop.setAttribute("width", String(width));
    backdrop.setAttribute("height", String(height));
    backdrop.setAttribute("fill", background);
    style.after(backdrop);
  }
  return { text: new XMLSerializer().serializeToString(copy), width, height };
}

/**
 * The board as a file in the given format.
 * @param {SVGSVGElement} svg the board as drawn on the page
 * @param {string} format "svg", "png" or "jpeg"
 * @returns {Promise<Blob>}
 */
export async function exportBoard(svg, format) {
  const type = FORMATS[format];
  if (!type) throw new Error(`cannot export as ${format}: choose svg, png or jpeg`);
  if (format === "svg") {
    const { text } = await boardSvg(svg);
    return new Blob(['<?xml version="1.0" encoding="UTF-8"?>\n', text, "\n"], { type });
  }

  // JPEG has no transparency: give it a white page to sit on.
  const { text, width, height } = await boardSvg(svg, { background: format === "jpeg" ? "#ffffff" : null });
  const url = URL.createObjectURL(new Blob([text], { type: FORMATS.svg }));
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(width * RASTER_SCALE);
    canvas.height = Math.round(height * RASTER_SCALE);
    const context = canvas.getContext("2d");
    if (!context) throw new Error("this browser cannot draw to a canvas");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, type, 0.92));
    if (!blob) throw new Error(`this browser cannot write ${format} files`);
    return blob;
  } finally {
    URL.revokeObjectURL(url);
  }
}
