# Neruvik

Natywne IDE w Rust ze stanowiskiem pracy opartym na [pierwotnej makiecie w Sites](https://kern-ide.ferdyrurka.chatgpt.site). Pierwsza platforma to macOS. Kompilację i testy dla Windows obejmuje też macierz CI.

Pytania, zgłoszenia i pomysły: [społeczność na Discordzie](https://discord.gg/TZbCuDYDuZ). Link jest też na ekranie powitalnym i w menu projektu.

## Uruchomienie

Na macOS zainstaluj Rust i Xcode Command Line Tools. Otwórz IDE poleceniem `cargo run --release` lub uruchom je od razu z katalogiem projektu przez `cargo run --release -- /ścieżka/do/projektu`.

`sh scripts/package-macos.sh` buduje lokalną aplikację `target/Neruvik.app` i podpisuje ją doraźnym certyfikatem. Z opcją `--universal` aplikacja działa na Apple Silicon i Intel. Na Windows `cargo build --release` tworzy `target\release\neruvik.exe`. Na Linuksie `sh scripts/install-linux.sh` instaluje `~/.local/bin/neruvik` razem z ikoną i skrótem w menu aplikacji.

## Wydania

Workflow **Release** uruchamia się tylko ręcznie (*Actions → Release → Run workflow*) z gałęzi `main`. Numer wersji pochodzi z pola `version` w `Cargo.toml`, więc przed wydaniem trzeba go podnieść. Workflow buduje uniwersalną aplikację macOS i `neruvik.exe` dla Windows x64. Opcja *Platforma* pozwala zbudować tylko jedną z nich. Oba pliki ZIP trafiają do wydania `v<wersja>` na GitHubie, domyślnie zapisanego jako szkic. Aplikacje nie mają podpisu Apple Developer ani podpisu kodu Windows, więc system poprosi o potwierdzenie przy pierwszym uruchomieniu. Opublikowana wersja przedpremierowa (*Oznacz jako wersję przedpremierową* bez szkicu) trafia też na kanał `#changelog-nightly` na Discordzie, jeśli w repozytorium jest sekret `DISCORD_NIGHTLY_WEBHOOK` z URL-em webhooka tego kanału.

## Edytor i nawigacja

- Otwórz katalog z menu projektu. Neruvik pamięta ostatnie projekty i odtwarza zakładki oraz aktywny plik osobno dla każdego z nich.
- Otwórz plik z drzewa lub palety Cmd/Ctrl+K albo Cmd/Ctrl+P. Paleta filtruje pliki i dostępne akcje oraz pozwala wybierać wyniki strzałkami i Enterem. Cmd/Ctrl+F wyszukuje tekst w bieżącym pliku. Zapis to Cmd/Ctrl+S. Cofanie, ponawianie, zaznaczenie i schowek działają w edytorze. Cmd/Ctrl+W zamyka kartę, Ctrl+Tab i Ctrl+Shift+Tab (albo Cmd/Ctrl+Shift+] i [) przełączają karty, a Cmd/Ctrl+1…9 wybiera kartę o numerze (9 to ostatnia).
- Cmd/Ctrl+/ zakomentowuje albo odkomentowuje bieżący wiersz lub zaznaczone wiersze znakiem właściwym dla języka (`//`, `#` albo `--`); dla plików bez komentarza wierszowego, np. HTML, Neruvik to zgłasza. Cmd/Ctrl+D powiela wiersze, Alt+↑ i Alt+↓ je przesuwają, a Cmd/Ctrl+Shift+K usuwa. Ctrl+G albo Cmd/Ctrl+L przechodzi do wiersza (`42` lub `42:7`). Cmd/Ctrl+[ i Cmd/Ctrl+] wracają i idą dalej po miejscach skoków (definicje, użycia, wyniki wyszukiwania, przejście do wiersza). F2 zmienia nazwę symbolu pod kursorem przez LSP we wszystkich plikach: niezapisane karty zmieniają się w edytorze, pozostałe pliki od razu na dysku. Zmiana nazwy, która tworzy lub przenosi pliki, nie jest obsługiwana.
- Cmd/Ctrl+Shift+F otwiera **Wyszukiwanie w projekcie**. Tryb **Kod** przeszukuje treść plików w tle, także niezapisane zmiany w otwartych kartach. Tryb **Pliki** szuka po nazwie i ścieżce. Zakres to cały projekt albo otwarte karty. Maska zawęża pliki, np. `*.php,src/*.rs`. Przełączniki `Aa`, `W` i `.*` włączają wielkość liter, całe słowa i wyrażenia regularne. Wyrażenie regularne może objąć kilka wierszy (np. `\{\s+return`), a `^` i `$` dotyczą pojedynczych wierszy. Wyników jest najwyżej 1000. Enter lub kliknięcie otwiera plik i zaznacza całe dopasowanie. Przełącznik `⇄` dodaje pole **Zamień na** i przycisk **Zamień wszystko**: pliki na dysku zmieniają się od razu, a karty z niezapisanymi zmianami tylko w edytorze. Przy wyrażeniu regularnym `$1` wstawia grupę. Akcję „Szukaj w kodzie” ma też paleta, a podwójny Shift otwiera „Szukaj wszędzie”.
- Kliknięcie nazwy klasy, funkcji lub metody wywołuje wyszukiwanie użyć przez LSP. Można je też otworzyć przez menu kontekstowe, Shift+F12, Cmd/Ctrl+klik albo podwójne kliknięcie. F12 prowadzi do definicji, a **Kod → Typ i dokumentacja** pokazuje opis symbolu.
- **Ślad** nad edytorem, pozycja „Ślad wykonania” w menu kontekstowym albo Ctrl+Alt+H otwiera drzewo wywołań funkcji lub metody pod kursorem z LSP (`callHierarchy`). Przełącznik pokazuje, kto ją wywołuje albo co ona wywołuje; węzły doczytują się przy rozwijaniu, nazwa prowadzi do definicji, a „miejsce wywołania” do wiersza z wywołaniem. Działa z serwerami, które obsługują hierarchię wywołań (rust-analyzer, gopls; pozostałe zależnie od wersji). Zakładka **Przepływ danych** pokazuje parametry, pola obiektu i zmienne lokalne funkcji z wierszami zapisu, odczytu i przekazania do wywołań, a także instrukcje `return` i wywołania. Zakładka **Przed i po zmianie** porównuje wywołania, zapisy i odczyty stanu, parametry i liczbę `return` między HEAD a bieżącą wersją albo między bieżącą wersją a propozycją agenta. Obie zakładki korzystają z własnej analizy tekstu funkcji, nie z LSP.
- Podpowiedzi pojawiają się podczas pisania. Opcja **Kod → Podpowiedzi** lub Ctrl+Spacja wywołuje je na żądanie. Strzałki wybierają podpowiedź przy kursorze, a Tab lub Enter ją wstawiają. Panel **Problemy** pokazuje diagnostykę zwracaną przez dany serwer.
- **Ustawienia** (przycisk na dole szyny albo Cmd/Ctrl+,) zmieniają motyw (Material, Ciepły grafit, Darcula; razem z kolorowaniem składni), rozmiar czcionki edytora (12–18 px), wcięcie klawiszem Tab (2, 4 lub 8 spacji; w plikach wcinanych tabulatorami Tab dalej wstawia tabulator), numery wierszy i minimapę. Zmiany działają od razu i są zapisane w katalogu konfiguracji systemu (`preferences.json` obok listy ostatnich projektów). Strona **Projekt** wybiera środowisko i konfigurację uruchamiania oraz otwiera `.neruvik/config.json`, a **Skróty** zawierają listę skrótów klawiszowych.
- **Półki** (ikona na górnym pasku, przycisk w panelu Git, paleta albo Cmd/Ctrl+Shift+S) odkładają otwarte karty razem z niezapisanymi zmianami i pozycją kursora do `.neruvik/shelves/` i zamykają je. **Przywróć** otwiera je ponownie. Gdy plik zmienił się od czasu odłożenia albo jest otwarty z innymi niezapisanymi zmianami, wersja z półki otwiera się osobno jako kopia w `.neruvik/shelves/<półka>/`, a bieżący plik zostaje nietknięty.
- Ustawienia, Konfiguracje Run, Przegląd PR/MR, Ślad, Propozycja zmiany, Commit i diff Gita (**Zmiany**) otwierają się jako karty obok plików. Wracasz do nich kliknięciem karty, a ✕ albo środkowy przycisk myszy je zamyka. Przycisk ＋ na końcu paska kart otwiera wyszukiwanie plików po nazwie.
- **Scratches → ＋** tworzy trwały plik o wybranym rozszerzeniu w `.neruvik/scratches/`. Scratchy można edytować i zapisywać jak pozostałe pliki.

Kolorowanie działa lokalnie. Podpowiedzi i nawigacja po symbolach wymagają odpowiedniego serwera w PATH. Na macOS polecenie `sh scripts/install-language-tools.sh` instaluje serwery do `~/.local/share/neruvik/tools` oraz przez Rustup. Skrypt wymaga Node.js, npm, Go i Rustup, a zainstalowany Codex CLI udostępnia także aplikacji uruchamianej z Findera.

| Język | Polecenie lub pakiet |
| --- | --- |
| Rust | `rustup component add rust-analyzer rust-src` |
| PHP | `npm install -g intelephense` |
| Go | `go install golang.org/x/tools/gopls@latest` |
| JavaScript, JSX, TypeScript, TSX | `npm install -g typescript@5.9 typescript-language-server` |
| HTML, CSS, SCSS, JSON | `npm install -g vscode-langservers-extracted` |
| Vue | `npm install -g @vue/language-server` |
| Svelte | `npm install -g svelte-language-server` |

Wyniki są zależne od możliwości danego serwera. Przykładowo użycia symboli w HTML i CSS nie muszą być dostępne. W projekcie Vue może być wymagana dodatkowa konfiguracja TypeScript. Edytor obsługuje pliki tekstowe UTF-8 do 512 KiB.

## Projekt i wtyczki

Neruvik zapisuje konfigurację projektu w `.neruvik/config.json`, stan kart w `.neruvik/session.json` i pliki scratch w `.neruvik/scratches/`. Wtyczkę można wyłączyć z panelu **Wtyczki**. Pole `language_servers` przyjmuje identyfikator języka (np. `php`) i tablicę z binarką oraz argumentami. Użycie tych poleceń wymaga włączenia ich w panelu **Wtyczki** po otwarciu projektu.

Lista **środowisk** w górnym pasku (domyślnie Local i Staging) przekazuje zmienne wybranego środowiska do zadań i poleceń terminala. Środowiska definiuje pole `environments` w `.neruvik/config.json`, np. `{"Local": {"APP_ENV": "dev"}, "Staging": {"APP_ENV": "staging"}}`. Wybór zapamiętuje sesja projektu. Wartości są zapisane jawnym tekstem, więc nie umieszczaj tam haseł ani tokenów. Lista **konfiguracji uruchamiania** obok uruchamia wybraną konfigurację przyciskiem ▶ lub skrótem Shift+F10, a wynik trafia do panelu Wynik.

Przycisk ⚙ albo pozycja „Edytuj konfiguracje…” otwiera ich edytor. Każda konfiguracja ma nazwę, program, argumenty (cudzysłowy działają jak w powłoce), katalog roboczy względem projektu, zmienne w formacie `NAZWA=wartość` i opcjonalny cel z `Makefile` uruchamiany wcześniej. Gdy ten cel się nie powiedzie, program nie startuje. Zmienne konfiguracji nadpisują zmienne środowiska.

Nowe konfiguracje można tworzyć z szablonów: PHPUnit, Symfony Console, Cargo, Pytest, npm, Go, Make. Dopóki pole `run_configurations` w `.neruvik/config.json` jest puste, lista zawiera zadania wykryte w projekcie (Cargo, Go, PHPUnit, Make, Symfony, Vercube). Pierwszy zapis w edytorze utrwala je w configu, a od tej pory lista pochodzi z pliku.

Wtyczka Symfony wykrywa Composer i `bin/console`, udostępnia listę routingu i raport kontenera DI. Wtyczka Vercube wykrywa zależność `@vercube/core`, również w `apps/api` szablonu workspace, oraz udostępnia istniejące skrypty `dev`, `build` i `test`. Górny pasek uruchamia też wykryte zadania Cargo, Go, PHPUnit i Make. Dolny panel rozdziela wynik zadania, terminal oraz Git. Cmd/Ctrl+J chowa go i przywraca z ostatnią kartą, a przycisk w nagłówku powiększa go na całą wysokość edytora. Gdy projekt ma `Makefile`, karta **Make** pokazuje jego cele z opisami (`cel: ## opis` albo komentarz `#` tuż nad celem), uruchamia każdy z nich przyciskiem ▶ i prowadzi do definicji w pliku. Terminal domyślnie uruchamia interaktywną powłokę użytkownika (`$SHELL`, na Windows PowerShell) w pseudoterminalu w katalogu projektu, ze zmiennymi wybranego środowiska. Działają w nim kolory, programy pełnoekranowe, przewijanie kółkiem i klawisze sterujące. Ctrl+C przerywa polecenie, a **Kopiuj ekran** kopiuje widoczny tekst. Gdy powłoka ma fokus, skróty Neruvika z Ctrl i Esc trafiają do niej (na macOS skróty z Cmd działają dalej). Tryb **Polecenia** przyjmuje pojedyncze polecenia (`sh -c`), a strzałki ↑↓ przywołują ostatnie z nich, zapamiętane w sesji projektu. Panel Git pokazuje status i diff, który dla otwartej karty uwzględnia niezapisane zmiany. Przyciski ↓ i ↑ przy gałęzi pokazują, o ile commitów jest ona za gałęzią zdalną i przed nią; ↓ pobiera zmiany (`git pull --ff-only`, bez commita scalającego), a ↑ je wypycha (przy pierwszym wypchnięciu ustawia `origin` jako gałąź zdalną). Logowanie musi działać bez pytania o hasło (klucz SSH albo menedżer poświadczeń). Graf historii w dolnej karcie Git filtruje gałąź, wyszukuje po opisie, autorze, hashu i etykiecie oraz doczytuje starsze commity; „Dodaj wszystko” dodaje wszystkie zmiany, a menu kontekstowe pliku pozwala po potwierdzeniu odrzucić jego zmiany (tylko pliki śledzone), a pasek stanu pokazuje bieżącą gałąź, gdy jest dostępna.

Panel **Agent** korzysta z zainstalowanego i zalogowanego Claude Code albo Codex CLI. Selektor w nagłówku panelu przełącza między trybem automatycznym (pierwszy znaleziony), Claude Code i Codex; niezainstalowane są wyszarzone z podpowiedzią instalacji, a wybór trafia do pola `agent` w `.neruvik/config.json`. Pole wiadomości ma cztery tryby: **Zapytaj** i **Zaplanuj** działają tylko do odczytu, **Zaproponuj zmianę** prosi agenta o pełną nową treść plików bez ich zapisywania, a **Wykonaj** pozwala agentowi zmieniać pliki i uruchamiać polecenia budowania i testów (`cargo`, `make`, `npm`, `go`, `composer`, `phpunit`, `pytest` oraz `git status/diff/log/show`; inne polecenia, commit i push są zablokowane). Przed **Wykonaj** Neruvik zapisuje migawkę projektu w Gicie (bez ruszania indeksu i HEAD, wymaga repozytorium i zapisanych kart). Po zakończeniu lub przerwaniu pokazuje zmienione pliki z przyciskami **Pokaż diff**, **Zachowaj** i **Cofnij wszystko**. Claude Code działa bez hooków, bo hook mógłby przepisać polecenia tak, że przestałyby pasować do dozwolonych. Ustawienia Claude z projektu (`.claude/settings.json`, `.claude/settings.local.json`, `.mcp.json`) agent wczytuje dopiero po kliknięciu **Ufaj temu projektowi** w pustej rozmowie, bo sklonowane repozytorium mogłoby nimi zezwolić na dowolne polecenia albo dodać serwery MCP. Reguły zatwierdzone jako „zawsze” Neruvik zapisuje w `trust.json` w katalogu konfiguracji systemu, nie w projekcie. Zmiana plików w `.git`, `.claude`, `.neruvik` i `.mcp.json` zawsze wymaga zgody. Neruvik pokazuje wtedy diff, a pliki zmieniają się dopiero po **Zastosuj**. Jeśli kod zmienił się od przygotowania propozycji, Neruvik jej nie zapisze i pozwala przygotować ją ponownie. Kontekst dodają przyciski **Fragment** (zaznaczenie), **Plik** (aktywny plik) i **Wynik** (koniec ostatniego uruchomienia), a każdy chip można usunąć. Podczas pracy panel pokazuje na żywo kroki agenta: czytane i zmieniane pliki oraz uruchamiane polecenia. Kolejne wiadomości w rozmowie wznawiają tę samą sesję Claude Code lub Codex, więc agent pamięta wcześniejszą pracę; przycisk ＋ zaczyna nową rozmowę. Enter wysyła wiadomość, a Shift+Enter wstawia nową linię. Jeśli agent nie jest zalogowany, panel podpowiada, jak to zrobić w terminalu (w Neruviku `/login` nie działa). Zakładka **Aktywność** pokazuje wszystkie uruchomienia agenta. Gdy na macOS Node, Claude Code lub Codex jest zainstalowany przez nvm, uruchom Neruvik z tej samej sesji terminala, by odziedziczył jej PATH.

## Agent: przegląd, naprawy, przepisy i koszty

- **Przegląd fragmentów.** Po trybie **Wykonaj** agent w tej samej sesji opisuje każdy fragment swoich zmian. Karta **Przegląd zmian** pokazuje fragmenty z tymi opisami, a każdy można osobno zostawić albo cofnąć (`git apply -R`, działa też w projekcie w podkatalogu repozytorium).
- **Strażnik.** Przed commitem, przed pushem (commity, których nie ma jeszcze na żadnej gałęzi zdalnej) i w karcie zmian agenta Neruvik sprawdza dodane wiersze:
  - sekrety: klucze AWS, GitHub, GitLab, Anthropic, OpenAI, Slack, Google i Stripe, klucze prywatne, hasła w adresach i wpisane na stałe;
  - pliki z poświadczeniami, np. `.env`, `*.pem`, `id_rsa`;
  - ryzykowne zmiany: `rm -rf` katalogu domowego lub głównego, `DROP`/`TRUNCATE`, `DELETE` bez `WHERE`, wyłączone testy, `--no-verify`, force push, `curl | sh`, `chmod 777` i wyłączona weryfikacja TLS.

  Znalezione sekrety są zamaskowane. Wiersz z komentarzem `neruvik:allow` strażnik pomija.
- **Napraw z agentem.** Ten przycisk jest:
  - przy nieudanym poleceniu w zakładce **Polecenia**;
  - w interaktywnej powłoce, gdzie agent dostaje ekran terminala;
  - w menu kontekstowym każdego problemu i jako „Napraw błędy” dla wszystkich problemów.

  Naprawa działa w trybie **Wykonaj**, więc agent może sam uruchomić build lub testy, a zmiany wracają do przeglądu i można je cofnąć.
- **Przepisy.** Pliki Markdown w `.neruvik/prompts` (nagłówek z `title` i `mode`: zapytaj, zaplanuj, zaproponuj albo wykonaj) wywołuje się w polu Agenta jako `/nazwa`.
  - Wbudowane: `/testy`, `/review`, `/commit`, `/wyjasnij`, `/uporzadkuj` i `/docs`; plik o tej samej nazwie je zastępuje.
  - W treści działają `{input}`, `{file}`, `{selection}` i `{diff}` (niezacommitowane zmiany).
  - Wpisanie `/` pokazuje listę przepisów. Wywołasz je też z menu **Przepisy** i z palety; **Nowy przepis** tworzy szablon.
- **Koszty i limit.** Neruvik zapisuje tokeny i koszt każdego uruchomienia, tak jak podaje je CLI (Codex podaje tylko tokeny), oraz sumę dnia w `.neruvik/usage.json`. Pasek stanu pokazuje dzisiejszy koszt, a zakładka **Aktywność** koszt każdego uruchomienia. Dzienny limit w ustawieniach projektu (`agent_budget` w `.neruvik/config.json`) blokuje kolejne uruchomienia, także ponowienia pętli naprawy.
- **Mapa projektu.** Mapa ma listę modułów i diagram zależności, w którym moduł stoi nad tymi, których używa. Pytanie w rodzaju „gdzie jest logowanie?” znajduje miejsca w kodzie albo trafia do agenta. Mapa pamięta commit, który opisuje, więc widać, ile commitów przybyło od tego czasu. Pusta rozmowa w projekcie bez mapy proponuje jej wygenerowanie.

## Elasticsearch

Przycisk **Elastic** otwiera kartę Elasticsearch obok plików w edytorze. Przegląd pokazuje kondycję klastra, wykorzystanie CPU, RAM i JVM węzłów oraz rozkład stanów shardów z filtrowaną tabelą. Zakładka **Indeksy** umożliwia przegląd mappingu i ustawień, tworzenie, otwieranie, zamykanie, odświeżanie i usuwanie indeksów oraz zarządzanie aliasami. Zakładka **Dokumenty** wyszukuje dokumenty tekstowo lub przez obiekt `query` w JSON DSL, pozwala przeglądać strony po 50 wyników i tworzyć, edytować oraz usuwać dokumenty. Edycja wybranego dokumentu używa numeru sekwencji do wykrycia konfliktu zmian. Zakładka **REST** wykonuje żądanie i pozwala zapisać nowe zapytanie w `.neruvik/elasticsearch/`. Karta wybiera początkowo środowisko IDE i pozwala niezależnie przełączać klastry.

Adres klastra ustaw osobno dla każdego środowiska w zakładce **Połączenie**. Połączenie obsługuje HTTP i HTTPS, brak uwierzytelnienia, login i hasło lub zakodowany klucz API Elasticsearch. Poświadczenia idą przez zwykłe HTTP tylko do `localhost`; zdalny klaster z uwierzytelnieniem wymaga HTTPS. Hasło albo klucz API zapisuje systemowy magazyn poświadczeń (macOS i Windows) razem z adresem klastra: gdy adres w konfiguracji się zmieni, Neruvik nie wyśle poświadczeń i prosi o ich ponowne wpisanie; w `.neruvik/config.json` są tylko adres, rodzaj uwierzytelnienia i opcjonalny login. Puste pole hasła przy zapisie pozostawia poprzednie poświadczenie. Własne certyfikaty CA nie są obecnie obsługiwane.

Można otworzyć zapisane lub własne pliki `.es` w edytorze projektu. Pierwszy niepusty wiersz to metoda i ścieżka, np. `GET /produkty/_mapping` albo `POST /produkty/_search`; kolejne wiersze stanowią treść żądania. Obsługiwane są metody GET, POST, PUT, DELETE i HEAD, jedno żądanie na plik. **Wykonaj** lub Cmd/Ctrl+Enter wysyła również niezapisane zmiany. Odpowiedź i kod HTTP pojawiają się w panelu **Wynik ES**. Żądania mają limit 30 sekund, odpowiedzi 2 MiB i nie podążają za przekierowaniami.

Zakres wizualnego klienta obejmuje codzienną pracę z indeksami i dokumentami. Zarządzanie snapshotami, szablonami indeksów, użytkownikami, rolami i alokacją shardów wymaga użycia REST API. Wyszukiwanie wizualne pokazuje do 10 000 wyników.

## Przegląd pull requestów i merge requestów

Panel **PR** na szynie pokazuje otwarte pull requesty repozytorium na GitHubie przez zainstalowany i zalogowany GitHub CLI (`gh auth login`), a gdy zdalne `origin` wskazuje GitLaba, merge requesty przez GitLab CLI (`glab auth login`): autora, gałąź, zbiorczy stan kontroli CI („Kontrole przeszły”, „CI: w toku”, „CI: błąd”), stan przeglądu i szkice. Kliknięcie otwiera okno przeglądu z diffem i numerami wierszy. Kliknięcie wiersza pozwala dodać do niego komentarz, a zakładka **Komentarze** pokazuje wątki z odpowiedziami (z przyciskami **Rozwiąż** i **Otwórz ponownie**) oraz komentarze rozmowy. Na dole są **Zatwierdź**, **Poproś o zmiany** i **Prześlij uwagi** z podsumowaniem przeglądu. Wszystko wysyła `gh` lub `glab` w imieniu zalogowanego konta. Na GitLabie **Zatwierdź** zatwierdza MR, a **Poproś o zmiany** dodaje uwagi jako notatkę i wycofuje twoje zatwierdzenie. Prawy przycisk na wierszu diffu otwiera plik w edytorze, uruchamia **Ślad wykonania** albo prosi agenta o propozycję zmiany. Przy wątku są przyciski **Popraw z agentem** (propozycja uwzględnia treść wątku) i **Ślad**. Działają na lokalnym kodzie, więc Neruvik ostrzega, gdy lokalnie jest wybrana inna gałąź niż ta z PR.

## Bazy danych

Panel **Bazy** na szynie przechowuje źródła danych osobno dla każdego środowiska w polu `databases` w `.neruvik/config.json`: PostgreSQL, MySQL/MariaDB (host, port, login, baza) albo SQLite (ścieżka do pliku względna względem projektu). Neruvik wykonuje zapytania przez `psql`, `mysql` lub `sqlite3` z PATH, więc nie potrzebuje własnych sterowników. Hasło zapisuje systemowy magazyn poświadczeń (macOS, Windows, Secret Service na Linuksie); zamiast niego można użyć `~/.pgpass` lub `~/.my.cnf`. Kliknięcie źródła pokazuje tabele i wersję serwera, a kliknięcie tabeli wyświetla jej pierwsze 100 wierszy. W pliku `.sql` pasek nad edytorem wybiera źródło, a **Wykonaj** lub Cmd/Ctrl+Enter wysyła zaznaczenie albo instrukcję, w której stoi kursor. Wynik trafia jako tabela do karty **Wynik SQL** (najwyżej 1000 wierszy na ekranie). Zapytanie ma limit 60 sekund.

## Klient HTTP

Panel **HTTP** na szynie zbiera żądania ze wszystkich plików `.http` w projekcie i w `.neruvik/http/`, a **Nowy plik żądań** tworzy przykład. Format jest zgodny z plikami JetBrains i VS Code REST Client: żądania oddziela wiersz `###` (z opcjonalną nazwą), pierwszy wiersz to metoda i adres (`GET https://…`, sam adres oznacza GET), potem nagłówki, pusta linia i treść. `{{nazwa}}` podstawia zmienną z definicji `@nazwa = wartość` w pliku albo, z pierwszeństwem, ze zmiennych wybranego środowiska. **Wyślij** nad edytorem lub Cmd/Ctrl+Enter wysyła żądanie, w którym stoi kursor. Status, czas, nagłówki i sformatowany JSON trafiają do karty **Wynik HTTP**. Żądania mają limit 30 sekund, odpowiedzi 2 MiB i nie podążają za przekierowaniami.

## Weryfikacja

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
NERUVIK_TEST_LSP=rust,php,go,typescript cargo test real_servers -- --ignored --nocapture
```

Ostatni test wymaga umieszczenia czterech serwerów językowych w PATH.
