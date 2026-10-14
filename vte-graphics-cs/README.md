# vte-graphics-cs

Vendored [`vte-graphics`](https://crates.io/crates/vte-graphics) 0.15.0
(Apache-2.0 OR MIT), which is upstream `vte` 0.15.0 plus graphics support:

- `handler.hook`/`handler.put`/`handler.unhook` are forwarded to the `Handler`
  implementation. Upstream `vte`'s `Performer` drops DCS payloads with a debug
  log, so Sixel data can not reach the terminal.
- `Handler::graphics_attribute` receives `CSI ? Pi ; Pa S` (XTSMGRAPHICS). The
  handler receives the raw `Params`, so the optional `Pv` values (used by the
  `set` operation) are available; `vte-graphics` only forwarded `Pi` and `Pa`.
- `Handler::osc_unhandled` receives OSC sequences without a dedicated handler
  method, instead of the message being logged inside the parser.

`vte-graphics` renames those DCS methods to `dcs_hook`/`dcs_put`/`dcs_unhook`;
this copy keeps the upstream `hook`/`put`/`unhook` names, so the terminal's
`Handler` implementation stays consistent with stock `vte`.

Consumed by `alacritty_terminal` as a path dependency under the `vte` name
(`vte = { path = "../vte-graphics-cs", ... }`).
