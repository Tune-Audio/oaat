# cpal 0.15.3, patched

This directory is the cpal 0.15.3 crate as published on crates.io
(sha256 `873dab07c8f743075e57f524c583985fbaf745602acbe916a01539364369a779`),
minus its `.github` directory and `Cargo.lock`, with one change.

## The change

`src/host/coreaudio/macos/mod.rs`, in `supported_configs()` and
`default_config()`: the AudioUnit used to read the buffer size range is opened
in the scope being queried, instead of always in the input scope.

```diff
-            let audio_unit = audio_unit_from_device(self, true)?;
+            let audio_unit =
+                audio_unit_from_device(self, scope == kAudioObjectPropertyScopeInput)?;
```

## Why

Upstream 0.15.3 enables input I/O on the unit even when listing output
configurations. On a device with no input stream that is not the system default
output (USB DAC, built-in speakers, display audio), this fails with
`kAudioUnitErr_InvalidPropertyValue` (-10851). `Host::output_devices()` filters out
every device whose `supported_output_configs()` fails, without logging, so those
outputs never appear. cpal 0.17 opens the unit in the right scope.

Only the CoreAudio (macOS) backend is touched: WASAPI, ALSA and the other
backends compile from the exact same source as upstream 0.15.3.

## Removing it

Delete this directory, the `[patch.crates-io]` entry and the `exclude` line in
the workspace `Cargo.toml` when OAAT moves to cpal 0.17.
