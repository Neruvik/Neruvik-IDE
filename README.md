# Kern IDE

Wczesna wersja natywnego edytora w Rust. Pierwszą platformą jest macOS; Windows nie został jeszcze zweryfikowany.

## Uruchomienie

Zainstaluj Rust oraz narzędzia Xcode Command Line Tools, a następnie uruchom `cargo run --release`.

Można otworzyć katalog projektu, filtrować listę plików, edytować i zapisywać pliki tekstowe, tworzyć scratchy w `.kern/scratches` oraz wracać do ostatnich projektów. Podświetlanie składni korzysta z wbudowanych definicji Syntect, więc dostępność języka zależy od tych definicji. Skrót zapisu to Cmd+S na macOS i Ctrl+S na Windows.

Niezapisany plik trzeba zapisać przed otwarciem kolejnego, zmianą projektu lub zamknięciem okna. Przechowywane są ścieżki ostatnich projektów w systemowym katalogu konfiguracji użytkownika.

## Stan projektu

To nie jest jeszcze kompletne IDE. Nie zaimplementowano LSP, podpowiedzi semantycznych, wyszukiwania użyć symboli, systemu pluginów ani integracji AI. Wykaz plików jest obecnie ładowany w wątku interfejsu i może spowolnić duże projekty. Nie testowano jeszcze aplikacji na Windows.
