# Plugins

Declarative only: a plugin is a data file, StreamCraft never runs third-party code.

Put `*.toml` or `*.json` files in `<data_dir>/StreamCraft/plugins/` (macOS: `~/Library/Application Support/StreamCraft/plugins/`, Linux: `~/.local/share/StreamCraft/plugins/`, Windows: `%APPDATA%\StreamCraft\plugins\`). Settings > Plugins has an "Open plugins folder" button. Plugins are read at startup.

```toml
name = "my-plugin"
api_version = 1          # must be 1, otherwise the plugin is skipped

[[rules]]
match = "substring"      # or "regex" (Rust regex syntax); default "substring"
pattern = "/__media__/"
kind = "hls"             # hls | dash | progressive | ignore
```

- Rules are matched against every network request URL and page URL.
- `ignore` rules win over everything (including built-in detection). Otherwise a rule adds a candidate the built-in heuristics miss.
- Invalid `api_version`, unknown `kind`, or invalid regex: the whole file is skipped with a warning (shown in Settings, and by `streamcraft doctor`).
- Plugins cannot disable the DRM gate: protected streams are always refused.

See `docs/plugins/example.toml`.
