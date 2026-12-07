# Współtworzenie Neruvik

Dziękujemy za pomoc w rozwijaniu Neruvik. Wkład może obejmować zgłoszenia błędów, dokumentację, projektowanie, testy i kod. Przestrzegaj [Kodeksu postępowania](CODE_OF_CONDUCT.md).

## Zanim zaczniesz

- W zgłoszeniach, pull requestach, dokumentacji, komentarzach i dyskusjach projektowych używaj języka angielskiego, aby osoby współtworzące projekt mogły uczestniczyć niezależnie od języka.
- Zanim utworzysz nowe zgłoszenie, sprawdź istniejące zgłoszenia i pull requesty. W przypadku większej zmiany najpierw otwórz zgłoszenie i omów proponowane podejście.
- Luki w zabezpieczeniach zgłaszaj prywatnie, zgodnie z instrukcjami w pliku [SECURITY.md](SECURITY.md), a nie w publicznym zgłoszeniu.

## Konfiguracja środowiska deweloperskiego

Zainstaluj stabilne wydanie Rust wraz z rustfmt i clippy, a także Git. Wymagania platformowe i opcjonalne integracje opisano w pliku [README](README.md). Sklonuj repozytorium, utwórz branch na podstawie `main` i uruchom aplikację poleceniem `cargo run --locked`.

## Zgłaszanie zmian

1. Ogranicz zakres zmiany do konkretnego problemu, opisz problem i wprowadzone działanie oraz w razie potrzeby dodaj dokumentację lub testy albo je zaktualizuj.
2. Uruchom poniższe kontrole. W pull requeście opisz, których kontroli nie udało Ci się uruchomić i dlaczego.
3. Otwórz pull request do gałęzi `main`, podlinkuj powiązane zgłoszenia i opisz sposób weryfikacji zmiany. Przy zmianach wizualnych warto dołączyć zrzuty ekranu.
4. Odpowiadaj na uwagi z przeglądu. Przed scaleniem opiekunowie projektu mogą poprosić o wprowadzenie zmian.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

CI jest obecnie uruchamiane ręcznie. Na macOS i Windows przepływ CI uruchamia również `cargo build --locked`. Niektóre testy integracyjne wymagają zewnętrznych narzędzi lub usług. Na przykład polecenie `NERUVIK_TEST_LSP=rust,php,go,typescript cargo test real_servers -- --ignored --nocapture` wymaga, aby odpowiednie serwery językowe były dostępne w `PATH`.

## Konwencje projektu

Przeczytaj plik [AGENTS.md](AGENTS.md), w którym opisano konwencje repozytorium. Nie umieszczaj danych logowania ani danych środowiska uruchomieniowego w commitach. Ustawienia projektu i wartości zmiennych środowiskowych mogą zawierać informacje poufne. Nie edytuj ręcznie kopii edytora tekstu egui w `src/text_edit/upstream/`: skrypt `sh scripts/vendor-text-edit.sh` pobiera jego wersję zgodną z `Cargo.lock` i nakłada poprawki z `scripts/text_edit.patch`; flaga `--check` weryfikuje wynik. Nowe funkcje edytora dodawaj za pośrednictwem traitu `Extension`.

Przesyłając wkład, potwierdzasz, że masz prawo udzielić licencji na ten wkład i zgadzasz się na jego rozpowszechnianie na warunkach [licencji MIT](LICENSE) projektu. Jeśli prawa do dowolnej części przysługują pracodawcy, klientowi lub innej stronie, przed przesłaniem uzyskaj zgodę. Zachowuj informacje o autorach zewnętrznych i treść informacji licencyjnych, a w pull requeście podaj pochodzenie i licencję każdego materiału strony trzeciej.

Zmieniając `Cargo.lock`, sprawdź licencje zależności i wygeneruj raport ponownie poleceniem `sh scripts/update-license-report.sh`, używając [cargo-about 0.7.1](https://github.com/EmbarkStudios/cargo-about/releases/tag/0.7.1). Sprawdź, czy nowe lub zaktualizowane pakiety wymagają dodania informacji o licencji do `licenses/additional-notices.txt`, zwłaszcza jeśli zawierają kod natywny, fonty lub inne zasoby. Przed redystrybucją starszego pliku binarnego użyj informacji licencyjnych dotyczących wersji zależności zawartych w tym wydaniu.
