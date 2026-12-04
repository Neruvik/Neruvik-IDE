const STRINGS = {
  "en": {
    "os.mac": "macOS",
    "os.win": "Windows",
    "os.linux": "Linux",
    "ui.ready": "ready",
    "code.comment": "// the agent edits files, Neruvik runs the tests",
    "code.status": "\"green after {attempt} attempts\"",
    "hero.ask": "Run and fix",
    "hero.running": "cargo test…",
    "hero.fail": "✗ <code>attempts_limit</code>: ran 4 attempts, expected 3",
    "hero.failStatus": "1 test failed",
    "hero.explain": "The loop starts at 0, so it makes one attempt too many. Changing the range to <code>1..=MAX_ATTEMPTS</code>.",
    "hero.retry": "cargo test (attempt 2/3)…",
    "hero.ok": "✓ 24 tests passed. Green after 2 attempts.",
    "hero.okStatus": "✓ 24 tests",
    "pal": [
      {
        "q": "runs",
        "items": [
          [
            "runs.rs",
            "src/"
          ],
          [
            "Run configuration",
            "⇧F10"
          ],
          [
            "Edit configurations…",
            "action"
          ]
        ]
      },
      {
        "q": ">git",
        "items": [
          [
            "Git: history graph",
            "action"
          ],
          [
            "Git: status",
            "action"
          ],
          [
            "Git: diff current file",
            "action"
          ]
        ]
      },
      {
        "q": "where session saved",
        "items": [
          [
            "workspace.rs · save_session",
            "meaning"
          ],
          [
            "welcome.rs · save_recent",
            "meaning"
          ],
          [
            "Search in code",
            "⌘⇧F"
          ]
        ]
      }
    ],
    "term.edit": "● Claude Code: editing src/runs.rs",
    "term.retry": "$ cargo test  (attempt 2/3)",
    "term.ok": "✓ Green after 2 attempts"
  },
  "pl": {
    "os.mac": "macOS",
    "os.win": "Windows",
    "os.linux": "Linuksa",
    "ui.ready": "gotowe",
    "code.comment": "// agent edytuje pliki, testy uruchamia Neruvik",
    "code.status": "\"zielono po {attempt} próbach\"",
    "hero.ask": "Uruchom i napraw",
    "hero.running": "cargo test…",
    "hero.fail": "✗ <code>attempts_limit</code>: wykonano 4 próby, oczekiwano 3",
    "hero.failStatus": "1 test nie przeszedł",
    "hero.explain": "Pętla zaczyna od 0, więc robi o jedną próbę za dużo. Zmieniam zakres na <code>1..=MAX_ATTEMPTS</code>.",
    "hero.retry": "cargo test (próba 2/3)…",
    "hero.ok": "✓ 24 testy zaliczone. Zielono po 2 próbach.",
    "hero.okStatus": "✓ 24 testy",
    "pal": [
      {
        "q": "runs",
        "items": [
          [
            "runs.rs",
            "src/"
          ],
          [
            "Uruchom konfigurację",
            "⇧F10"
          ],
          [
            "Edytuj konfiguracje…",
            "akcja"
          ]
        ]
      },
      {
        "q": ">git",
        "items": [
          [
            "Git: graf historii",
            "akcja"
          ],
          [
            "Git: status",
            "akcja"
          ],
          [
            "Git: diff bieżącego pliku",
            "akcja"
          ]
        ]
      },
      {
        "q": "gdzie zapis sesji",
        "items": [
          [
            "workspace.rs · save_session",
            "znaczenie"
          ],
          [
            "welcome.rs · save_recent",
            "znaczenie"
          ],
          [
            "Szukaj w kodzie",
            "⌘⇧F"
          ]
        ]
      }
    ],
    "term.edit": "● Claude Code: edytuje src/runs.rs",
    "term.retry": "$ cargo test  (próba 2/3)",
    "term.ok": "✓ Zielono po 2 próbach"
  }
};

const LANG = document.documentElement.lang in STRINGS ? document.documentElement.lang : "en";
const t = (key) => STRINGS[LANG][key] ?? STRINGS.en[key];

if (location.protocol === "file:") {
  document.querySelectorAll("a[href]").forEach((link) => {
    const href = link.getAttribute("href");
    if (!/^[a-z]+:/i.test(href) && !href.startsWith("#") && (href.endsWith("/") || href === "." || href === "..")) {
      link.setAttribute("href", `${href.replace(/\/?$/, "/")}index.html`);
    }
  });
}
