#!/usr/bin/env node
/**
 * plait-mcp (WASM): Thin stdio JSON-RPC 2.0 MCP server backed by plait-wasm.
 */

import { createInterface } from "node:readline";
import { writeFile } from "node:fs/promises";
import { extname } from "node:path";
import { performance } from "node:perf_hooks";
import { loadPlait } from "./index.mjs";

const VERSION = "0.1.0";

function buildToolsSchema(specText) {
  return [
    {
      name: "eval",
      description: `Run transactional code; returns compact invariants diff.\n${specText}`,
      inputSchema: {
        type: "object",
        properties: {
          code: { type: "string" },
          strict: { type: "boolean" },
        },
        required: ["code"],
      },
    },
    {
      name: "inspect",
      description: "Session invariants, or domain spec if topic set.",
      inputSchema: {
        type: "object",
        properties: { topic: { type: "string" } },
      },
    },
    {
      name: "tx",
      description: "CoW snapshot: checkpoint|rollback|undo|reset.",
      inputSchema: {
        type: "object",
        properties: {
          action: { type: "string", enum: ["checkpoint", "rollback", "undo", "reset"] },
          tag: { type: "string" },
        },
        required: ["action"],
      },
    },
    {
      name: "export",
      description: "Export session item or bundle to file.",
      inputSchema: {
        type: "object",
        properties: {
          path: { type: "string" },
          target: { type: "string" },
          bundle: { type: "boolean" },
          size: { type: "integer" },
        },
        required: ["path"],
      },
    },
  ];
}

async function handleToolCall(engine, session, name, args) {
  try {
    if (name === "eval") {
      if (typeof args?.code !== "string") return [true, "ERR: missing 'code' string"];
      const t0 = performance.now();
      const strict = args.strict === undefined ? true : Boolean(args.strict);
      const obs = session.eval(args.code, { strict });
      const ms = performance.now() - t0;
      return [false, obs.text.replace("[0.00ms]", `[${ms.toFixed(2)}ms]`)];
    }
    if (name === "inspect") {
      if (typeof args?.topic === "string" && args.topic.trim()) {
        return [false, engine.specTopic(args.topic)];
      }
      return [false, session.inspect().text];
    }
    if (name === "tx") {
      const action = typeof args?.action === "string" ? args.action : "";
      const tag = typeof args?.tag === "string" ? args.tag : "default";
      return [false, session.tx(action, tag)];
    }
    if (name === "export") {
      if (typeof args?.path !== "string") return [true, "ERR: missing 'path'"];
      const p = args.path;
      const ext = extname(p).replace(/^\./, "").toLowerCase();
      const target = typeof args.target === "string" ? args.target : "";
      const bundle = args.bundle === true;
      const size = Number.isInteger(args.size) ? args.size : 512;
      const bytes = session.exportBytes(ext, { target, size, bundle });
      await writeFile(p, bytes);
      return [false, `OK exported '${p}' (${bytes.length} bytes)`];
    }
    return [true, `ERR: unknown tool '${name}'`];
  } catch (err) {
    return [true, `ERR: ${err instanceof Error ? err.message : String(err)}`];
  }
}

async function runServer() {
  const engine = await loadPlait();
  const tools = buildToolsSchema(engine.spec({ gbnf: false }));
  const session = engine.createSession();

  const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
  const send = (obj) => process.stdout.write(JSON.stringify(obj) + "\n");

  for await (const line of rl) {
    const trimmed = line.trim();
    if (!trimmed) continue;

    let req;
    try {
      req = JSON.parse(trimmed);
    } catch (err) {
      send({ jsonrpc: "2.0", id: null, error: { code: -32700, message: `parse error: ${err.message}` } });
      continue;
    }
    if (!req || typeof req !== "object" || Array.isArray(req)) {
      send({ jsonrpc: "2.0", id: null, error: { code: -32600, message: "invalid request: expected JSON object" } });
      continue;
    }

    if (req.id === undefined) continue;
    const { id, method } = req;

    if (method === "initialize") {
      send({
        jsonrpc: "2.0",
        id,
        result: {
          protocolVersion: "2024-11-05",
          capabilities: { tools: {} },
          serverInfo: { name: "plait-mcp", version: VERSION },
        },
      });
    } else if (method === "ping") {
      send({ jsonrpc: "2.0", id, result: {} });
    } else if (method === "tools/list") {
      send({ jsonrpc: "2.0", id, result: { tools } });
    } else if (method === "tools/call") {
      const [isError, text] = await handleToolCall(
        engine,
        session,
        req.params?.name ?? "",
        req.params?.arguments ?? {}
      );
      send({
        jsonrpc: "2.0",
        id,
        result: { content: [{ type: "text", text }], isError },
      });
    } else {
      send({ jsonrpc: "2.0", id, error: { code: -32601, message: `method not found: ${method}` } });
    }
  }
  session.free();
}

runServer().catch((err) => {
  process.stderr.write(`ERR: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
});
