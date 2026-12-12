# Screenshots for #60 (error toast placement)

Images only, for the PR description. Not meant to be merged.

Made with `cargo xtask smoke --demo` on the demo backend with `--demo-fail-sends`, offscreen, Qt 6.10.1, 1040x700, on 12/12/2026.

- `bar-*`: A, an inline error bar above the composer (recommended).
- `pill-*`: B, the toast pushed above the composer, with the timeline making room.
- `composer-*`: C, the error as the composer's first line.
