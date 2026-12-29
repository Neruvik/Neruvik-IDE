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

- Colors come from `pal()` by their role, such as `accent` or `error`.
- Everything that can be pressed shows the keyboard focus. The components do it; for another control call `button::focus_ring`, or `button::focus_ring_in` where there is no room around it.
- The text editor, the diff and the conflict view keep their own measures for lines and gutters.
