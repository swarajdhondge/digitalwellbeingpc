# Contributing to Pulse

Thanks for helping improve Pulse. Bug reports, fixes, docs and design ideas are all welcome.

By contributing you agree your work is licensed under [GPL-3.0](LICENSE) and you follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

## Setup

Requires the Rust toolchain in [`rust-toolchain.toml`](rust-toolchain.toml) and, on Linux, a few development packages.
The steps for each system are in [BUILDING.md](BUILDING.md).

```sh
cargo build --release --locked      # build every program
cargo test --workspace --locked     # the tests (must pass)
```

What is tested, where and when is in [TESTING.md](TESTING.md).

## Layout

| Path | What it is |
|---|---|
| `crates/pulse-core/` | The rules and the counting: screen time, limits, breaks, focus, bedtime, insights, reports. No system calls |
| `crates/pulse-store/` | The data file: the encrypted database, the import of Pulse 2.x data, backups |
| `crates/pulse-service/` | The service: the one local door that every screen, the command line and AI apps use |
| `crates/pulse-helper/` | The small helper that runs for each signed-in user: alerts, tray, front window |
| `crates/pulse-shell/` | The window (a system web view with pages in plain HTML, CSS and JavaScript) |
| `crates/pulse-cli/` | The `pulse` command-line tool and the MCP server |
| `crates/pulse-sys-*` | The system part for Windows, macOS and Linux |
| `crates/pulse-update/`, `pulse-http/`, `pulse-link*/`, `pulse-types/`, `pulse-texts/` | Updates, the one HTTPS client, linking PCs, shared types, the words of the app |
| `texts/` | The words of the app, one JSON file per language |
| `spec/` | The door, the data format and the insight rules |
| `installer/` | Packaging for each system |

## Pull requests

1. Open or find an issue first for anything bigger than a small fix.
2. Keep each PR to **one** change. Unrelated refactors, renames, formatting sweeps and features go in separate PRs.
3. Add or update a test that fails without your change.
4. **Test it yourself and show it.** Run the tests and use the change in the running app. In the PR,
   list what you ran and what you saw, with a screenshot for UI changes. PRs without this are closed.
5. CI must be green.
6. Use a [Conventional Commits](https://www.conventionalcommits.org/) title, e.g. `fix: stop counting the desktop as File Explorer`.
7. Don't commit build output, installers, archives or personal data.

## AI-assisted contributions

Using AI tools is fine. You are still the author, so:

- **Understand every line** you submit and be ready to explain it in review.
- **Run it.** Test the change in the app yourself. Tests written by the same tool that wrote the code are
  not enough on their own.
- **Keep it minimal.** No generated boilerplate, speculative abstractions, unused code or restated comments.
- **Say so** in the PR description when a tool wrote a significant part of the change.

PRs that are large, unfocused or clearly unreviewed may be closed with a request to split or trim them.

## Translations

All app text lives in `texts/`, one JSON file per language: `texts/en.json` is English and the other files are
named by language tag (`de`, `es`, `pt-BR`, `zh-Hans` and so on). Each file is one flat object of `"Key": "text"`.

To fix a translation, edit the text in that language's file and keep the key and any `{0}` placeholders.

To add a language:

1. Copy `texts/en.json` to `texts/<tag>.json`, using a language tag such as `ko`, `pt-BR` or `zh-Hans`, and translate only the values.
   Keep the keys and every `{0}` placeholder.
2. Add the tag to `LANGUAGES` and the file to `FILES` in `crates/pulse-texts/src/lib.rs`.
3. Run `cargo test -p pulse-texts --locked`. It checks that the file uses known keys and keeps every placeholder.
   A key you leave out falls back to English, but the test fails unless that key is listed in `texts/untranslated.txt`.
4. Run the app, pick the language in Settings, and check every page for cut-off or overlapping text. Add screenshots to the PR.

New text in code goes into `texts/en.json` first. The test fails on a key that code uses and English lacks.

## Bugs and security

Use the issue templates for bugs and feature requests. Report security issues privately as described in
[SECURITY.md](SECURITY.md).
