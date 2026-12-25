# Contributing to Nalv

Thank you for helping. Code, comments, issues and docs are in English.

Before opening a pull request, run:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Keep pull requests focused on one change and add a test for logic you change.

## Layout

| File | Responsibility |
| --- | --- |
| `src/app.rs` | Window, tabs, shortcuts, mouse, panels |
| `src/session.rs` | Shell process and terminal emulation |
| `src/input.rs` | Key, paste and mouse encoding |
| `src/view.rs`, `src/render.rs` | Layout and GPU drawing |
| `src/ai/` | Providers, secret redaction, risk hints |
| `src/config.rs`, `src/theme.rs` | Settings and colors |

## Safety rules

Changes must keep these true: no command runs automatically, nothing is sent
without a preview and confirmation, and terminal output is treated as untrusted.

## Security issues

Please report them privately to the maintainers, not in a public issue.
