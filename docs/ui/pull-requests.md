# The review of a pull request

Code: `src/review.rs` (state, requests, what the page asks for) with `review/`: `list.rs` (the panel), `page.rs` (header, tabs, notices), `changes.rs` (files and cards), `boxes.rs` (threads, comments, drafts), `talk.rs` (the conversation), `finish.rs` (the verdict), `files.rs` (a diff as rows and places), `kept.rs` (what a project remembers) and `send.rs` (what `gh` and `glab` are asked). Design: frames **git-pull-request** and **git-finish-review**, `previews/git-pull-request-*.png` and `previews/git-finish-review-*.png` in `Neruvik/Neruvik-IDE-Design`.

- The list is grouped by what a pull request waits for. A draft is a draft whatever its decision is.
- A comment waits for the verdict and goes out with it. Until then it is in `.neruvik/session.json`, with the text of the verdict and the files that were viewed. A reply goes out at once: it answers somebody.
- GitHub takes a review as a whole. GitLab takes comments one by one, so what did not go out after an error is still there.
- What belongs to a line is a box below it (`boxes::surface`). One in the accent color is a draft of the agent, which nobody else sees.
- A settled thread is one line until it is opened. A thread whose line the changes no longer have is only in the conversation.
- A comment that waits and lost its line stands above the files, and the review cannot be sent with it.
- A viewed file is folded. The mark is about the changes of the file: other changes take it away, moved lines do not. The forge does not know of it.
- The comments keep the commit whose changes are shown. When the pull request has a newer one, a notice offers to read it again.
- Lines are painted by `diff_view::Rows`, the painter of the diff of Git, and only those in view. A card out of view takes the height it had, or a guess, so jump with `Review::jump` and not with an offset.
- A click on a line opens the field for a comment. Lines are no stops of Tab: with the keyboard, step to a change and take **Comment on the current change** from the menu "…".
- In a narrow page the list of files goes away, and the button to the browser moves into the menu.
