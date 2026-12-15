# Capture the locked Rust dependencies

Use the release toolchain and a clean checkout. Populate an isolated Cargo home with `cargo fetch --locked --manifest-path agent/Cargo.toml` and the same command for `ui/Cargo.toml`. Keep the original crates.io packages in that cache until collection finishes. With network access disabled, run

```sh
python3 tools/sources/cargo_sources.py "$NEW_DIRECTORY"
python3 tools/sources/test_cargo_sources.py
```

The collector uses Cargo's frozen mode. It checks every vendored file and its Cargo checksum against the original package identified by the lockfiles. Cargo omits Git ignore and attributes files from vendored packages. Both target graphs include normal and build dependencies with enabled features. These graphs describe resolution for the default feature set. They do not prove which native objects were linked.

Unpack `cargo.tar.zst` into a separate empty directory. Compare `wallview.commit` and everything under `inputs/` with the matching WallView archive. Keep `.cargo/config.toml` beside `vendor/` in the same layout as the archive. Cargo searches from the invocation directory. From that directory, with a preinstalled toolchain, an empty Cargo home, fresh target directories and a native ARM64 Linux build environment, run

```sh
cargo build --frozen --release --manifest-path "$WALLVIEW/agent/Cargo.toml" --bin wallview-agent --bin wallview-kiosk
cargo build --frozen --release --manifest-path "$WALLVIEW/ui/Cargo.toml" --bin wallview-ui
```

The Buildroot post-build environment clears environment variables. A future build driver must supply this source replacement there as well and verify the full offline build. Collect the matching Rust toolchain and standard library sources, generated inputs, native libraries and link records separately.

Carry the [voice notices](../../agent/notices/VOICE.md), all accompanying licence texts and [API licence](../../agent/proto/LICENSE) into source and binary materials. They cover these adaptations and schemas. Crate licence review, model rights and final installation of notices are separate steps.
