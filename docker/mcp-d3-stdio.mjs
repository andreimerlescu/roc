#!/usr/bin/env node
// stdio entry point for mcp-d3-server (roc catalog entry "d3"): andreimerlescu's
// fork of iamfiscus/mcp-d3-server, built at the tag in the Dockerfile.
//
// Upstream ships only an HTTP+SSE server on a fixed port that serves one
// client at a time. roc runs MCP servers in the agent's container over
// stdio, one per session, so this file starts the same server on
// stdin/stdout, with three changes to its tools:
//
// - "search-d3-docs" and "d3-topic" make the server's documentation search
//   a tool. Upstream offers it only as resources (d3-search://…,
//   d3-topic://…), which several agents (opencode among them) don't show
//   to the model. Results are capped so one call can't flood the context.
// - "read-d3-api" reads D3 v7's own API reference from a local clone of
//   github.com/d3/d3 (docs/*.md), the source of truth for signatures.
//   D3_REPO points at the clone; the default is the one in the knowledge
//   folder.
// - "ai-generate-d3" and "analyze-data" are hidden: upstream wires them to
//   a placeholder that answers "This is a placeholder response", which a
//   model would take for advice.
//
// stdout carries the MCP messages, so everything the server logs goes to
// stderr. The server reads its documentation from ./assests/llm-full
// relative to the working directory, so it runs from its own folder.

import { readFile, readdir } from "node:fs/promises";
import path from "node:path";

for (const level of ["log", "info", "debug", "warn"]) {
  console[level] = (...args) => console.error(...args);
}
process.chdir(new URL(".", import.meta.url).pathname);

const { createMcpServer } = await import("./dist/services/mcp/server.js");
const { StdioServerTransport } = await import("@modelcontextprotocol/sdk/server/stdio.js");
const { ListToolsRequestSchema, CallToolRequestSchema } = await import(
  "@modelcontextprotocol/sdk/types.js"
);

const D3_REPO = process.env.D3_REPO || "/Users/andrei/friends_of/knowledge/repositories/js/d3";
const MAX_CHARS = 12000;
const HIDDEN = new Set(["ai-generate-d3", "analyze-data"]);

const server = createMcpServer();
// Upstream's own handlers (the SDK keeps them in this map; pinned version).
const listTools = server._requestHandlers.get("tools/list");
const callTool = server._requestHandlers.get("tools/call");
const readResource = server._requestHandlers.get("resources/read");

const clip = (text) =>
  text.length <= MAX_CHARS
    ? text
    : text.slice(0, MAX_CHARS) + `\n\n… (cut at ${MAX_CHARS} characters; search for something narrower)`;
const ok = (text) => ({ content: [{ type: "text", text }] });
const fail = (text) => ({ content: [{ type: "text", text }], isError: true });

const EXTRA_TOOLS = [
  {
    name: "search-d3-docs",
    description:
      "Search the D3 docs, in-depth guide and gallery bundled with this server for a word or API name (forceSimulation, scaleBand, d3.stack). Returns matching passages with their source. The gallery has older (v3-v5) code: check signatures with read-d3-api.",
    inputSchema: {
      type: "object",
      properties: { query: { type: "string", description: "A word or API name" } },
      required: ["query"],
    },
  },
  {
    name: "d3-topic",
    description:
      "Every section of the bundled D3 docs whose title mentions a topic (scale, axis, transition, hierarchy, force, geo).",
    inputSchema: {
      type: "object",
      properties: { topic: { type: "string", description: "Lowercase letters, digits and dashes" } },
      required: ["topic"],
    },
  },
  {
    name: "read-d3-api",
    description:
      "Read D3 v7's API reference for one module or page from the local clone of github.com/d3/d3, for example d3-scale, d3-scale/band, d3-shape/stack, d3-hierarchy/treemap, d3-force. With no page, lists every page. Long pages come in parts: pass the offset the previous part names.",
    inputSchema: {
      type: "object",
      properties: {
        page: { type: "string", description: "e.g. d3-shape/line; omit to list pages" },
        offset: { type: "number", description: "Character offset for the next part of a long page" },
      },
    },
  },
];

