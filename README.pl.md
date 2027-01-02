<div align="center">

<a href="assets/icon/sondasql-512.png"><img src="assets/icon/sondasql-512.png" alt="Logo SondaSQL" width="128"></a>

# SondaSQL

**Lekki, szybki klient baz danych MariaDB, MySQL, PostgreSQL, SQL Server i SQLite.**

[English](README.md) | Polski

[![CI](https://github.com/Pascold/SondaSQL/actions/workflows/ci.yml/badge.svg)](https://github.com/Pascold/SondaSQL/actions/workflows/ci.yml)
[![Najnowsze wydanie](https://img.shields.io/github/v/release/Pascold/SondaSQL?sort=semver)](https://github.com/Pascold/SondaSQL/releases/latest)
[![Pobrania](https://img.shields.io/github/downloads/Pascold/SondaSQL/total)](https://github.com/Pascold/SondaSQL/releases)
[![Licencja: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#licencja)
[![Rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-orange?logo=rust)](https://www.rust-lang.org)
[![Platformy](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)](#instalacja)
[![PR mile widziane](https://img.shields.io/badge/PRs-welcome-brightgreen)](CONTRIBUTING.md)

<a href="docs/screenshot.png"><img src="docs/screenshot.png" alt="Główne okno SondaSQL" width="820"></a>

</div>

SondaSQL to mała, jednoplikowa aplikacja desktopowa do przeglądania baz
danych i wykonywania zapytań, w duchu HeidiSQL. Startuje szybko, nie
zawiesza się, gdy trwa zapytanie, i nie potrzebuje instalatora: jej okno
korzysta z web view, który system już ma. Łączysz się, wybierasz tabelę i
oglądasz jej dane albo piszesz SQL i go uruchamiasz.

## Funkcje

- **Menedżer sesji**: zapisuj połączenia z hostem, portem, użytkownikiem,
  domyślną bazą i TLS (ze sprawdzaniem certyfikatu albo bez). Dodawaj,
  edytuj, duplikuj i usuwaj je. Hasła trafiają do systemowego magazynu haseł
  (Menedżer poświadczeń Windows, pęk kluczy macOS, Secret Service na
  Linuksie), nigdy do pliku. **Testuj połączenie** sprawdza sesję przed
  zapisaniem. Sesje można układać w foldery, np. Produkcja i Testy,
  ustawiać w swojej kolejności przeciąganiem i wyszukiwać polem nad listą.
  Jak w HeidiSQL sesja może pytać o login przy każdym połączeniu, pokazywać
  tylko wybrane bazy, używać własnych certyfikatów (CA, certyfikat i klucz
  klienta), uruchamiać skrypt startowy, ograniczać czas poleceń, podtrzymywać
  bezczynne połączenie, zapisywać polecenia do pliku i liczyć połączenia.
- **Import z HeidiSQL**: sesje HeidiSQL (z rejestru albo z pliku
  `portable_settings.txt` wersji przenośnej) przychodzą z folderami, TLS
  i tunelem SSH; na życzenie także hasła, do systemowego magazynu haseł.
- **Tunel SSH**: sesja może łączyć się z bazą przez serwer SSH, logując
  się hasłem, kluczem prywatnym (z hasłem klucza albo bez) albo agentem
  SSH (ssh-agent, agent OpenSSH w Windows, Pageant). Pierwsze połączenie
  pokazuje odcisk klucza serwera do zatwierdzenia; serwer, który później
  pokaże inny klucz, zostanie odrzucony.
- **PostgreSQL, Microsoft SQL Server i SQLite** obok MariaDB i MySQL.
  PostgreSQL i SQL Server pokazują bazy serwera razem z ich schematami, w
  jednej sesji; SQLite otwiera plik bazy albo tworzy nowy. Menu pokazują
  tylko to, co dana baza ma (SQLite nie ma menedżera użytkowników,
  PostgreSQL i SQL Server zdarzeń), a edytor koloruje, dzieli i formatuje
  SQL każdej bazy, np. treści `$$` funkcji PostgreSQL i batche między
  liniami `GO` w SQL Serverze.
- **Drzewo obiektów**: serwer, bazy (w PostgreSQL i SQL Serverze także schematy), tabele,
  widoki, procedury, funkcje, wyzwalacze i zdarzenia, a w PostgreSQL
  także sekwencje, typy i rozszerzenia, wczytywane przy otwarciu węzła.
  Funkcje PostgreSQL pokazują typy swoich argumentów, więc każde
  przeciążenie jest osobnym węzłem.
  **F5** odświeża zaznaczony węzeł. Można mieć otwartych kilka połączeń
  naraz, każde z ikoną swojego typu bazy. Po połączeniu widać serwer i jego
  wersję (MariaDB, MySQL, PostgreSQL, SQL Server albo SQLite). Kliknięcie pokazuje węzeł w karcie
  podglądu, którą zastąpi następne kliknięcie; dwuklik ją zostawia.
- **Karta Dane**: przeglądaj tabelę albo widok strona po stronie (domyślnie
  1000 wierszy, do zmiany w ustawieniach) w kolejności klucza głównego,
  sortuj kliknięciem nagłówka
  kolumny, filtruj warunkiem `WHERE` i kopiuj komórki albo wiersze. `NULL`
  jest szarą kursywą, więc nigdy nie wygląda jak tekst „NULL”. Skopiowane
  wiersze są rozdzielone tabulatorami i wklejają się do arkuszy.
- **Karty Zapytanie** (Ctrl+T albo **+** za kartami otwiera kolejną): edytor SQL z podświetlaniem
  składni i numerami linii. Uruchom wszystko, zaznaczenie albo zapytanie pod
  kursorem; zapytania działają w bazie wybranej w karcie (na start tej
  zaznaczonej w drzewie). Każdy wynik otwiera się we własnej karcie, z
  liczbą wierszy i czasem; `DELIMITER` działa jak w kliencie `mysql`. Błędy
  wskazują linię i zaznaczają ją w edytorze. Trwające zapytanie można
  anulować. O `UPDATE` albo `DELETE` bez `WHERE` SondaSQL najpierw pyta
  (można to wyłączyć w ustawieniach).
- **Pliki SQL**: otwórz skrypt w karcie zapytania (Ctrl+Shift+O) i zapisz
  go (Ctrl+S, Ctrl+Shift+S do innego pliku); karta pokazuje nazwę pliku i
  kropkę, dopóki są niezapisane zmiany. Końce linii i znacznik BOM zostają
  takie, jakie plik miał. Plik > Ostatnie pliki SQL otwiera ostatnie
  ponownie, a pliki SQL upuszczone na okno otwierają się w kartach zapytań.
- **Karty zapytań są zapamiętywane**: ich tekst, plik i baza otwierają się
  ponownie przy następnym połączeniu sesji, także po wyjściu z
  niezapisanymi zmianami.
  Z opcją **Otwieraj karty ponownie** w ustawieniach (domyślnie wyłączoną)
  sesja otwiera też pozostałe karty (dane, struktura, informacje o serwerze
  i bazie, procesy i inne) w tej samej kolejności, z tą samą kartą aktywną.
- **Projektant tabel** (karta Struktura tabeli albo **Nowa tabela…** na
  bazie): edytuj na miejscu kolumny (typ, długość, bez znaku, NULL, auto
  increment, wartość domyślna, porównywanie, komentarz, kolejność),
  indeksy, klucze obce oraz silnik, porównywanie i komentarz tabeli. Zapis
  najpierw pokazuje polecenia `ALTER TABLE` albo `CREATE TABLE` i zmienia
  tylko to, co się zmieniło.
- **Edytory widoków, procedur, funkcji, wyzwalaczy i zdarzeń** (ich karta Struktura
  albo **Nowy** na bazie): części polecenia `CREATE` w polach (właściciel,
  uprawnienia SQL, algorytm i opcja sprawdzania, parametry, typ wyniku,
  moment, zdarzenie i tabela wyzwalacza, harmonogram i stan zdarzenia) i
  treść w edytorze SQL. Zapis
  najpierw pokazuje polecenia; jeśli serwer musi usunąć obiekt i utworzyć
  go od nowa, a to się nie uda, wraca stara wersja.
- **Edycja danych**: edytuj komórki, ustawiaj je na `NULL` albo `DEFAULT`,
  dodawaj i usuwaj wiersze. SondaSQL generuje polecenia `UPDATE`, `INSERT`
  i `DELETE` po kluczu głównym, pokazuje je przed zapisem i wykonuje w
  jednej transakcji. Komórki, którą ktoś inny zmienił po wczytaniu, zapis
  nie nadpisze, a takiego wiersza nie usunie: nic się nie zapisuje, a komunikat pokazuje jej obecną
  wartość. Wartości binarne wpisuje się szesnastkowo (`0x0AFF`).
  Tabele bez klucza głównego i widoki są tylko do odczytu.
  Zamknięcie karty albo SondaSQL z niezapisanymi zmianami najpierw pyta.
  Wynik zapytania, który pokazuje wiersze jednej tabeli z jej kluczem
  głównym (np. `SELECT * FROM orders WHERE total > 100`), edytuje się tak
  samo; wyniki złączeń, wyrażeń albo grupowania są tylko do odczytu.
- **Szukanie w wierszach** (Ctrl+F w siatce): komórki z tekstem są
  zaznaczone, a **Enter** albo **F3** przechodzi do następnej.
- **Widok rekordu**: jeden wiersz jako lista kolumn i wartości, dla szerokich
  tabel, z **PageUp** i **PageDown** do pozostałych wierszy.
- **Kolumny siatki**: przeciągnij nazwę kolumny, aby ją przesunąć, ukrywaj
  kolumny menu pod prawym przyciskiem na nazwie kolumny albo **Kolumny…**.
  Karta Dane zapamiętuje kolejność i ukryte kolumny każdej tabeli.
- **Zakresy komórek**: Shift+klik albo przeciągnięcie po komórkach; pasek
  pod siatką pokazuje ich liczbę oraz sumę, średnią, najmniejszą i
  największą z liczb. **Kopiuj jako** kopiuje zaznaczenie jako tekst
  rozdzielany tabulatorem, CSV, JSON, tabelę Markdown, `INSERT`, `UPDATE`
  (po kluczu głównym) albo listę do `IN (…)`.
- **Wklejanie do siatki** (Ctrl+V): komórki skopiowane z arkusza trafiają
  od zaznaczonej komórki, wiersze za ostatnim stają się nowymi, a jedna
  wartość wypełnia zaznaczony zakres. **Duplikuj wiersze** (Ctrl+D)
  kopiuje wiersze bez ich klucza.
- **Klucze obce**: prawy klik na wartości kolumny klucza otwiera wiersz,
  na który wskazuje; **Wiersze, które się do niego odwołują** otwiera
  wiersze innych tabel, które na niego wskazują.
- **Filtry kolumn** w karcie Dane: filtry wpisane pod nazwami kolumn
  (`abc`, `=5`, `>10`, `1..9`, `!abc`, `NULL`) stają się `WHERE` strony.
- **Okno komórki** (Shift+Enter albo menu pod prawym przyciskiem): długa
  wartość w całości, JSON sformatowany i sprawdzony, wartości binarne
  szesnastkowo; zapis wartości do pliku, a w karcie Dane jej edycja i
  wczytanie z pliku.
- **Eksport**: wiersze karty Dane albo wynik zapytania do CSV (przecinek,
  średnik albo tabulator, opcjonalnie z BOM dla Excela i zabezpieczeniem
  przed formułami), poleceń SQL `INSERT`, JSON albo tabeli Markdown, do
  pliku albo do schowka; do Excela (`.xlsx`) jako plik.
- **Operacje z drzewa**: nowa baza, usunięcie bazy; zmiana nazwy,
  duplikowanie (z wierszami albo bez), opróżnienie albo usunięcie tabeli;
  usunięcie widoku, procedury, wyzwalacza albo zdarzenia. Polecenie jest najpierw
  pokazane, a to, co usuwa dane, wymaga wpisania nazwy. **Nowe zapytanie** na tabeli
  otwiera gotowy `SELECT`, `INSERT`, `UPDATE` albo `DELETE` po kluczu
  głównym.
- **Filtr z komórki**: prawy klik na wartości w karcie Dane pokazuje
  wiersze z tą wartością albo z każdą inną.
- **Plan zapytania** (Ctrl+E): EXPLAIN dla zapytania pod kursorem jako
  drzewo kroków z liczbą wierszy i kosztem; pełne odczyty tabel są
  zaznaczone. Wiersze planu są jedno kliknięcie dalej.
- **Parametry**: `WHERE id = :id` pyta o wartość `:id` przed
  uruchomieniem i zapamiętuje ją na następny raz.
- **Porównanie struktury** (prawy klik na tabeli albo bazie): polecenia,
  po których tabela albo cała baza tego samego typu, na dowolnym otwartym
  połączeniu, wygląda jak ta, do skopiowania albo otwarcia w karcie
  zapytania.
- **Porównanie danych** (prawy klik na tabeli): wiersze, których tabela na
  dowolnym otwartym połączeniu tego samego typu nie ma, ma z innymi
  wartościami albo ma za dużo, łączone po kluczu głównym, unikalnym
  indeksie albo wybranych kolumnach, oraz polecenia `INSERT`, `UPDATE`
  i `DELETE`, po których będzie taka sama, do skopiowania, otwarcia
  w karcie zapytania albo zapisania do pliku.
- **Diagram relacji** (prawy klik na bazie albo tabeli): tabele i klucze
  obce między nimi, do przesuwania, przeszukiwania i zapisania jako obraz
  PNG albo rysunek SVG.

  <a href="docs/diagram.png"><img src="docs/diagram.png" alt="Diagram relacji bazy sklepu" width="760"></a>

- **Zerwane połączenia** otwierają się same ponownie (po uśpieniu albo
  restarcie serwera); polecenie, które tylko czyta, wykonuje się jeszcze
  raz na nowym połączeniu.
- **Ręczne zatwierdzanie** (przycisk **Autocommit** w karcie zapytania):
  zmiany czekają w transakcji na **Zatwierdź** albo **Wycofaj**, także te
  zapisane w karcie Dane. Pasek stanu pokazuje otwartą transakcję i liczbę
  poleceń, które coś w niej zmieniły. Zamknięcie połączenia, wyjście z
  aplikacji albo powrót do autocommit najpierw pytają. Gdy połączenie
  zerwie się w transakcji, SondaSQL mówi, że serwer ją wycofał, i niczego
  nie wykonuje ponownie. Sesja może **zaczynać w trybie ręcznego
  zatwierdzania**, przydatnym przy bazach produkcyjnych.
- **Ustawienia na inny komputer**: Ustawienia > Inny komputer eksportuje
  ustawienia i sesje do pliku i je importuje; hasła zostają w magazynie
  haseł.
- **Kolor sesji i sesje tylko do odczytu**: kolor oznacza sesję (np.
  czerwony dla produkcji) w drzewie i na pasku stanu; sesja tylko do
  odczytu wykonuje tylko polecenia, które czytają, a serwer odrzuca zapis.
- **Zmienne i status** serwera, z filtrem.
- **Użytkownicy i uprawnienia**: dodawaj, zmieniaj nazwy i usuwaj konta,
  zmieniaj hasła, nadawaj i odbieraj uprawnienia na serwer, bazę albo
  tabelę polami wyboru. Zapis najpierw pokazuje polecenia `GRANT` i
  `REVOKE`, z ukrytym hasłem.
- **Konserwacja tabel**: analiza, sprawdzenie, optymalizacja albo naprawa
  tabel, z odpowiedzią serwera dla każdej.
- **Szukanie tekstu w bazie**: każda tabela jest liczona jednym
  zapytaniem; kliknięcie otwiera pasujące wiersze w karcie Dane.
- **Ulubione zapytania**: zapisz SQL pod nazwą i dodawaj go z listy do
  edytora.
- **Procesy**: połączenia serwera i to, co wykonują, odświeżane co 5
  sekund; można zabić zapytanie albo całe połączenie.
- **Formatowanie** (Ctrl+Shift+F): jedna klauzula w linii, słowa kluczowe
  wielkimi literami; zmieniają się tylko odstępy i wielkość liter słów
  kluczowych.
- **Eksport bazy**: prawy klik na bazie w drzewie eksportuje jej tabele i
  widoki, z procedurami, funkcjami i wyzwalaczami, jako skrypt SQL: strukturę, dane albo
  jedno i drugie. Prawy klik na tabeli eksportuje całą tabelę jako SQL,
  CSV albo plik Excela; kilka tabel trafia do jednego pliku Excela, każda
  do własnego arkusza. Duże tabele są czytane porcjami, z postępem i możliwością anulowania.
  Plik pokazuje bazę z chwili rozpoczęcia eksportu, także gdy inni w niej
  pracują (nie dotyczy tabel MyISAM). Eksport z PostgreSQL może objąć też
  uprawnienia.
- **Kopiowanie tabel do innej bazy** (prawy klik na tabeli albo bazie):
  tabele i widoki trafiają prosto do innego otwartego połączenia tego
  samego typu, bez pliku po drodze. Tabele, które już tam są, zastępuje
  dopiero po potwierdzeniu. Gdy starszy serwer nie zna jakiegoś
  porównywania znaków, SondaSQL proponuje najbardziej podobne z tych,
  które tam są.
- **Przejście do obiektu** (Ctrl+P): wpisz część nazwy tabeli, widoku albo
  procedury, aby otworzyć.
- **Import plików SQL**: Plik > Importuj plik SQL… albo prawy klik na
  serwerze lub bazie wykonuje skrypt albo zrzut (z SondaSQL, `mysqldump`
  albo innego klienta, także spakowany jako `.sql.gz`) polecenie po
  poleceniu na osobnym połączeniu, z postępem i możliwością anulowania.
  Duże pliki są czytane porcjami, a dane binarne w zrzucie bez
  `--hex-blob` docierają bez zmian. Import
  zatrzymuje się przy pierwszym błędzie i podaje jego linię albo idzie
  dalej i wypisuje polecenia, które się nie udały.
- **Import plików CSV i Excel** (prawy klik na tabeli): podgląd pliku, kodowanie
  (UTF-8, UTF-16, Windows-1250, Windows-1252, ISO-8859-1 i -2) i
  separator wykryte w pliku oraz kolumna tabeli wybrana dla każdej
  kolumny pliku. Wiersze wchodzą instrukcjami `INSERT` po wiele wierszy,
  z postępem i możliwością anulowania; wiersze z kluczem, który już jest
  w tabeli, mogą zatrzymać import, zostać pominięte albo zastąpić stare.
  Wiersze ze zbyt małą lub zbyt dużą liczbą pól są wskazywane. Kwoty
  z przecinkiem (`1,5`, `1 234,50`) stają się liczbami. W pliku
  Excela (`.xlsx`, `.xlsm`) wybierasz arkusz; daty, godziny i wyniki
  formuł wchodzą jako takie. Pliki upuszczone na okno też się tam
  otwierają, a upuszczone na tabelę w drzewie trafiają do tej tabeli;
  podczas przeciągania okno mówi, co się stanie.
- **Nowa tabela z pliku CSV lub Excel** (*Nowy* w menu bazy albo plik
  upuszczony na bazę): nazwy i typy kolumn oraz klucz główny są
  odczytane z pliku, do poprawienia przed importem.
- **Historia zapytań** (Ctrl+H): każde wykonane zapytanie, z sesją, bazą i
  czasem, z wyszukiwaniem; kliknięcie wstawia je z powrotem do edytora.
- **Podpowiadanie nazw** (Ctrl+Spacja albo kropka po nazwie lub aliasie tabeli):
  tabele, kolumny, funkcje i słowa kluczowe bazy, w której działa edytor;
  najpierw kolumny tabel z bieżącego zapytania, a `inna_baza.` pokazuje
  tabele innej bazy albo schematu.
- **Duże tabele** działają płynnie: rysowane są tylko widoczne wiersze siatki.
- **Informacja o aktualizacji**: „Nowa wersja” na pasku stanu prowadzi do
  najnowszego wydania. SondaSQL pyta o nie publiczne API GitHuba przy
  starcie i raz na dobę, gdy jest otwarty; wyłącza to pole „Sprawdzaj
  aktualizacje” w ustawieniach. Zobacz
  [Co wysyła SondaSQL](#co-wysyła-sondasql).
- Interfejs po angielsku i po polsku, motyw jasny i ciemny (zgodny z
  systemem, chyba że wybierzesz inaczej), panel boczny, który można
  poszerzać i ukrywać (Ctrl+B), jeden plik wykonywalny, bez instalatora.

## Obsługiwane bazy

| Baza | Wersje | Status |
|---|---|---|
| MariaDB | 10.6, 10.11, 11.4, 11.8 | Obsługiwana |
| MySQL | 8.0, 8.4, 9 | Obsługiwana |
| PostgreSQL | 13–19, z PostGIS, pgvector i TimescaleDB | Obsługiwana |
| SQLite | 3 (wbudowana) | Obsługiwana |
| Microsoft SQL Server | 2019, 2022, 2025 | Obsługiwana |
| Firebird / InterBase | — | Planowana |

SondaSQL rozróżnia MariaDB i MySQL po wersji serwera i używa właściwych
poleceń dla każdej z nich. Połączenia TLS korzystają z rustls, więc OpenSSL
nie jest potrzebny.

Testy integracyjne przechodzą na każdej z tych wersji. PostgreSQL
pokazuje bazy, ich schematy i obiekty w nich; jedna sesja
sięga do wszystkich baz serwera. Widoki (także zmaterializowane), funkcje,
procedury i wyzwalacze mają swoje edytory, a role menedżer użytkowników.
SQLite otwiera plik bazy (albo tworzy nowy); samo SQLite jest wbudowane w
SondaSQL. Ponieważ SQLite zmienia w tabeli niewiele na miejscu, projektant
przy innych zmianach przebudowuje tabelę w jednej transakcji, zachowując
jej wiersze.

Z SQL Serverem łączysz się loginem SQL Server; logowania Windows i
Microsoft Entra jeszcze nie ma. Sesja podaje port albo instancję
(`HOST\INSTANCJA`, którą znajduje SQL Server Browser) i szyfruje połączenie
przez TLS, także w trybie Strict z SQL Server 2022 i nowszych. SQL Server
2016 i 2017 powinny działać, bo polecenia są dobierane do wersji serwera,
ale nie są testowane. SQL Server nie ma polecenia, które pokazuje, jak
powstała tabela, więc `CREATE TABLE` pisze sam SondaSQL. Nie ma w nim
partycji, grup plików ani indeksów pełnotekstowych, JSON i wektorowych, a
zaszyfrowane moduły i kod CLR nie trafiają do eksportu, który o tym mówi.

## Wymagania

- Windows 10 lub nowszy z Microsoft Edge WebView2 Runtime (jest częścią
  Windows 11 i każdego aktualnego Windows 10).
- macOS 10.15 lub nowszy, na Apple Silicon albo Intelu.
- Linux z WebKitGTK 4.1 (`libwebkit2gtk-4.1-0` na Debianie i Ubuntu,
  `webkit2gtk4.1` na Fedorze).
- Serwer MariaDB, MySQL, PostgreSQL albo SQL Server dostępny przez sieć, albo plik
  bazy SQLite (SQLite jest wbudowane).

## Instalacja

Pobierz plik dla swojego systemu z
[najnowszego wydania](https://github.com/Pascold/SondaSQL/releases/latest):

| System | Plik |
|---|---|
| Windows x86_64 | `sondasql-vX.Y.Z-windows-x86_64.exe` |
| Linux x86_64 | `sondasql-vX.Y.Z-linux-x86_64.tar.gz` |
| macOS (Apple Silicon i Intel) | `sondasql-vX.Y.Z-macos-universal.dmg` |
| macOS, aplikacja bez obrazu dysku | `sondasql-vX.Y.Z-macos-universal.app.tar.gz` |

Nie ma instalatora: umieść plik wykonywalny w dowolnym miejscu i uruchom go
(na macOS przeciągnij **SondaSQL** z obrazu dysku do *Aplikacji*). Sumy
kontrolne są w `SHA256SUMS.txt`, a licencje bibliotek z programu w
`sondasql-vX.Y.Z-third-party-licenses.txt` (od wersji 0.4.2). Każdy
plik wydania ma też podpisane poświadczenie pochodzenia (build provenance
attestation), które dowodzi, że zbudował go workflow wydań tego repozytorium. Aby sprawdzić pobrany plik
przez [GitHub CLI](https://cli.github.com/):

```sh
gh attestation verify sondasql-vX.Y.Z-windows-x86_64.exe --repo Pascold/SondaSQL
```

- **Windows**: plik nie jest jeszcze podpisany cyfrowo, więc SmartScreen może
  ostrzec przy pierwszym uruchomieniu (*Więcej informacji → Uruchom mimo
  to*).
- **macOS**: aplikacja nie jest notaryzowana. Po skopiowaniu usuń raz flagę
  kwarantanny: `xattr -dr com.apple.quarantine /Applications/SondaSQL.app`.
- **Linux**: zainstaluj WebKitGTK 4.1 (zobacz [Wymagania](#wymagania)),
  potem `tar xzf sondasql-*.tar.gz && ./sondasql-*/sondasql`.

## Użycie

1. Uruchom SondaSQL. Otworzy się menedżer sesji.
2. Kliknij **Nowa**, wybierz typ bazy i wpisz host, port, użytkownika i
   hasło (dla SQLite: plik bazy albo **Nowy…** dla nowego), potem **Testuj
   połączenie**. Zapisz sesję. Sesje z HeidiSQL przeniesiesz przyciskiem
   importu obok **Nowa**.
3. Kliknij **Otwórz** (albo kliknij sesję dwukrotnie). Drzewo po lewej
   pokazuje bazy serwera (w PostgreSQL z ich schematami); kliknięcie węzła pokazuje jego szczegóły w karcie.
   **Plik > Rozłącz** albo menu kontekstowe węzła zamyka połączenie.
4. Rozwiń bazę i kliknij tabelę. **Dane** pokazuje jej wiersze,
   **Struktura** jej kolumny, indeksy i klucze obce.
5. Otwórz kartę zapytania (Ctrl+T), napisz SQL i naciśnij **F9**, żeby go
   uruchomić. **Ctrl+Spacja** podpowiada nazwy tabel i kolumn.

> **Nigdy nie używaj danych logowania z produkcji, kiedy wypróbowujesz
> SondaSQL.** Najpierw podłącz go do bazy testowej, na przykład uruchomionej
> przez [DBDock](https://github.com/Pascold/DBDock). Edycja danych zapisuje
> na serwerze, gdy tylko potwierdzisz wygenerowany SQL.

### Gdzie są moje pliki?

| System | Folder danych |
|---|---|
| Windows | `%APPDATA%\SondaSQL\config` |
| macOS | `~/Library/Application Support/SondaSQL` |
| Linux | `~/.config/sondasql` |

Zawiera `config.toml` z ustawieniami i sesjami, `history.toml` z ostatnimi
500 wykonanymi zapytaniami, `editors.toml` z tekstem kart zapytań każdej
sesji, `favorites.toml` z zapisanymi zapytaniami, `window.toml` z rozmiarem
i położeniem okna oraz `sondasql.log` z ostrzeżeniami z ostatniego
uruchomienia, przydatny przy zgłaszaniu błędów. Sesja, która zapisuje swoje
polecenia, zapisuje je tam w folderze `logs`, chyba że wybierzesz inny plik.
Ustaw zmienną środowiskową `SONDASQL_HOME`, żeby użyć innego folderu.

Hasła sesji nie są tam zapisywane; są w systemowym magazynie haseł pod nazwą
usługi `SondaSQL`. SQL jest zapisywany tak, jak go wpiszesz, więc hasło
wpisane w karcie zapytania zostaje w `editors.toml`, dopóki nie zamkniesz
karty.

Web view ma własny folder, z układem okna i siatek oraz ostatnimi
wartościami parametrów zapytań (`:id`):

| System | Folder web view |
|---|---|
| Windows | `%LOCALAPPDATA%\io.github.pascold.sondasql` |
| macOS | `~/Library/WebKit/io.github.pascold.sondasql` |
| Linux | `~/.local/share/io.github.pascold.sondasql` |

Żeby usunąć SondaSQL, usuń w nim sesje (razem z nimi znikną ich hasła),
zamknij program i skasuj oba foldery oraz sam program.

Jeśli nie da się odczytać `config.toml`, SondaSQL startuje z domyślnymi
ustawieniami, informuje o tym na pasku stanu i zachowuje stary plik jako
`config.toml.bak`.

### Co wysyła SondaSQL

SondaSQL nie ma telemetrii, kont ani własnego serwera. Łączy się z:

- serwerami baz i SSH z Twoich sesji, gdy je otwierasz lub testujesz;
- `api.github.com`, po numer najnowszego wydania, przy starcie i raz na dobę,
  chyba że pole **Sprawdzaj aktualizacje** jest wyłączone. Jak przy każdej
  wizycie GitHub widzi Twój adres IP; zapytanie podaje też wersję SondaSQL.
  Nie ma w nim nic o Tobie, Twoich sesjach ani bazach. Dotyczą go
  [zasady prywatności GitHuba](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).

W systemie Windows okno rysuje Microsoft Edge WebView2, część systemu, która
może wysyłać
[dane diagnostyczne do Microsoftu](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/data-privacy),
zgodnie z ustawieniami prywatności Windows.

## Skróty klawiszowe

| Skrót | Działanie |
|---|---|
| **F9** | Uruchom wszystkie zapytania karty Zapytanie |
| **Ctrl+F9** | Uruchom zaznaczenie |
| **Ctrl+Enter** | Uruchom zapytanie pod kursorem |
| **Ctrl+E** | Pokaż plan (EXPLAIN) zapytania pod kursorem |
| **Esc** (w trakcie wykonywania) | Anuluj trwające zapytanie |
| **F5** | Odśwież kartę Dane albo Struktura, nazwy do podpowiadania w karcie zapytania albo zaznaczony węzeł drzewa |
| **Ctrl+Spacja** | Podpowiedz nazwę tabeli, kolumny albo słowo kluczowe w edytorze; **Enter** albo **Tab** ją wstawia |
| **Ctrl+T** | Nowa karta zapytania dla bieżącego połączenia |
| **Ctrl+P** | Przejdź do tabeli, widoku albo procedury po nazwie; **Enter** otwiera, **Ctrl+Enter** otwiera strukturę |
| **Ctrl+Shift+O** | Otwórz plik SQL w karcie zapytania |
| **Ctrl+S** | Zapisz kartę zapytania do jej pliku SQL; **Ctrl+Shift+S** zapisuje do innego pliku |
| **Ctrl+W** | Zamknij kartę (najpierw pyta, jeśli ma niezapisane zmiany) |
| **Ctrl+Tab**, **Ctrl+Shift+Tab** | Następna albo poprzednia karta; **Ctrl+1** do **Ctrl+8** karta o danym miejscu, **Ctrl+9** ostatnia |
| **Ctrl+B** | Pokaż albo ukryj panel boczny |
| **Ctrl+H** | Historia zapytań |
| **Ctrl+O** | Menedżer sesji |
| **Ctrl+C** | Kopiuj zaznaczoną komórkę, zakres albo wiersze |
| **Ctrl+V** | Wklej komórki do siatki edytowalnej tabeli |
| **Ctrl+D** | Duplikuj zaznaczone wiersze (bez klucza) |
| **Shift+klik**, przeciągnięcie | Zaznacz zakres komórek |
| **Klik**, **Shift+klik**, **Ctrl+klik** na komórce albo numerze wiersza | Zaznacz wiersze |
| **Ctrl+F** | Szukaj i zamieniaj w edytorze zapytań; w siatce szukaj tekstu w wierszach |
| **Enter**, **F3** / **Shift+Enter**, **Shift+F3** | Następny albo poprzedni wynik szukania w siatce |
| **PageDown**, **PageUp** | Następny albo poprzedni wiersz w widoku rekordu |
| **Ctrl+Shift+F** | Sformatuj zaznaczenie albo cały edytor zapytań |
| **Ctrl+,** | Ustawienia (język, motyw, skróty klawiszowe) |
| **Ctrl+Q** | Zakończ |
| **Dwuklik**, **F2** albo **Enter** na komórce | Edytuj ją (karta Dane); **Enter** zatwierdza tekst, **Esc** go odrzuca |
| **Shift+Enter** na komórce | Otwórz ją w oknie komórki: cała wartość, JSON albo hex |

Na macOS używaj **Cmd** zamiast **Ctrl**. To są skróty domyślne: każdy
skrót z tabeli można zmienić albo usunąć w **Ustawienia > Skróty
klawiszowe**, poza Ctrl+1 do Ctrl+9, podpowiadaniem i klawiszami pól
tekstowych. Zatwierdź, Wycofaj i przełączenie na ręczne zatwierdzanie
na początku nie mają skrótu; można go tam ustawić.

## FAQ / Rozwiązywanie problemów

**„Access denied for user”** — sprawdź nazwę użytkownika, hasło i host, z
którego użytkownik może się łączyć (`'tester'@'%'` albo
`'tester'@'localhost'`). MySQL traktuje `localhost` i `127.0.0.1` jako
różne hosty.

**„Authentication plugin is not supported”** — SondaSQL obsługuje
`mysql_native_password`, `caching_sha2_password` (domyślny w MySQL 8) i
`ed25519` (MariaDB), z TLS i bez. Inne wtyczki, takie jak `parsec` w
MariaDB, nie są jeszcze obsługiwane; użyj użytkownika z jedną z tych trzech.

**„Connection refused” albo „brak odpowiedzi w ciągu 10 sekund”** — serwer
nie jest osiągalny pod tym hostem i portem. Sprawdź, czy działa, czy
nasłuchuje w sieci (`bind-address`) i czy zapora nie blokuje portu.

**„invalid peer certificate”** — opcja **Sprawdzaj certyfikat serwera** jest
włączona, ale serwer używa certyfikatu samopodpisanego, jak większość
serwerów testowych. Wyłącz tę opcję, żeby zachować szyfrowanie bez
sprawdzania, albo daj serwerowi certyfikat od zaufanego urzędu. SQL Server
sam tworzy taki certyfikat, gdy nie ma innego: **Ufaj certyfikatowi
serwera** na stronie TLS zachowuje szyfrowanie bez sprawdzania.

**Linux: hasło się nie zapisuje** — SondaSQL trzyma hasła w Secret Service
(GNOME Keyring, KWallet). Upewnij się, że działa i jest odblokowany. Bez
niego odznacz **Zapamiętaj hasło**; SondaSQL zapyta wtedy o hasło przy
łączeniu.

**Długie zapytanie się nie zatrzymuje** — **Anuluj** (albo **Esc**) wysyła
`KILL QUERY` przez drugie połączenie. Każdy użytkownik może zatrzymać własne
zapytania; zapytanie zatrzyma się w najbliższym miejscu, w którym serwer to
sprawdza, a zapytania po nim zostaną pominięte.
Jeśli zapytanie nie zatrzyma się w ciągu 5 sekund (serwer ignoruje
anulowanie albo połączenie czeka na odpowiedź, która nie przychodzi),
SondaSQL je porzuca i otwiera połączenie na nowo. SQL Server nie potrzebuje
drugiego połączenia ani prawa do `KILL`: dowiaduje się tym samym.

**Drzewo albo struktura się nie wczytuje** — odczyt baz, tabel, struktury i
nazw może trwać najwyżej 30 sekund. Potem żądanie kończy się błędem, a
połączenie jest otwierane na nowo; naciśnij **F5**, żeby spróbować jeszcze
raz. `sondasql.log` w folderze danych mówi, które żądanie czekało.

**Dlaczego widzę tylko 100000 wierszy?** — Karta Zapytanie trzyma najwyżej
100000 wierszy jednego wyniku i mówi o tym nad siatką. Zwykłe zapytanie
niedługo potem się kończy, więc serwer nie wysyła reszty; takie, które
wywołuje Twoje własne funkcje albo blokuje wiersze, jest czytane do końca,
bo przerwanie cofnęłoby to, co zrobiło. Dodaj `LIMIT` albo przeglądaj
tabelę w karcie **Dane**, która wczytuje ją strona po stronie.

**Jak są formatowane skopiowane wartości?** — Pojedyncza komórka jest
kopiowana jako jej tekst (`NULL` jako słowo `NULL`, dane binarne jako hex
`0x…`). Wiersze są kopiowane jako linie rozdzielone tabulatorami; `NULL`
staje się pustym polem, a pola z tabulatorami, znakami nowej linii albo
cudzysłowami są ujmowane w cudzysłowy tak, jak oczekują arkusze.

**Dlaczego nie mogę edytować tej tabeli?** — SondaSQL edytuje wiersze po ich
kluczu głównym. Tabele bez niego (albo z kluczem na prefiksie kolumny) i
widoki są tylko do odczytu, więc edycja nigdy nie zmieni więcej wierszy, niż
widzisz.

**„Nic nie zapisano” po Zapisz** — zmiany są wykonywane w jednej
transakcji, a każde polecenie musi zmienić dokładnie jeden wiersz (`LIMIT 1`
pilnuje, żeby nigdy nie zmieniło więcej). Jeśli ktoś w międzyczasie zmienił
albo usunął wiersz, nic nie zostanie zapisane. **Odrzuć**, naciśnij **F5** i
edytuj ponownie. Tabele silnika bez transakcji, takiego jak MyISAM,
zachowują polecenia wykonane przed tym, które się nie udało.

**Ręczne zatwierdzanie: transakcja zamknęła się sama** — MariaDB i MySQL
zatwierdzają otwartą transakcję przed `CREATE`, `ALTER`, `DROP`,
`TRUNCATE`, `GRANT` i podobnymi poleceniami, a po zakleszczeniu ją
wycofują; pasek stanu o tym mówi. PostgreSQL i SQLite zostawiają takie
polecenia w transakcji. W PostgreSQL transakcja należy do bazy, w której
się zaczęła: zatwierdź ją albo wycofaj, zanim wykonasz polecenia w innej
bazie (inne schematy tej samej bazy są w porządku).

**Linux: okno się nie otwiera** — SondaSQL potrzebuje WebKitGTK 4.1:
`sudo apt install libwebkit2gtk-4.1-0` na Debianie i Ubuntu, `sudo dnf
install webkit2gtk4.1` na Fedorze.

**Windows: okno zostaje puste** — brakuje Microsoft Edge WebView2 Runtime
albo jest uszkodzony. Zainstaluj go od Microsoftu (środowisko „Evergreen”).

## Budowanie ze źródeł

```sh
git clone https://github.com/Pascold/SondaSQL.git
cd SondaSQL
npm ci
npm run tauri build
```

Plik wynikowy to `target/release/sondasql` (`sondasql.exe` na Windows), z
interfejsem w środku; na macOS build tworzy też `SondaSQL.app` i obraz
dysku. Wymagany jest Rust 1.95 lub nowszy i Node.js 20 lub nowszy. Na
Linuksie najpierw zainstaluj `libwebkit2gtk-4.1-dev librsvg2-dev`.

Workspace ma takie crate'y:

| Crate | Przeznaczenie |
|---|---|
| `sondasql-core` | Wszystko poza interfejsem: interfejs `Driver`, ustawienia, sesje, hasła, historia, eksport, teksty i worker działający w tle |
| `sondasql-mysql` | Sterownik MariaDB i MySQL |
| `sondasql-postgres` | Sterownik PostgreSQL |
| `sondasql-mssql` | Sterownik Microsoft SQL Server |
| `sondasql-sqlite` | Sterownik SQLite z wbudowanym SQLite |
| `sondasql` | Aplikacja desktopowa (`src-tauri/`): cienka warstwa komend [Tauri 2](https://tauri.app) nad `sondasql-core`; jej interfejs jest w `ui/` (React, TypeScript, Tailwind CSS) |

Aplikacja zna tylko `sondasql-core`. Nowa baza to nowy crate
`sondasql-<baza>`, który implementuje `Driver`.

## Rozwój

Bazy testowe pochodzą z [DBDock](https://github.com/Pascold/DBDock), który
uruchamia MariaDB, MySQL, PostgreSQL i SQL Server w Dockerze jednym kliknięciem. Przy
jego domyślnych ustawieniach:

| Baza | Port | Baza danych | Użytkownik / hasło |
|---|---|---|---|
| MariaDB | 3306 | `testdb` | `tester` / `tester123` |
| MySQL | 3307 | `testdb` | `tester` / `tester123` |
| PostgreSQL | 5432 | `testdb` | `tester` / `tester123` |
| SQL Server | 1433 | `testdb` | `tester` / `tester123` |

Testy jednostkowe działają bez bazy: `npm run build`, potem
`cargo test --workspace`. Testy integracyjne `sondasql-mysql` potrzebują
obu działających baz DBDock i uruchamia się je przez
`cargo test -p sondasql-mysql -- --ignored`, a testy `sondasql-postgres`
przez `cargo test -p sondasql-postgres -- --ignored`, a `sondasql-mssql`
przez `cargo test -p sondasql-mssql -- --ignored`. Testy SQLite nie
potrzebują serwera. Odczytują porty i dane
logowania z `config.toml` DBDock, więc zmienione ustawienia DBDock też
działają. Zobacz [CONTRIBUTING.md](CONTRIBUTING.md).

## Plany

- [x] Repozytorium, CI i workflow wydań
- [x] Główne okno, ustawienia (język, motyw)
- [x] Menedżer sesji z hasłami w systemowym magazynie haseł
- [x] Połączenie i drzewo obiektów
- [x] Karta Dane ze stronicowaniem, sortowaniem i filtrem
- [x] Karta Zapytanie z podświetlaniem, wieloma wynikami i anulowaniem
- [x] Karta Struktura
- [x] Edycja danych po kluczu głównym
- [x] Eksport do CSV i SQL
- [x] Eksport całych tabel i baz
- [x] Import plików SQL i zrzutów
- [x] Historia, autouzupełnianie, pierwsze wydanie `v0.1.0`
- [x] Nowy interfejs na Tauri 2: karty, wiele edytorów zapytań,
      motywy zgodne z systemem
- [x] Projektant tabel, edytory widoków, procedur i wyzwalaczy
- [x] Użytkownicy i uprawnienia, konserwacja tabel, szukanie tekstu
- [x] Tunel SSH, import plików CSV
- [x] PostgreSQL i SQLite, import sesji z HeidiSQL
- [x] Narzędzia siatki, plany i parametry zapytań, porównanie struktury
- [x] Ręczne zatwierdzanie z Zatwierdź i Wycofaj
- [x] Kopiowanie tabel między serwerami, eksport do Excela, przejście do
      obiektu po nazwie
- [x] Diagram relacji
- [x] Import plików Excela
- [x] Porównywanie wierszy tabel, nowe tabele z plików CSV i Excel
- [x] Microsoft SQL Server

Później: Firebird / InterBase, MongoDB, Redis.

## Współtworzenie

Zobacz [CONTRIBUTING.md](CONTRIBUTING.md) i
[Kodeks postępowania](CODE_OF_CONDUCT.md). Problemy bezpieczeństwa:
[SECURITY.md](SECURITY.md).

## Licencja

Do wyboru jedna z licencji:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- licencja MIT ([LICENSE-MIT](LICENSE-MIT))

### Zasoby zewnętrzne i znaki towarowe

Ikony baz danych pochodzą z [Devicon](https://devicon.dev/) (licencja MIT,
Copyright (c) 2015 konpa), a komponenty interfejsu z
[shadcn/ui](https://ui.shadcn.com/) (licencja MIT, Copyright (c) 2023
shadcn). Szczegóły i pełne teksty licencji są w
[ATTRIBUTIONS.md](ATTRIBUTIONS.md).

MySQL is a registered trademark of Oracle and/or its affiliates. MariaDB is
a registered trademark of MariaDB plc. Postgres, PostgreSQL and
the Slonik Logo are trademarks or registered trademarks of the PostgreSQL
Community Association of Canada. Logo służą tylko do pokazania, do jakiej
bazy jest połączenie. SondaSQL nie jest powiązana z ich właścicielami ani z
projektem HeidiSQL i nie jest przez nich wspierana.
