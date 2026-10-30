#!/usr/bin/env node
// d3-svg: render a D3 chart module to a static SVG file, for documentation
// diagrams that must show up in Markdown, on GitHub and in PDFs, where no
// script runs.
//
//   d3-svg chart.mjs [-o out.svg] [--data data.csv|tsv|json] [--width 800] [--height 480]
//
// chart.mjs exports a default function that gets { d3, document, data,
// width, height } and returns an <svg> element (or an SVG string). It must
// not import d3 itself: d3 7.9.0 is passed in, so the chart renders the same
// in every session. CSV and TSV data are parsed with d3.autoType.
//
// The page is jsdom, which has no layout: getBBox, getComputedTextLength and
// friends don't exist, so size text from font size and character count.
// Transitions never finish here; draw the final state.
//
// After rendering, attributes holding NaN or undefined (the usual sign of a
// scale fed the wrong field) are reported and the exit code is 2.

import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { JSDOM } from "jsdom";
import * as d3 from "d3";

const argv = process.argv.slice(2);
const opt = { out: null, data: null, width: 800, height: 480 };
let chart = null;
for (let i = 0; i < argv.length; i++) {
  const a = argv[i];
  if (a === "-o" || a === "--out") opt.out = argv[++i];
  else if (a === "--data") opt.data = argv[++i];
  else if (a === "--width") opt.width = Number(argv[++i]);
  else if (a === "--height") opt.height = Number(argv[++i]);
  else if (a === "-h" || a === "--help") {
    chart = null;
    break;
  } else chart = a;
}
if (!chart) {
  console.error("usage: d3-svg chart.mjs [-o out.svg] [--data file.csv|tsv|json] [--width 800] [--height 480]");
  process.exit(64);
}

const { window } = new JSDOM("<!DOCTYPE html><html><body></body></html>");
const { document } = window;
// d3.create("svg") and d3.select("body") use the global document.
globalThis.window = window;
globalThis.document = document;

let data;
if (opt.data) {
  const text = await readFile(opt.data, "utf8");
  const ext = path.extname(opt.data).toLowerCase();
  data =
    ext === ".json" ? JSON.parse(text)
    : ext === ".tsv" ? d3.tsvParse(text, d3.autoType)
    : d3.csvParse(text, d3.autoType);
}

const mod = await import(pathToFileURL(path.resolve(chart)).href);
if (typeof mod.default !== "function") {
  console.error(`${chart} must export a default function ({ d3, document, data, width, height }) => <svg>`);
  process.exit(64);
}
const result = await mod.default({ d3, document, data, width: opt.width, height: opt.height });
let node = typeof result === "string" ? null : result?.node?.() ?? result; // a selection or a node
if (!node && typeof result !== "string") {
  console.error(`${chart} returned nothing: return the <svg> element (svg.node())`);
  process.exit(65);
}

let svg;
if (node) {
  if (node.tagName?.toLowerCase() !== "svg") {
    console.error(`${chart} returned <${node.tagName?.toLowerCase()}>, not <svg>`);
    process.exit(65);
  }
  node.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  if (node.querySelector("[*|href]") || /xlink:href/.test(node.outerHTML)) {
    node.setAttribute("xmlns:xlink", "http://www.w3.org/1999/xlink");
  }
  if (!node.getAttribute("viewBox") && node.getAttribute("width") && node.getAttribute("height")) {
    node.setAttribute("viewBox", `0 0 ${node.getAttribute("width")} ${node.getAttribute("height")}`);
  }
  svg = node.outerHTML;
} else {
  svg = result;
}

// Marks that can't draw. D3 v7 scales return undefined for a missing field
// and .attr(name, undefined) removes the attribute, so a typo in a field
// name shows up as a mark without its size, not as an error.
const NEEDS = { rect: ["width", "height"], circle: ["r"], ellipse: ["rx", "ry"], path: ["d"] };
const problems = [];
for (const [, k, v] of svg.matchAll(/\s([\w:-]+)="([^"]*(?:NaN|undefined)[^"]*)"/g)) {
  problems.push(`${k}="${v.slice(0, 80)}"`);
}
if (node) {
  for (const [tag, attrs] of Object.entries(NEEDS)) {
    const els = [...node.querySelectorAll(tag)];
    for (const a of attrs) {
      const n = els.filter((e) => !e.hasAttribute(a)).length;
      if (n) problems.push(`${n} <${tag}> without ${a} (a scale or accessor returned undefined?)`);
    }
  }
}

const out = `<?xml version="1.0" encoding="UTF-8"?>\n${svg}\n`;
if (opt.out) await writeFile(opt.out, out);
else process.stdout.write(out);

if (problems.length) {
  console.error(`warning: the SVG has marks that won't draw as intended:`);
  for (const p of problems.slice(0, 12)) console.error(`  ${p}`);
  if (problems.length > 12) console.error(`  … and ${problems.length - 12} more`);
  process.exit(2);
}
if (opt.out) console.error(`wrote ${opt.out} (${out.length} bytes)`);
