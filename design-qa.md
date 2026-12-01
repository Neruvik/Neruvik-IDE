# Porównanie z makietą Sites

Wynik dla zakresu edytora: **sprawdzone na macOS**.

Porównałem zrzut makiety Sites i zrzut rzeczywistego okna Kern w rozmiarze 1440 × 900. Do okna załadowałem lokalny projekt i plik PHP oraz uruchomiłem polecenie w terminalu. Górna wyszukiwarka, pasek narzędzi, drzewo, edytor, minimapa, prawy panel agenta i dolny panel korzystają z układu motywu Material. Logo i ikony pochodzą z makiety Kern.

Treść paneli pochodzi z otwartego projektu i rzeczywistych procesów. Makieta otwiera przykładową historię rozmowy i kilka dodatkowych kart. Kern odtwarza stan danego projektu i pokazuje przebieg rozmowy dopiero po wysłaniu zapytania. Natywne kontrolki, krój pisma i część odstępów różnią się od przeglądarkowej makiety.

Sprawdzenie funkcji obejmuje testy zapisu i odtworzenia sesji, komunikację z rzeczywistymi serwerami LSP i uruchomienie zadań na projektach Symfony i Vercube. Zrzut potwierdza wyrenderowany układ macOS. Wersja Windows podlega osobnym kontrolom w CI.
