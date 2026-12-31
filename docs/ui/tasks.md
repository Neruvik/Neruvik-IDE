# Tasks and plans

Code: `src/tasks.rs` (the board of background tasks), `src/specs.rs` (plans as Markdown), `src/ui/tasks_panel.rs` with `tasks_panel/`: `task.rs` and `plan.rs` (the pages), `state.rs` (how a state is said and drawn) and `new.rs` (the dialogs). Design: frames **Zadania · …** of `Neruvik-IDE.fig`, `previews/tasks-*.png` in `Neruvik/Neruvik-IDE-Design`.

- The panel is a list. It has one main action, **New tasks** or **New plan**, which opens a dialog. What is done with one task or plan is on its page.
- A task is in the group of what it needs: `Task::group`. One that failed or was stopped waits for the person too.
- A state has a shape of its own besides the color. Take the words, the color and the shape from `state.rs`, also in a plan.
- `Tool::Task` and `Tool::Plan` are tabs of the editor, one for each task and plan. Open them with `show_tool` and `open_plan`.
- The work can be delivered once the person has opened the changes of every file, one by one or all at once. A new run of the agent starts the review anew.
- The question of an agent is on the page of its task. `App::show_question` goes there.
- A plan is a Markdown file: the title, a section **Goal** and one **Tasks** with `- [ ]`. The page changes single lines with the functions of `specs.rs` and keeps everything else. It does not write while the file has unsaved changes.
- In a plan one row has the buttons: the one under the pointer or with the focus, at first the next open task. The menu "…" moves a task as the dots do.
- What a task needs after a restart is in `.neruvik/tasks.json`: its state, commit, files and findings. That the changes were seen is not kept.
