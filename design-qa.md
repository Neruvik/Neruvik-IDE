# Porównanie z makietą Sites v4

Sprawdzone w oknie macOS przy 1440 × 900. Do porównania użyto tego samego motywu Material i zestawu paneli. Zrzuty okna obejmują otwarty plik PHP oraz paletę z wynikami wyszukiwania.

Neruvik odtwarza układ makiety z paskiem o wysokości około 53 px, szyną narzędzi o szerokości 77 px, prawym panelem Agenta o szerokości około 337 px, zakładkami 42 px i edytorem z wierszem 22 px. Zastosowano ikonografię Neruvik, stany zaznaczenia oraz natywne fonty. Pierwsza wersja obejmuje wiersze poleceń, rzeczywiste karty i widoki opisane w README. Widoki demonstracyjne PR/MR i klientów danych wykraczają poza ten zakres.

Do zrzutu okno wczytało pliki z dysku, uruchomiło `php -l` i otrzymało odpowiedź Codex. Paleta wyświetliła pliki znalezione w otwartym katalogu. Testy integracyjne użyły rzeczywistych serwerów językowych i projektów Symfony oraz Vercube. Zrzuty i dane testowe pozostają poza paczką aplikacji.
