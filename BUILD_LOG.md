# BillCraft Build Log

## 2026-12-22 -- v0.3.0 (pre-release)

- **Gates** (`scripts/release.ps1`, clean clone, separate `CARGO_TARGET_DIR`): fmt, clippy `-D warnings`, 29 tests passed, 0 failed.
- **Checks on the shipped files**: checksums, MCP `initialize` and `tools/list`, window started and looked at. Silent install, start and uninstall; nothing left behind.
- **Found by looking at the window, not by a test**: headings were empty boxes, because the standalone window never called `theme::install_fonts`; and the window never painted its background, so light mode was dark text on black. Both fixed before publishing.
- **Result**: GitHub release v0.3.0; asset digests on GitHub match the local files.
