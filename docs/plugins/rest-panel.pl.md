# Kompilacja i restart panelu REST Elasticsearch

[Repozytorium wtyczki Elasticsearch](https://github.com/Neruvik/elasticsearch-plugin)

[Read in English](rest-panel.md).

Biblioteka `neruvik-plugin-sdk` służy do definiowania widoków w tym workspace.
Działający przykład znajdziesz w `src/panel.rs`. Panel
`elastic.rest` definiuje formularz żądania i zakładki wyników.

Zakładka ma stabilny identyfikator, etykietę i identyfikator źródła tekstu z IDE.

```rust
use neruvik_plugin_sdk::Panel;

let view = Panel::new("elastic.rest", 1)
    .output("raw", "Surowa odpowiedź", "body")
    .build();

assert!(view.is_valid());
```

W repozytorium wtyczki zmień widok lub akcję w `src/panel.rs` i wykonaj
`cargo build --locked`. Utwórz lokalny katalog poleceniem
`python3 scripts/package-marketplace.py target/debug/neruvik-elastic target/local-catalog`.
Zainstaluj wtyczkę przez Marketplace, otwórz projekt z połączeniem Elasticsearch
i wybierz **Data → Open Elasticsearch → REST**. Wykonaj zapytanie odczytujące
i sprawdź nową zakładkę lub akcję. Przyciski **Stop** i **Start** w ustawieniach
wtyczki ponownie zamontują widok.

Szczegóły komunikacji opisuje [specyfikacja protokołu](../native-plugin-protocol.md).
