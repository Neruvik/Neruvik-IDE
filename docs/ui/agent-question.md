# The question of an agent

Code: `view` in `src/permission.rs`. Design: board "Choosing and questions" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

When an agent needs permission, the question is a card with an amber edge where that agent is: above the message in the panel of the agent, or on the card of a task. It covers no code.

- It takes no key and no focus. Work goes on, and Enter and Escape in the editor never answer it.
- When it waits, the button in the title bar says **Agent waits** in amber. A click opens the panel with the question. ⌘/Ctrl+Shift+A does the same and moves the focus to **Deny**; while no question waits, this key belongs to the editor.
- The panel never opens by itself.
- There is one question at a time, the oldest first, with "1 of 2" when more wait.
- The command is shown whole. A long one wraps and scrolls.
- The box **Always allow …** keeps the rule. It is not there for a commit or a push, which are checked for secrets each time.
- For a command that is known to delete something, **Allow** is red. This is only a hint: a command that deletes in another way looks like any other.

Unsaved changes, or a branch that would be lost, are [dialogs](dialogs.md).
