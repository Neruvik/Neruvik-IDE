# The Runs panel

Code: `src/ui/run_panel.rs` with `run_panel/` (`items.rs` for what is in the list, `list.rs`, `details.rs`), `src/runs/memory.rs` for what a project remembers, `src/runs/findings.rs` for what an output says, `src/make.rs` for the Makefile. Design: frames **Uruchamianie · Panel · …** of `Neruvik-IDE-Runs.fig` and `previews/runs-panel-*.png` in `Neruvik/Neruvik-IDE-Design`.

Everything that runs is here: the targets of the Makefile, the configurations and files that ran. To show the output of a run, call `App::show_run`.

- The list stays while something runs. A row has the state, the name, a description, and the time or when it failed. A state has a shape of its own, not only a color.
- A click chooses. Only a double click, Enter or a button starts something.
- The list is one stop of the Tab key.
- One more run of the same thing, and a file that ran, have rows of their own, "Other runs", until their output is cleared.
- Beside the list is the output of the chosen one. Without an output there is what it would do: the order of the targets, its commands and the last runs. The order has only what the Makefile names; variables are not expanded.
- After a failure the target that stopped it is red in the order, and the first error whose file is in the project has a link. While something runs, the first address of this computer in its output has a button that opens it. It is the address that was printed: nobody asked the server.
- A run of tests has the bar of the results, and no second one.
- A narrow panel has the details below the list, unless it is also low.
- The last eight runs of a thing, the pins and the questions before a run are in `.neruvik/session.json`.
