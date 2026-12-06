# Contributing to Neruvik

Thank you for helping improve Neruvik. Contributions can include bug reports, documentation, design, tests, and code. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- Use English in issues, pull requests, documentation, comments, and project discussions so contributors can participate across languages.
- Search existing issues and pull requests before opening a new one. For a substantial change, open an issue first to discuss the approach.
- Report security vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in a public issue.

## Development setup

Install stable Rust with rustfmt and clippy, and Git. See the [README](README.md) for platform prerequisites and optional integrations. Clone the repository, create a branch from `main`, and run `cargo run --locked` to start the application.

## Submitting a change

1. Keep the change focused, explain the problem and behavior, and add or update documentation and tests where appropriate. Write each commit message as a single line of at most 160 characters, without a body.
2. Run the checks below. Describe any checks you could not run and why in the pull request.
3. Open a pull request against `main`, link any relevant issues, and describe how to verify the change. Screenshots are useful for visual changes.
4. Respond to review feedback. Maintainers may request changes before merging.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

CI runs these checks on Linux and Windows for every pull request and push to `main`; the release workflow runs them on macOS before packaging. Branch protection requires the Linux and Windows checks, together with one approving review, before merging. Some integration tests require external tools or services. For example, `NERUVIK_TEST_LSP=rust,php,go,typescript cargo test real_servers -- --ignored --nocapture` requires those language servers on `PATH`. Database tests connect to the servers given as `host:port:user:password:database` in `NERUVIK_TEST_POSTGRES` and `NERUVIK_TEST_MYSQL`, for example `NERUVIK_TEST_POSTGRES=127.0.0.1:5432:user:password:db NERUVIK_TEST_MYSQL=127.0.0.1:3306:user:password:db cargo test database`; without them only SQLite is tested. `NERUVIK_TEST_POSTGRES_SELF_SIGNED=1` adds a TLS check against a PostgreSQL server with a self-signed certificate.

## Review and merge bots

[CodeRabbit](https://www.coderabbit.ai) reviews pull requests against `main` using `.coderabbit.yaml` and the guidelines in `AGENTS.md`. It does not run on its own: when the work is ready, comment `@coderabbitai review`, and request it again after later pushes. A completed review of the latest commit is required before merging. Its `CodeRabbit` check blocks merging while a review runs or after it fails, but a commit pushed after the review gets a check titled `Review skipped`, which GitHub counts as passing, so request a new review before merging. Treat its comments like any other review: fix them or reply with the reason. Useful commands in a pull request comment:

- `@coderabbitai review` reviews the commits added since its last review; `@coderabbitai full review` reviews the whole pull request again, and also retries a failed review.
- `@coderabbitai resolve` resolves its comments once they are addressed.

[Mergify](https://mergify.com) runs the merge queue and branch commands from `.mergify.yml`. Commands need write access to the repository; the author of a pull request from a fork may also run `update` and `refresh` on it:

- `@mergifyio queue` merges an approved pull request with green checks, after bringing it up to date with `main`. `@mergifyio dequeue` takes it out.
- `@mergifyio rebase` rebases the branch on `main` and force-pushes it. It does not work for pull requests from forks; use `@mergifyio update` there, which merges `main` into the branch.

## Project conventions

Read [AGENTS.md](AGENTS.md) for repository conventions. Keep credentials and runtime data out of commits. Project settings and environment values may contain sensitive information. Do not edit the vendored egui text editor in `src/text_edit/upstream/` by hand: `sh scripts/vendor-text-edit.sh` refreshes it from the egui version in `Cargo.lock` and applies `scripts/text_edit.patch`; `--check` verifies it. Add new editor behavior through the `Extension` trait.

By submitting a contribution, you confirm that you have the right to license it and agree to its distribution under the project's [MIT License](LICENSE). If rights to any part belong to an employer, client, or other party, obtain permission before submitting it. Keep third-party attribution and license notices intact, and identify the origin and license of any third-party material in the pull request.

When changing `Cargo.lock`, review the dependency licenses and regenerate the report with `sh scripts/update-license-report.sh` using [cargo-about 0.7.1](https://github.com/EmbarkStudios/cargo-about/releases/tag/0.7.1). Check whether new or updated packages need upstream notices in `licenses/additional-notices.txt`, particularly if they bundle native code, fonts, or other assets. Before redistributing an older binary, use the license notices for the dependency versions in that release.

## Translations

The interface is in English with Polish as a second language. Texts live in `locales/<area>.yml` ([rust-i18n](https://github.com/longbridge/rust-i18n) format version 2) and every key carries both languages:

```yaml
git.panel.pushed:
  en: "Pushed %{branch}"
  pl: "Wypchnięto %{branch}"
```

- Never write user-visible text as a string literal in `src/`: add a key and call `t!("area.key", name = value)`. Use named placeholders for whole sentences instead of concatenating fragments.
- Quote every value, and keep the same `%{placeholders}` in both languages.
- For counts use `i18n::plural("area.files", n)` with `.one`, `.few` and `.many` keys: Polish needs all three (1 plik, 2 pliki, 5 plików); in English `few` and `many` are the same.
- English uses Title Case for buttons, menu items and titles, and sentence case for messages and tooltips.
- If you don't speak Polish, add the English text and write the Polish value as your best attempt, and say so in the pull request; a maintainer will check it.
- `cargo test` checks that every key has both languages with matching placeholders, that every key used in `src/` exists, and that no Polish text is left in string literals outside tests.
- Prompts sent to the AI agent are written in English and ask the model to answer in the interface language.