async function apiPages() {
  const docs = path.join(D3_REPO, "docs");
  const out = [];
  for (const e of await readdir(docs, { withFileTypes: true })) {
    if (e.isFile() && e.name.startsWith("d3-") && e.name.endsWith(".md")) out.push(e.name.slice(0, -3));
    if (e.isDirectory() && e.name.startsWith("d3-")) {
      for (const f of await readdir(path.join(docs, e.name))) {
        if (f.endsWith(".md")) out.push(`${e.name}/${f.slice(0, -3)}`);
      }
    }
  }
  return out.sort();
}

async function readApi(page, offset) {
  let pages;
  try {
    pages = await apiPages();
  } catch {
    return fail(
      `No D3 clone at ${D3_REPO}. Mount it into the session (roc -read-dir …) or set D3_REPO for the d3 server.`,
    );
  }
  const want = (page || "").trim().replace(/\.md$/, "").replace(/^\/+|\/+$/g, "");
  if (!want) return ok(`D3 v7 API pages in ${D3_REPO}/docs:\n${pages.join("\n")}`);
  if (!/^[a-z0-9-]+(\/[a-z0-9-]+)?$/.test(want) || !pages.includes(want)) {
    const close = pages.filter((p) => p.includes(want.split("/").pop())).slice(0, 20);
    return fail(`No page "${want}". ${close.length ? "Close: " + close.join(", ") : "Call read-d3-api with no page to list them."}`);
  }
  const text = stripSite(await readFile(path.join(D3_REPO, "docs", `${want}.md`), "utf8"));
  const from = Math.max(0, Number(offset) || 0);
  const part = text.slice(from, from + MAX_CHARS);
  const more = from + MAX_CHARS < text.length;
  return ok(
    `Source: ${D3_REPO}/docs/${want}.md (characters ${from}-${from + part.length} of ${text.length})\n\n${part}` +
      (more ? `\n\n… more: call read-d3-api with page "${want}" and offset ${from + MAX_CHARS}` : ""),
  );
}

// The docs are pages of the d3js.org site: drop its Vue setup scripts, live
// chart components (<PlotRender …/>, <ColorRamp …/>) and HTML comments, which
// are noise to a model. Code blocks and prose are kept as they are.
function stripSite(md) {
  return md
    .replace(/<script\b[\s\S]*?<\/script>\s*/g, "")
    .replace(/<!--[\s\S]*?-->\s*/g, "")
    .replace(/^<[A-Z][A-Za-z]*\b[\s\S]*?\/>\s*$/gm, "")
    .replace(/\n{3,}/g, "\n\n");
}

async function viaResource(uri) {
  try {
    const r = await readResource({ method: "resources/read", params: { uri } }, {});
    return ok(clip(r.contents.map((c) => c.text).join("\n\n")));
  } catch (e) {
    return fail(String(e && e.message ? e.message : e));
  }
}

server.setRequestHandler(ListToolsRequestSchema, async (req, extra) => {
  const r = await listTools(req, extra);
  return { tools: [...r.tools.filter((t) => !HIDDEN.has(t.name)), ...EXTRA_TOOLS] };
});

server.setRequestHandler(CallToolRequestSchema, async (req, extra) => {
  const { name, arguments: args = {} } = req.params;
  if (name === "search-d3-docs") return viaResource(`d3-search://${String(args.query || "").trim()}`);
  if (name === "d3-topic") return viaResource(`d3-topic://${String(args.topic || "").trim().toLowerCase()}`);
  if (name === "read-d3-api") return readApi(args.page, args.offset);
  if (HIDDEN.has(name)) return fail(`${name} is turned off in roc: upstream only returns a placeholder.`);
  return callTool(req, extra);
});

await server.connect(new StdioServerTransport());
