# Neruvik

- Neruvik is a Rust desktop IDE, initially targeting macOS and later Windows.
- Keep project data inside `.neruvik`; never commit credentials or runtime data.
- Implement real behavior, report unsupported features explicitly, and test changes.
- Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
- Write Rust by `.claude/skills/rust-best-practices` (BeautifulRust); review with `.claude/skills/rust-review`. Lints live in `Cargo.toml` `[lints]` and `clippy.toml`: fix a warning rather than silence it, and use `#[expect(lint, reason = "...")]` on the narrowest item when it is genuinely wrong.
- Whenever `Cargo.lock`, `scripts/licenses.toml` or `scripts/license-report.hbs` changes, run `sh scripts/update-license-report.sh`, check `licenses/additional-notices.txt`, and include the result in the same change, as `CONTRIBUTING.md` describes. CI does not catch a stale report; release packaging fails only when `Cargo.lock` does not match it.
- Cover editor behavior a person can see with QA scenarios in `qa/scenarios` (see `docs/qa/README.md`): add one with each new feature and keep `docs/qa/catalog.md` current.
- Keep functions under 120 lines (clippy enforces it): split egui panels into methods that draw one part and return what was clicked, and handle the click after drawing.

## Interface components

Build new or changed interface from the shared components and the values of `src/theme.rs`, not from an `egui::Button`, a painted control or literal sizes and colors. Before you add or change a control, read its page, and only that one:

- [Buttons](docs/ui/buttons.md): with a text or an icon, and their icons
- [Links](docs/ui/links.md): a text that leads to a file, a view or a page on the web
- [Menus](docs/ui/menus.md): context menus, the menus of buttons and fields, and their entries
- [Tabs](docs/ui/tabs.md): switch what one place shows
- [Bars of panels](docs/ui/bars.md): the buttons at the edges of the window that open panels
- [Segmented choices](docs/ui/segmented.md): choose a value or a way to show something
- [Drop-down](docs/ui/drop-down.md): choose one of several options from a list
- [Text and search field](docs/ui/text-field.md): type a text, filter a list
- [Panels, toolbars and tooltips](docs/ui/panels.md): the top of a panel, a row of actions, a notice in the editor
- [Empty states](docs/ui/empty-states.md): nothing is there, it cannot be read or it is being read
- [Tables](docs/ui/tables.md): titles that order the rows, numbers and states in cells
- [Number field and slider](docs/ui/number-field.md): a number between two others
- [Radio buttons](docs/ui/radio.md): one of a few options that need a sentence each
- [Choosing from a list](docs/ui/choose.md): a dialog to pick one thing
- [Answers of the agent](docs/ui/agent-answers.md): a question, the steps, the answer and the changes
- [The Runs panel](docs/ui/runs.md): what can be run, its states and its output
- [The review of a pull request](docs/ui/pull-requests.md): changes with comments between the lines, and the verdict
- [Tasks and plans](docs/ui/tasks.md): the work of agents in the background, and lists of tasks in files
- [Databases](docs/ui/databases.md): the tree of sources, the dialog of a source, and the rows of a result
- [The question of an agent](docs/ui/agent-question.md): a card where the agent is
- [Checkbox and switch](docs/ui/checkbox.md): turn an option or a setting on or off
- [Messages](docs/ui/messages.md): say what went wrong, what is done or what to know
- [Badges and chips](docs/ui/badges.md): a count or a state on a pill, and something added that can be removed
- [Section headers](docs/ui/section-headers.md): a part of a panel that folds, with a count
- [List rows](docs/ui/list-rows.md): the rows of lists and trees
- [Cards](docs/ui/cards.md): one thing among others on a surface of its own, which can be pressed
- [Dialogs](docs/ui/dialogs.md): questions, forms and other modal windows
- [Tool windows](docs/ui/tool-windows.md): windows that stay open beside the work, and popups at the caret
- [Title bar and its menus](docs/ui/title-bar.md): the controls of the bar, menus with captions and rows, the search
- [Values](docs/ui/values.md): text sizes, roundings, heights, colors and the keyboard focus

Tabs, segmented choices and buttons look alike but are not the same to a keyboard or a screen reader:

- **Tabs** when views replace each other in one place and exactly one is shown.
- **A segmented choice** when a person picks a value or a way to show the same thing.
- **A button** when something happens, or when a second click undoes the first. The bars at the edges of the window are buttons, because a second click hides a panel.

Clippy refuses the controls of egui itself, such as `ui.button`: the list is in `clippy.toml`. It does not see a control that is painted by hand, so look for that in a review. Use `#[expect(clippy::disallowed_methods, reason = "...")]` only for a case that neither the components nor the design have, and name it in the pull request.

When a case is missing, extend the component and its design instead of making a variant in a module, and update its page in the same change. A new component gets a page of its own and a line here.

## Language

- Use English for project-facing documentation, issues, pull requests, code comments, and discussions, so contributors can follow them. Respect the requested language in direct conversations.
