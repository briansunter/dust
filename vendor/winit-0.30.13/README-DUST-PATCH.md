# Vendored winit 0.30.13 — Dust narrow macOS close-crash backport

Source: verbatim copy of crates.io `winit 0.30.13`
(`registry/.../winit-0.30.13`, checksum
`a6755fa58a9f8350bd1e472d4c3fcc25f824ec358933bba33306d0b63df5978d`),
including its `LICENSE` (retain; do not strip).

Narrow patch: `src/platform_impl/macos/window.rs` `Drop` only.
Upstream reference (patch logic only, NOT a version float):
- https://github.com/rust-windowing/winit/pull/4728
- commit `340c46f96a0931a9de3c5033cb2237fa3937b3d3`
- 0.31 file `winit-appkit/src/window.rs` + `winit/src/changelog/unreleased.md`
  ("On macOS, fix a dropped window staying on screen on Macs with a Touch
  Bar, where closing it made AppKit throw an `NSRangeException` in the next
  display cycle.")

Adaptation for 0.30: same three steps before `close()` inside existing
`get_on_main` + `autoreleasepool` — `makeFirstResponder(None)` (ignored),
`orderOut(None)`, runtime-looked-up `+[CATransaction flush]` via
`AnyClass::get("CATransaction")` (objc2 0.5 takes `&str`) + `msg_send!`
(no new dependency) — then `close()`. No `process::exit`, no exception
suppression, no accessibility changes.

REVERT-WHEN: a released winit contains the above changelog entry. Then delete
`vendor/winit-0.30.13/` and the `[patch.crates-io]` section in `Cargo.toml`,
run the canonical lock update, rebuild, re-verify native close.
