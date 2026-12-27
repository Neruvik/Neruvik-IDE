# Kompilacja i restart panelu REST Elasticsearch

[Read in English](rest-panel.md).

Biblioteka `neruvik-plugin-sdk` służy do definiowania widoków w tym workspace.
Działający przykład znajdziesz w `crates/elastic/src/panel.rs`. Panel
`elastic.rest` definiuje formularz żądania i zakładki wyników.

Zakładka ma stabilny identyfikator, etykietę i identyfikator źródła tekstu z IDE.

```rust
use neruvik_plugin_sdk::Panel;

let view = Panel::new("elastic.rest", 1)
    .output("raw", "Surowa odpowiedź", "body")
    .build();

assert!(view.is_valid());
```

Uruchom deweloperskie IDE z zapisanym połączeniem Elasticsearch. Otwórz
**Elastic**, przejdź do **REST**, wykonaj bezpieczne zapytanie odczytujące i
zostaw szkic w polu treści żądania. Zapisz PID i sumę SHA-256 pliku IDE oraz PID
pluginu z **Settings → Plugins**. W Windows użyj **Stop** przed wymianą pliku pluginu.

1. Dodaj zakładkę `raw` w `crates/elastic/src/panel.rs`. Jeśli sprawdzasz też
   akcję, zmień w `panel::event` przygotowanie testowego zapytania odczytującego.
2. Uruchom `cargo build --locked -p neruvik-elastic` oraz
   `sh scripts/stage-elastic-plugin.sh target/debug`.
3. Wybierz **Restart** w Plugins i wróć do REST. Wykonaj zapytanie i sprawdź nową
   zakładkę, wynik oraz zachowanie szkicu. Porównaj PID pluginu, PID IDE i sumę
   SHA-256 pliku IDE z zapisanymi wartościami.

IDE szuka pluginu w katalogu własnego pliku wykonywalnego. Jeśli uruchamiasz
je z innego miejsca niż `target/debug`, przygotuj plugin w tym miejscu.
Szczegóły komunikacji opisuje [specyfikacja protokołu](../native-plugin-protocol.md).
