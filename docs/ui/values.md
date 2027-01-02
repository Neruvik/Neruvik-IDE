# Values

Code: `src/theme.rs`. Design: boards "Foundations" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`. The numbers are in the code; write no literal ones in the modules.

| Module | What |
| --- | --- |
| `text` | `TITLE` of a page, `HEADING` of a dialog or section, `BODY` for content and controls, `SMALL` for descriptions and small buttons, `CAPTION` for captions and counts, `CODE` |
| `radius` | `CHECKBOX`, `SMALL` for small controls and rows, `CONTROL` for buttons and fields, `WINDOW` for dialogs |
| `row` | Rows of lists: `DENSE`, `NORMAL`, and `TALL` for a name with a description |
| `bar` | The measures of the bars of panels |
| `tab` | The measures of tabs |
| `field`, `list` | The measures of text fields, drop-downs and their lists |
| `checkbox` | The measures of checkboxes and switches |
| `badge`, `chip`, `message`, `section`, `card` | The measures of badges, chips, messages, section headers and cards |
| `control` | Controls: `HEIGHT` in forms, `TOOLBAR`, `ROW`, and the gaps and icons in them |

- A test finds sizes of text that are written in a module. The code in the editor and the preview of Markdown have sizes of their own.
- Labels are in sentence case: "Open file", not "Open File". Names keep their capital letters, and a test has the list of them.
- Colors of text have a contrast of at least 4.5:1 on the surfaces they are used on, which a test measures for every theme.
- Colors come from `pal()` by their role, such as `accent` or `error`.
- Everything that can be pressed shows the keyboard focus. The components do it; for another control call `button::focus_ring`, or `button::focus_ring_in` where there is no room around it.
- The text editor, the diff and the conflict view keep their own measures for lines and gutters.
