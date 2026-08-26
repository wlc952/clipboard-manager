# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project status

A macOS clipboard manager, redesigned (2026-08) as a Cargo **workspace** with a pure core library and two thin frontends. See `docs/REDESIGN.md` for the architecture and plan, and `docs/LEARNING.md` for a beginner-oriented walkthrough. `docs/DESIGN.md` is the long-term vision and does **not** match the current code (it describes a Tauri+React app; the GUI is actually **egui**, pure Rust, no Node).

## Workspace layout

- `core/` — `clipboard-core`: pure engine, **no UI dependencies**. Modules: `model`, `storage` (SQLite), `config`, `privacy`, `history` (HistoryService), `monitor` (poller + source traits). Typed errors via `thiserror` (`CoreError`).
- `cli/` — `clipboard-cli`: CLI shell (binary name `clipboard-manager`), uses `anyhow`.
- `gui/` — `clipboard-gui`: egui/eframe desktop app; monitor runs on a background `std::thread` pushing events over an mpsc channel.

## Commands

```bash
cargo build --workspace          # build all crates
cargo test --workspace           # 40 core unit tests
cargo clippy --workspace --all-targets -- -D warnings   # must stay clean
cargo fmt --all
cargo run -p clipboard-cli -- <subcommand>
cargo run -p clipboard-gui       # desktop app (starts monitoring immediately)
cargo run -q -p clipboard-core --example source_app     # print frontmost app bundle id
```

CLI subcommands: `list/ls [--limit N] [--query Q] [--favorites] [--order used]`, `search <q>`, `monitor`, `read`, `clear`, `remove/rm <id>`, `get <id>`, `favorite <id> [--off]`, `pin <id> [--off]`, `stats`, `config show|path|init`. IDs accept an 8-char prefix.

## Architecture notes

- **Dedup + limits live in exactly one place**: `HistoryService::record()` → `find_by_hash` → if found `update_last_used`, else `save` then `evict_oldest_over_count/size`. Do not re-implement this in frontends.
- Storage: `ClipboardStorage` trait + `Database` (rusqlite bundled, WAL). DB at `dirs::data_dir()/clipboard-manager/clipboard.db`. Migrations = `CREATE TABLE IF NOT EXISTS` + column backfill via `PRAGMA table_info`/`ALTER TABLE` (upgrades old MVP DBs). Eviction never deletes `pinned` rows.
- Monitor: `ClipboardMonitor::poll_once()` is the testable single step (hash-compare → resolve source app → privacy filter). `ClipboardSource` / `SourceAppResolver` traits allow mocks; production uses arboard + objc2 `NSWorkspace` (macOS-only dep, degrades to `None`).
- Config: `config.json` next to the DB dir (`ConfigManager`), every struct `#[serde(default)]` so partial files merge with defaults.
- Privacy filter matches bundle ids with `*`/`?` wildcards; unknown source app (`None`) is **recorded**, not skipped.
- GUI details: egui 0.36 API (`eframe::App::ui(&mut self, root: &mut egui::Ui, …)`, `egui::Panel::top/bottom`); CJK fonts loaded at startup from system candidates (egui's default font has no Chinese glyphs — keep `setup_cjk_fonts`).

## Conventions

- All code comments, CLI/UI strings, and docs are written in **Chinese** — match that for user-facing text and comments.
- Core returns `CoreResult<T>` (thiserror); CLI/GUI convert to anyhow/status strings at the edge.
- Edition 2024; let-chains (`if let … && let …`) are already used and clippy-clean.
