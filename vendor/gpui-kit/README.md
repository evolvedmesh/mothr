# gpui-kit (patched)

`src/lib.rs` is gpui-kit 0.10.0's, unmodified ([longbridge/gpui-kit](https://github.com/longbridge/gpui-kit),
Apache-2.0, `LICENSE-APACHE`). Only `Cargo.toml` differs: `gpui-pre-platform` and `gpui-pre-web`
are used without their default `multithreaded` feature.

That feature makes GPUI's web platform start threads. It needs a nightly compiler and
`SharedArrayBuffer`, which browsers only give to HTTPS pages with cross-origin isolation, and
Mothr's web client is opened over plain HTTP on the local network or a tailnet. On the desktop
the feature does nothing.

The workspace uses this copy through `[patch.crates-io]`, so crates still say `gpui-kit = "0.10"`.
When gpui-kit is upgraded, copy the new `src/lib.rs` and versions here, or delete this folder and
the patch once gpui-kit has a way to turn the feature off.
