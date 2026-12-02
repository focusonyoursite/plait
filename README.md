# Plait

**Pure-Rust boilerplate for stripping heavy desktop software into tiny, agent-native headless engines (CLI + stdio MCP + hardened HTTP/1.1 server + WASM).**

Instead of duplicating parser, CoW snapshot, MCP JSON-RPC, and HTTP worker-pool boilerplate for every new project, `plait` separates the reusable harness from the domain kernel via a single trait: `plait_kernel::DomainKernel`.

---

## Architecture

| Crate | Purpose |
|---|---|
| `plait-kernel` | Domain-agnostic `Session<T>` (Copy-on-Write `Arc` snapshots, `checkpoint`/`rollback`/`undo`, strict validation, `allow_fs_import` sandbox) + `DomainItem` & `DomainKernel` traits. |
| `plait-lang` | Generic transactional pipeline evaluator (`name = ctor(...) \| op(...)`, math, `#` comments, `\"` escapes, statement limits, auto-rollback on error). |
| `plait-runtime` | Reusable Unix CLI (`cli`), 4-tool stdio MCP server (`mcp`), and hardened multi-threaded HTTP/1.1 worker pool (`server`) parameterized over `<K: DomainKernel>`. |
| `plait-domain-svg` | Reference pure-Rust 2D vector kernel (`SvgKernel`) + `grammar/plait_svg.gbnf`. |
| `plait-app` | Thin 5-line binaries (`plait`, `plait-mcp`, `plait-server`) wiring `SvgKernel` into `plait-runtime`. |
| `plait-wasm` | Zero-dependency C-ABI WebAssembly bridge + browser-safe `js/index.mjs` & `js/plait-mcp.mjs`. |

---

## Quickstart

```bash
# Build & test all crates
cargo test --workspace --release

# Run the reference 2D SVG CLI
./run.sh eval --strict --out card.svg <<'EOF'
card = rect(140, 70)
  | fill("#0f172a")
  | stroke("#38bdf8", width=2)
  | add(text("PLAIT", at=(42, 42), size=20, fill="#f8fafc"))
  | pad(12)
EOF
```

### Start Modes (`run.sh` / `start.bat`)
```bash
./run.sh eval --out out.svg script.plait   # CLI mode
./run.sh --mcp                             # stdio JSON-RPC MCP server
./run.sh --server --bind 127.0.0.1:8080    # hardened HTTP/1.1 worker pool
```

---

## Creating a New Stripped Domain

See [`docs/NEW_DOMAIN.md`](docs/NEW_DOMAIN.md) for the 4-step recipe to replace `SvgKernel` with any headless engine (PDF/document layout, audio DSP, image filters, CAD, GIS, spreadsheets).
