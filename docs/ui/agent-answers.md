# Answers of the agent

Code: `src/ui/conversation.rs` (a question and what came of it), `src/preview/answer.rs` (the text of an answer), `src/agent/stream.rs` (`Step`), `src/agent/work.rs` (the card of the changes). Design: frames **Agent · odpowiedź** and **Agent · praca i zmiany** of `Neruvik-IDE.fig`, `previews/agent-answer-*.png` and `previews/agent-work-*.png` in `Neruvik/Neruvik-IDE-Design`.

- A question is at the right on `pal().active`, with room at its left. An answer has the width of the panel and no frame.
- The name of the agent is above an answer only when more than one agent answers in the conversation.
- An answer is Markdown, drawn by `Answer::show`. Do not draw the text of an agent with a label.
- A path in an answer is a link only when the project has that file. The list of files in memory decides, so drawing never reads the disk. An address that the agent wrote leads to a file of the project or to a web page, and to nothing else.
- Code has a bar with its file or its language, a button to copy it and one to put it at the caret of the open file. Undo takes it back in one step.
- A `Step` has a verb, what it was about and a note, such as the lines of a change. `quiet` is for steps that only read.
- Steps that only read are one folded line. Steps that change files or run commands are a card, open at first. While the agent works, the last six are shown.
- In the card of the changes, **Review** is the primary action, and **Undo all** is quiet and at the other end.
