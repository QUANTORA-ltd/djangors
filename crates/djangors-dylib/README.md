# djangors-dylib

Internal dynamic-linking container crate for `djangors`'s `dynamic_linking` feature.

Enable it in development builds via `djangors`:

```toml
[features]
fast-dev = ["djangors/dynamic_linking"]
```

Or run `dj run --fast`. Keep `dynamic_linking` disabled in `--release` builds so
production binaries remain single statically linked executables.
