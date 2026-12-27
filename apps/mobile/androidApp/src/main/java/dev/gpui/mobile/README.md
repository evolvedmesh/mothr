# gpui-mobile's Java half

From [longbridge/gpui-mobile](https://github.com/longbridge/gpui-mobile) at `7548ebc` (Apache-2.0,
`LICENSE-APACHE`), next to its Rust half in `vendor/gpui-mobile`, which finds these classes and
methods by name.

- `GpuiClipboard`: unchanged.
- `GpuiInputActivity`: the text input behind the on-screen keyboard. Changed to extend `Activity`
  instead of `NativeActivity` (Mothr uses gpui-mobile's `host` entry point, see
  `crates/mothr-mobile/src/android.rs`), with `gpuiKeyboardClosed` and `gpuiIsTyping` added.
