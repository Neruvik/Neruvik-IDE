const STRINGS = {
  en: {
    "meta.title": "Kern IDE – a native IDE, from the first line to green tests",
    "meta.desc": "Kern is a native IDE written in Rust. A fast editor, LSP, Git, run configurations and an AI agent that fixes failing tests.",
    "os.mac": "macOS",
    "os.win": "Windows",
    "os.linux": "Linux",
    "ui.ready": "ready",
    "code.comment": "// the agent edits files, Kern runs the tests",
    "code.status": '"green after {attempt} attempts"',
    "hero.ask": "Run and fix",
    "hero.running": "cargo test…",
    "hero.fail": "✗ <code>attempts_limit</code>: ran 4 attempts, expected 3",
    "hero.failStatus": "1 test failed",
    "hero.explain": "The loop starts at 0, so it makes one attempt too many. Changing the range to <code>1..=MAX_ATTEMPTS</code>.",
    "hero.retry": "cargo test (attempt 2/3)…",
    "hero.ok": "✓ 24 tests passed. Green after 2 attempts.",
    "hero.okStatus": "✓ 24 tests",
    "pal": [
      { q: "runs", items: [["runs.rs", "src/"], ["Run configuration", "⇧F10"], ["Edit configurations…", "action"]] },
      { q: ">git", items: [["Git: history graph", "action"], ["Git: status", "action"], ["Git: diff current file", "action"]] },
      { q: "where session saved", items: [["workspace.rs · save_session", "meaning"], ["welcome.rs · save_recent", "meaning"], ["Search in code", "⌘⇧F"]] },
    ],
    "term.edit": "● Claude Code: editing src/runs.rs",
    "term.retry": "$ cargo test  (attempt 2/3)",
    "term.ok": "✓ Green after 2 attempts",
  },
  pl: {
    "meta.title": "Kern IDE – natywne IDE od pierwszej linii do zielonych testów",
    "meta.desc": "Kern to natywne IDE napisane w Rust. Szybki edytor, LSP, Git, konfiguracje uruchamiania i agent AI, który sam naprawia testy.",
    "os.mac": "macOS",
    "os.win": "Windows",
    "os.linux": "Linuksa",
    "ui.ready": "gotowe",
    "ui.project": "PROJEKT",
    "code.comment": "// agent edytuje pliki, testy uruchamia Kern",
    "code.status": '"zielono po {attempt} próbach"',
    "hero.ask": "Uruchom i napraw",
    "hero.running": "cargo test…",
    "hero.fail": "✗ <code>attempts_limit</code>: wykonano 4 próby, oczekiwano 3",
    "hero.failStatus": "1 test nie przeszedł",
    "hero.explain": "Pętla zaczyna od 0, więc robi o jedną próbę za dużo. Zmieniam zakres na <code>1..=MAX_ATTEMPTS</code>.",
    "hero.retry": "cargo test (próba 2/3)…",
    "hero.ok": "✓ 24 testy zaliczone. Zielono po 2 próbach.",
    "hero.okStatus": "✓ 24 testy",
    "pal": [
      { q: "runs", items: [["runs.rs", "src/"], ["Uruchom konfigurację", "⇧F10"], ["Edytuj konfiguracje…", "akcja"]] },
      { q: ">git", items: [["Git: graf historii", "akcja"], ["Git: status", "akcja"], ["Git: diff bieżącego pliku", "akcja"]] },
      { q: "gdzie zapis sesji", items: [["workspace.rs · save_session", "znaczenie"], ["welcome.rs · save_recent", "znaczenie"], ["Szukaj w kodzie", "⌘⇧F"]] },
    ],
    "term.edit": "● Claude Code: edytuje src/runs.rs",
    "term.retry": "$ cargo test  (próba 2/3)",
    "term.ok": "✓ Zielono po 2 próbach",

    "nav.features": "Funkcje",
    "nav.languages": "Języki",
    "nav.config": "Konfiguracja",
    "nav.download": "Pobierz",
    "hero.version": "Wersja 0.1",
    "hero.tagline": "Natywne IDE.<br>Od pierwszej linii do zielonych testów.",
    "hero.lead": "Edytor, serwery językowe, Git i agent AI w jednym oknie napisanym w Rust. Piszesz sam albo zlecasz agentowi, a testy i tak uruchamia Kern.",
    "hero.download": "Pobierz dla <span data-os>Twojego systemu</span>",
    "hero.see": "Zobacz funkcje →",
    "strip.native": "natywne okno, GPU",
    "strip.lsp": "języków przez LSP",
    "strip.electron": "Electrona i Chromium",
    "strip.os": "systemy: macOS, Windows, Linux",
    "feat.kicker": "Funkcje",
    "feat.title": 'Wszystko, czego potrzebujesz.<br><span class="muted">Nic, co spowalnia.</span>',
    "pal.h": "Paleta poleceń",
    "pal.p": "<kbd>⌘K</kbd> otwiera pliki i akcje w jednym miejscu. Podwójny <kbd>Shift</kbd> szuka wszędzie. Strzałki i Enter, bez myszy.",
    "search.h": "Wyszukiwanie w projekcie",
    "search.p": "Treść plików przeszukiwana w tle, łącznie z niezapisanymi zmianami w kartach. Maski, całe słowa, regex.",
    "lsp.h": "Nawigacja po symbolach",
    "lsp.p": "Definicja pod <kbd>F12</kbd>, użycia pod <kbd>⇧F12</kbd> lub <kbd>⌘</kbd>+klik. Podpowiedzi w trakcie pisania, diagnostyka w panelu Problemy.",
    "lsp.usages": "Użycia <b>run</b> · 4",
    "run.h": "Uruchamianie i środowiska",
    "run.p": "Konfiguracje z szablonów: Cargo, PHPUnit, Pytest, npm, Go, Make, Symfony. Zmienne środowiska Local / Staging jednym kliknięciem. <kbd>⇧F10</kbd> i gotowe.",
    "term.h": "Terminal w kontekście",
    "term.p": "Dolny panel trzyma obok siebie wynik zadania, terminal i Git. Polecenia działają w katalogu projektu ze zmiennymi wybranego środowiska.",
    "git.h": "Git z grafem historii",
    "git.p": "Boczny panel ze stanem i diffem, a na dole graf wszystkich gałęzi z kolorowymi torami, tagami i autorami. Kliknięcie commita otwiera jego patch.",
    "es.h": "Klient Elasticsearch",
    "es.p": "Pliki <code>.es</code> z żądaniem i treścią. <kbd>⌘↵</kbd> wysyła, odpowiedź trafia do panelu. Hasła i klucze API w systemowym pęku kluczy.",
    "es.pre": '<span class="kw">POST</span> /produkty/_search\n{ <span class="str">"query"</span>: { <span class="str">"match"</span>: { <span class="str">"name"</span>: <span class="str">"kern"</span> } } }\n<span class="ok">← 200 OK · 12 ms · 3 trafienia</span>',
    "plug.h": "Scratche i wtyczki",
    "plug.p": "Trwałe brudnopisy w <code>.kern/scratches</code>. Wtyczki wykrywają Symfony (routing, kontener DI) i Vercube. Własne serwery językowe w <code>config.json</code>.",
    "recent.h": "Pamięta, gdzie skończyłeś",
    "recent.p": "Ekran startowy z ostatnimi projektami. Zakładki i aktywny plik odtwarzane osobno dla każdego projektu. Konfiguracja leży w repo, w <code>.kern/</code>.",
    "ai.kicker": "Agent AI",
    "ai.title": 'Uruchom. Napraw. <span class="grad">Powtórz.</span>',
    "ai.lead": "Kern pracuje z Claude Code albo Codex, w zależności od tego, który masz zainstalowany. Agent edytuje pliki, ale nie dostaje powłoki. Testy uruchamia sam Kern, więc wiesz, że zielone naprawdę jest zielone.",
    "s1.h": "Uruchom",
    "s1.p": "Kern odpala wybraną konfigurację, np. <code>cargo test</code>.",
    "s2.h": "Błąd",
    "s2.p": "Wynik i diagnostyka trafiają do agenta razem z kontekstem projektu.",
    "s3.h": "Poprawka",
    "s3.p": "Agent zmienia tylko pliki. Bez dostępu do powłoki.",
    "s4.h": "Weryfikacja",
    "s4.p": "Kern uruchamia testy jeszcze raz. Do trzech prób.",
    "specs.h": "Specyfikacje i zadania",
    "specs.p": "Opisz zmianę w <code>.kern/specs/*.md</code>. Agent rozpisze listę zadań, wykona je po kolei, a Kern zweryfikuje każde i odhaczy.",
    "t1": "Dodać endpoint <code>/health</code>",
    "t2": "Test integracyjny dla <code>/health</code>",
    "t3": "Opis w README",
    "mean.h": "Szukanie po znaczeniu",
    "mean.p": "Zapytaj paletę „gdzie zapisujemy sesję?” zamiast zgadywać nazwę funkcji. Kern buduje mapę projektu w <code>.kern/map.json</code>.",
    "mean.q": "gdzie zapisujemy sesję?",
    "explain.h": "Wyjaśnij",
    "explain.p": "Zaznacz fragment albo cały plik i poproś o wyjaśnienie. Rozmowa w panelu Agent działa w trybie tylko do odczytu.",
    "explain.a": "Wybiera silnik agenta: najpierw ustawienie z <code>config.json</code>, potem pierwszy zainstalowany program.",
    "lang.kicker": "Języki",
    "lang.title": "Twoje języki, prawdziwe serwery.",
    "lang.lead": "Kolorowanie składni działa od razu. Podpowiedzi, definicje i użycia dostarczają te same serwery LSP, z których korzystają inne edytory.",
    "cfg.kicker": "Konfiguracja",
    "cfg.title": "Konfiguracja mieszka w repo.",
    "cfg.lead": "Środowiska, konfiguracje uruchamiania, serwery językowe i wybrany agent są w jednym pliku JSON. Zakommituj go, a każdy w projekcie dostanie te same ustawienia.",
    "cfg.config": "środowiska, konfiguracje uruchamiania, serwery językowe, wtyczki i agent",
    "cfg.specs": "specyfikacje i listy zadań dla agenta",
    "cfg.scratches": "trwałe brudnopisy",
    "cfg.session": "Twoje otwarte karty i wybrane środowisko",
    "cfg.secrets": "Hasła i klucze API do Elasticsearch trafiają do systemowego pęku kluczy, nigdy do repo.",
    "faq.title": "Pytania i odpowiedzi.",
    "faq.q1": "Czy do korzystania z Kerna potrzebuję subskrypcji AI?",
    "faq.a1": "Nie. Edytor, serwery językowe, Git, wyszukiwanie i konfiguracje uruchamiania działają bez agenta. Funkcje AI korzystają z narzędzia Claude Code albo Codex w wierszu poleceń, jeśli masz je zainstalowane i zalogowane.",
    "faq.q2": "Dokąd trafia mój kod?",
    "faq.a2": "Kern działa na Twoim komputerze i nie wysyła projektu. Funkcje agenta uruchamiają lokalnie Claude Code albo Codex, a to narzędzie łączy się ze swoim dostawcą tak samo jak w terminalu. Żądania Elasticsearch trafiają tylko do klastrów, które sam skonfigurujesz.",
    "faq.q3": "Jakie systemy są obsługiwane?",
    "faq.a3": "Są paczki dla macOS (Apple Silicon i Intel) oraz Windows x64. Na Linuksie skrypt instalacyjny buduje Kern ze źródeł i dodaje go do menu aplikacji.",
    "faq.q4": "Dlaczego system ostrzega przy pierwszym uruchomieniu?",
    "faq.a4": "Kern nie ma jeszcze podpisu Apple Developer ani certyfikatu podpisywania kodu Windows, więc system prosi o potwierdzenie przy pierwszym otwarciu.",
    "faq.q5": "Jakie języki obsługuje Kern?",
    "faq.a5": "Kolorowanie składni działa od razu dla większości popularnych języków. Podpowiedzi, przejście do definicji i wyszukiwanie użyć działają z Rust, PHP, Go, JavaScript, TypeScript, HTML, CSS, JSON, Vue i Svelte, a inne serwery językowe dodasz w <code>.kern/config.json</code>.",
    "keys.kicker": "Klawiatura",
    "keys.title": "Ręce zostają na klawiaturze.",
    "k1": "Paleta poleceń",
    "k2": "Szukaj wszędzie",
    "k3": "Szukaj w projekcie",
    "k4": "Przejdź do definicji",
    "k5": "Znajdź użycia",
    "k6": "Podpowiedzi",
    "k7": "Uruchom konfigurację",
    "k8": "Wyślij żądanie ES",
    "keys.note": "Na Windows i Linuksie zamiast <kbd>⌘</kbd> używasz <kbd>Ctrl</kbd>.",
    "dl.title": "Gotowy, żeby spróbować?",
    "dl.lead": "Paczki dla macOS (Apple Silicon i Intel) oraz Windows x64 są w wydaniach na GitHubie. Na Linuksie budujesz ze źródeł.",
    "dl.mac": "Pobierz Kern.app (ZIP)",
    "dl.win": "Pobierz kern.exe (ZIP)",
    "dl.src": "# albo ze źródeł",
    "dl.note": "Aplikacje nie są jeszcze podpisane, więc system poprosi o potwierdzenie przy pierwszym uruchomieniu.",
    "footer": "Natywne IDE w Rust.",
  },
};

const LANG = (() => {
  const fromUrl = new URLSearchParams(location.search).get("lang");
  if (fromUrl in STRINGS) {
    localStorage.setItem("kern-lang", fromUrl);
    return fromUrl;
  }
  const saved = localStorage.getItem("kern-lang");
  return saved in STRINGS ? saved : "en";
})();

const t = (key) => STRINGS[LANG][key] ?? STRINGS.en[key];

document.documentElement.lang = LANG;
if (LANG !== "en") {
  const dict = STRINGS[LANG];
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    const text = dict[el.dataset.i18n];
    if (text !== undefined) el.innerHTML = text;
  });
  document.title = t("meta.title");
  document.querySelector('meta[name="description"]').content = t("meta.desc");
}

document.querySelectorAll("[data-lang]").forEach((button) => {
  button.classList.toggle("on", button.dataset.lang === LANG);
  button.setAttribute("aria-pressed", String(button.dataset.lang === LANG));
  button.addEventListener("click", () => {
    if (button.dataset.lang === LANG) return;
    localStorage.setItem("kern-lang", button.dataset.lang);
    const url = new URL(location.href);
    url.searchParams.delete("lang");
    location.replace(url);
  });
});
