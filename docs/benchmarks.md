# Benchmarks

## Startup and memory

### Windows

Startup to the first window and memory with this repository open, measured with [`scripts/bench-windows.ps1`](../scripts/bench-windows.ps1) on a laptop with an Intel Core i5-1335U, 16 GB RAM and Windows 11, on AC power. Median of 10 warm launches; memory is the private working set of the whole process tree (Task Manager's Memory column) 10 seconds after launch.

| Editor | Startup | Memory |
|---|---|---|
| **Neruvik** (main, December 2026) | **174 ms** | **37 MiB** |
| VS Code 1.148 | 261 ms | 1001 MiB |
| WebStorm 2026.2 | 994 ms | 1646 MiB |

### macOS

Measured with [`scripts/bench-macos.swift`](../scripts/bench-macos.swift) on an Intel MacBook Pro with a Core i5-1038NG7, 16 GB RAM, and macOS 26.7.3. Each editor opened the same checkout of this repository at `124ab9e`. VS Code used a separate profile with no added extensions. The script discards the first launch and reports 10 warm launches. For each launch it sums resident memory (RSS) across the process tree 10 seconds after the first visible window.

| Editor | Startup median (min–max) | Memory median |
|---|---:|---:|
| **Neruvik** (release, `124ab9e`) | **615 ms** (577–680 ms) | **98 MiB** |
| VS Code 1.135.0 | 1381 ms (1301–1408 ms) | 1446 MiB |
| IntelliJ IDEA 2026.2.1 | 1813 ms (1701–2035 ms) | 2058 MiB |

The startup timer stops at the first visible window. Painting and indexing can continue afterward, and memory can grow as language servers and indexes warm up. Run the scripts to compare the editors on your machine.

### Linux

Measured with [`scripts/bench-linux.py`](../scripts/bench-linux.py) on a desktop with an AMD Ryzen 9 5900X, 126 GB RAM, an Intel Arc B570, and Fedora 43 with KDE Plasma on Wayland; the editors ran through XWayland. Each editor opened the same checkout of this repository at `87bf4c7`. VS Code used a separate profile with no added extensions. PhpStorm used a copy of an existing profile without user-installed plugins, with the default 2 GiB maximum heap and the project trusted in advance; `-Dawt.toolkit.name=XToolkit` put it on XWayland, because it otherwise runs natively on Wayland, where the script cannot see its window. The script discards the first launch and reports 10 warm launches. For each launch it sums memory across the process tree 10 seconds after the first visible window: resident memory (RSS), as in the macOS benchmark, and proportional memory (PSS), which divides each shared page among all the processes that map it.

| Editor | Startup median (min–max) | Memory median (RSS) | Memory median (PSS) |
|---|---:|---:|---:|
| **Neruvik** (AppImage, `87bf4c7`) | **129 ms** (116–143 ms) | **92 MiB** | **49 MiB** |
| **Neruvik** (release binary, `87bf4c7`) | **80 ms** (69–87 ms) | **81 MiB** | **38 MiB** |
| VS Code 1.150.0 | 346 ms (336–358 ms) | 1890 MiB | 1058 MiB |
| PhpStorm 2026.3.2 | 3686 ms (2549–4087 ms) | 3908 MiB | 3409 MiB |

## Markdown files

How long a Markdown file takes to appear as text and as a rendered preview, on the Linux desktop above, at `1d5a39b` (25 December 2026). The documents are generated: headings, paragraphs, lists, tables and Rust code, up to 500 KiB, as files over 512 KiB open for reading only, without syntax colors.

### In the window

Measured with [`scripts/bench-markdown-linux.py`](../scripts/bench-markdown-linux.py), which starts each editor in a virtual KWin session of 1920 × 1080, on a project with only the document, opens it from the file search and switches it to the preview. The time runs from the key press or the click until the content is on screen. An editor may show the text first and color it later, so both times are given. Median (min–max) of 10 launches in two rounds, each after one that is dropped. Memory is the PSS of the whole process tree with the preview shown.

VS Code and PhpStorm used new profiles without added extensions or plugins, and had 6 and 12 seconds after their window appeared to come to rest; Neruvik had 2. PhpStorm had the default 2 GiB maximum heap and was set to show the text alone at first, as the others do, and not the text beside the preview. Both also do things with a document that Neruvik does not, such as the proofreading in PhpStorm.

| Document | Editor | Text can be read | Text with its colors | Preview | Memory |
|---|---|---:|---:|---:|---:|
| 16 KiB | **Neruvik** (release binary, `1d5a39b`) | **19 ms** (17–23) | **26 ms** (20–33) | **19 ms** (18–20) | **68 MiB** |
| 16 KiB | VS Code 1.150.0 | 147 ms (133–160) | 398 ms (359–410) | 204 ms (199–226) | 1094 MiB |
| 16 KiB | PhpStorm 2026.3.2 | 508 ms (486–515) | 1533 ms (1454–2139) | 902 ms (865–947) | 3800 MiB |
| 500 KiB | **Neruvik** (release binary, `1d5a39b`) | **147 ms** (143–157) | **154 ms** (149–168) | **31 ms** (29–33) | **173 MiB** |
| 500 KiB | VS Code 1.150.0 | 175 ms (161–189) | 415 ms (400–513) | 378 ms (349–404) | 1337 MiB |
| 500 KiB | PhpStorm 2026.3.2 | 972 ms (926–1113) | 3810 ms (3180–4223) | 1576 ms (1447–1666) | 3919 MiB |

Neruvik with documents of other sizes; it takes 58 MiB before one is opened:

| Document | Text can be read | Text with its colors | Preview | Memory with the text | Memory with the preview |
|---|---:|---:|---:|---:|---:|
| 16 KiB | 19 ms (17–23) | 26 ms (20–33) | 19 ms (18–20) | 64 MiB | 68 MiB |
| 64 KiB | 31 ms (29–37) | 36 ms (33–40) | 21 ms (21–23) | 74 MiB | 80 MiB |
| 200 KiB | 68 ms (67–75) | 76 ms (69–79) | 25 ms (24–26) | 104 MiB | 110 MiB |
| 500 KiB | 147 ms (143–157) | 154 ms (149–168) | 31 ms (29–33) | 169 MiB | 173 MiB |

### Without a window

What the app computes for one frame, measured by its `timings` tests without a window or a graphics card. Median of 10 runs after one that is dropped, in milliseconds. A screen of 60 Hz shows a new frame every 16.7 ms.

| What | 16 KiB | 64 KiB | 200 KiB | 500 KiB |
|---|---:|---:|---:|---:|
| Open the text | 3.1 | 11 | 35 | 93 |
| Open the preview | 5.5 | 6.7 | 9.3 | 16 |
| Type a character | 0.27 | 0.68 | 1.9 | 5.0 |
| Type a character with the preview beside the text | 0.49 | 1.1 | 2.6 | 11 |
| Change the width of wrapped text | 2.2 | 8.8 | 29 | 82 |
| Change the width of the preview | 4.8 | 5.3 | 5.3 | 5.7 |
| Scroll the text by a page | 0.14 | 0.17 | 0.35 | 0.76 |
| Scroll the preview by a page | 0.51 | 0.53 | 0.58 | 0.68 |

The preview lays out only the blocks in view first, so a document that is a single block gains nothing from that. One list of 500 KiB takes 170 ms to open in the preview and 166 ms for each change of its width. The slowest case measured is typing in one line of 500 KiB with the preview beside it, 194 ms for each character.

To repeat the measurements on an idle computer (see [CONTRIBUTING.md](../CONTRIBUTING.md#measuring-markdown-files) for what they need):

```sh
cargo build --release --locked
python3 scripts/bench-markdown-linux.py -n 10 -s 500
python3 scripts/bench-markdown-linux.py -n 10 -s 500 -e vscode
cargo test --release --locked --bin neruvik scenario_timings -- --ignored --nocapture
```
