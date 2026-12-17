# Uruchamianie AsOne z innych programów

Dla osób, które piszą skrypty albo integracje (np. mostek dodatku do przeglądarki, akcję menedżera
plików) i chcą otwierać zdjęcia w oknie AsOne albo ustawiać nazwę produktu. Do zwykłej pracy
z programem nie jest to potrzebne.

## Argumenty okna programu

```sh
asone [--name NAZWA] [--] [ŚCIEŻKA…]
```

W AppImage zamiast `asone` jest `AsOne.AppImage`.

| Argument | Znaczenie |
|---|---|
| `ŚCIEŻKA…` | zdjęcia albo foldery do otwarcia (z folderu – zdjęcia bez podfolderów) |
| `--name NAZWA`, `-n NAZWA`, `--name=NAZWA` | nazwa produktu, tak jakby wkleić ją w pole nazwy |
| `--` | koniec opcji – wszystko dalej to ścieżki |

Przykład:

```sh
asone --name "Kubek ASONE Classic" -- /zdjecia/IMG_1.jpg /zdjecia/IMG_2.jpg
```

## Przed listą ścieżek zawsze `--`

Bez `--` argument `-n` albo `--name` jest opcją, nawet jeśli to nazwa pliku. Program, który przekazuje
ścieżki z zewnątrz (np. względne, wybrane przez użytkownika), powinien zawsze wstawić `--` przed ich
listą – wtedy plik o nazwie `-n` zostanie otwarty, a nie wzięty za opcję. Ścieżki bezwzględne (np.
z „Otwórz za pomocą” w menedżerze plików) nigdy nie zaczynają się od `-`, więc ich to nie dotyczy.

## Gdy AsOne już działa

Z włączoną opcją Preferencje › Interfejs › **Jedno okno programu** kolejne uruchomienie przekazuje
nazwę i ścieżki do otwartego okna i kończy się bez otwierania nowego. Z wyłączoną opcją każde
uruchomienie to osobne okno.

- Sama nazwa (bez ścieżek) zmienia nazwę w oknie.
- Nazwa razem ze ścieżkami zmienia ją tylko wtedy, gdy otworzy się choć jedno zdjęcie.
- Nazwa dotyczy całego okna – także zdjęć otwartych wcześniej: ich następny eksport dostanie nową nazwę.
- Starsza wersja AsOne (bez `--name`) przyjmuje tylko same ścieżki. Gdy taka działa, uruchomienie
  z nazwą otwiera nowe okno, a to po zamknięciu starszej wersji samo przejmuje rolę jedynego okna.

## Dodatek do przeglądarki

Z włączoną opcją Preferencje › **Dodatki przeglądarki** › „Odbieraj zdjęcia z przeglądarki” okno AsOne
samo odbiera zdjęcia z dodatku – bez mostka `asone-bridge`. Nasłuchuje pod tym samym adresem i z tym
samym API co mostek (`http://127.0.0.1:47321`). Dodatek łączy się z AsOne przyciskiem „Połącz z AsOne”
w swoich Opcjach: okno AsOne pyta „Połączyć dodatek z AsOne?”, a po „Zezwól” dodatek dostaje własny
token. Połączone dodatki są na liście w Preferencjach, każdy z przyciskiem „Usuń”.

Dodatek do Thunderbirda AsOne pobiera sam: „Pobierz dodatek” w tej samej sekcji zapisuje plik `.xpi`
w folderze pobranych. Adres pliku i jego suma SHA-256 są w `apps/asone/src/addon_store.rs` – przy nowej
wersji dodatku trzeba zmienić oba. Plik z inną sumą nie zostanie zapisany.

| Zgłoszenie | Odpowiedź |
|---|---|
| `POST /pair` z `{"browser": "…", "addon": "…", "version": "…"}`, bez tokenu | po „Zezwól”: `{"ok": true, "token": "…", "receiver": "asone", "version": "0.1.x"}` |
| `GET /health` | `{"ok": true, "asone_found": true, "asone_bin": "odbiornik w AsOne 0.1.x", "receiver": "asone", "version": "0.1.x"}` |
| `POST /open` z `{"name": "…", "images": [{"filename": "…", "data_base64": "…"}]}` | `{"ok": true, "name": "…", "saved": ["…"], "count": N, "duplicates": D}` |

Błąd: `{"ok": false, "error": "…"}` z kodem 400, 403, 404, 405, 408, 409, 411, 413, 429, 431, 500 albo
503. Wynik pytania w oknie `/pair` ma też pole `code`: `rejected` (403, „Odrzuć” w oknie), `busy` (409,
okno pyta już o inny dodatek), `cooldown` (429, przez 30 s po „Odrzuć”), `timeout` (408, bez odpowiedzi
przez 2 minuty) albo `stopped` (503, odbiór wyłączony). `rejected` i `cooldown` mają też `retry_after`:
pełne sekundy do końca przerwy po „Odrzuć”, które dodatek odlicza przy „Połącz z AsOne”. Inne błędy `/pair` (np. 413 dla treści ponad
4 KiB, 400 dla złego JSON) mają tylko `ok` i `error`, bez `code`. `/pair` czeka na decyzję w oknie – dodatek
wysyła je ze strony Opcji, bo okienko dodatku zamyka się, gdy AsOne wysuwa się na wierzch.

- Zdjęcia zapisują się w folderze z Preferencji (domyślnie `Pobrane/AsOne`), w podfolderze z nazwy
  produktu, i od razu otwierają się w tym oknie. Nazwa produktu działa jak `--name` (sama nazwa, bez
  zdjęć, zmienia tylko nazwę w oknie).
- Każde zgłoszenie poza `/pair` wymaga nagłówka `X-AsOne-Token` z tokenem połączonego dodatku. Token
  działa tylko z `Origin` dodatku, który go dostał. Połączone dodatki to pliki w katalogu `addons`
  w katalogu danych AsOne (prawa tylko dla właściciela, tylko skrót SHA-256 tokenu). „Usuń” odcina
  dodatek od razu, także w innym otwartym oknie AsOne – odbiornik sprawdza listę przy każdym zgłoszeniu
  i jeszcze raz przed zapisem zdjęć. Token wklejony ręcznie w AsOne 0.1.37 (plik `addons-token`) działa
  dalej i jest na liście jako „Token wklejony ręcznie”.
- Parowanie: najwyżej jedno pytanie naraz, przerwa po „Odrzuć”, a zamknięcie Opcji dodatku (zerwane
  połączenie) zamyka pytanie w oknie. Ponowne połączenie zastępuje poprzednie połączenie tego samego dodatku
  w tej samej przeglądarce (ten sam `Origin` i nazwa przeglądarki): dodatek ze sklepu Chrome ma ten sam
  identyfikator w Chrome, Brave i innych przeglądarkach na Chromium, a każda z nich ma własne połączenie. Okno pokazuje przeglądarkę i wersję podane przez dodatek oraz
  identyfikator dodatku z nagłówka `Origin`.
- `Host` musi być `127.0.0.1:47321` albo `localhost:47321`. `POST` i `OPTIONS` tylko z nagłówkiem
  `Origin: chrome-extension://<identyfikator>` (identyfikator z samych liter i cyfr) albo, z Firefoksa,
  `Origin: moz-extension://<uuid>`; `GET` także bez `Origin` (worker dodatku go nie wysyła), ale nie ze strony WWW.
  Firefox losuje UUID przy każdej instalacji dodatku, więc po ponownej instalacji dodatek trzeba połączyć
  od nowa.
- Limity: treść `/open` do 128 MiB, `/pair` do 4 KiB, zawsze z wymaganym `Content-Length`; do 100 zdjęć
  w zgłoszeniu, najwyżej 4 połączenia naraz, nagłówki i treść w 30 s łącznie. Zdjęcia tylko w formatach, które AsOne otwiera
  (JPEG, PNG, WebP, AVIF, TIFF, BMP – rozpoznawane po zawartości). Pliki nigdy nie są nadpisywane:
  przy powtórzonej nazwie powstaje `nazwa-2.jpg`.
- Zdjęcie wysłane drugi raz nie jest zapisywane: gdy w folderze produktu jest już plik o dokładnie tej samej
  treści (także pod inną nazwą albo dwa razy w jednym zgłoszeniu), AsOne otwiera istniejący plik. `count`
  to liczba zdjęć w zgłoszeniu, `duplicates` – ile z nich już było (dodatek pokazuje to przy wysyłce),
  `saved` – pliki ze zdjęciami, bez powtórzeń. Porównanie dotyczy treści co do bajtu: to samo zdjęcie
  w innym rozmiarze albo formacie to nowy plik. Dowiązania i pliki o rozszerzeniu, którego AsOne nie
  otwiera, nie są brane pod uwagę. Gdy w katalogu danych AsOne nie da się założyć blokady zapisu (np. tylko do
  odczytu), zdjęcia zapisują się zawsze jako nowe pliki, a zgłoszenie, które nie dojdzie do okna, ich nie usuwa
  (inny proces AsOne mógł ich już użyć).
- Gdy port jest zajęty (działa mostek albo drugie okno AsOne), Preferencje pokazują „Port 47321 zajęty”,
  a okno co kilka sekund próbuje ponownie. Gdy port trzyma mostek na stałe AsOne, Preferencje pokazują,
  że odbiera on i przekazuje zdjęcia do okna.

### Mostek na stałe

Preferencje › **Dodatki przeglądarki** › Zaawansowane › „Zainstaluj mostek na stałe” sprawia, że zdjęcia
z dodatku docierają także wtedy, gdy żadne okno AsOne nie jest otwarte. Mostek to AsOne bez okna
(`asone --mostek`) z tym samym odbiornikiem: ten sam port, API, połączone dodatki, zabezpieczenia
i folder na zdjęcia. Folder pochodzi z ustawień okna, które okno zapisuje od razu po „Zastosuj”, a mostek
sprawdza je co 2 s. Gdy pliku ustawień nie da się odczytać, mostek zostaje przy ostatnim folderze.
Opcja „Odbieraj zdjęcia z przeglądarki” dotyczy tylko okna – mostek działa, dopóki jest zainstalowany.

- Linux i FreeBSD: „Zainstaluj” dodaje wpis autostartu pulpitu `io.github.lucasterg.AsOne.mostek.desktop`
  (`Exec="<AsOne>" --mostek`) w `$XDG_CONFIG_HOME/autostart`, gdy `XDG_CONFIG_HOME` to ścieżka
  bezwzględna, a inaczej w `~/.config/autostart`, i od razu uruchamia mostek. „Odinstaluj” usuwa wpis;
  mostek zauważa to w ciągu 2 s i od razu przestaje przyjmować zdjęcia, a proces kończy się po chwili –
  do ok. 10 s, gdy czeka jeszcze na wynik okna uruchomionego przed chwilą. Tak samo działa wyłączenie wpisu
  w ustawieniach pulpitu (`Hidden=true` albo `X-GNOME-Autostart-enabled=false`) – Preferencje pokazują wtedy
  „Nie zainstalowany”.
- Aktualizacja AppImage pod nową nazwą przestawia w wpisie tylko wiersz `Exec=` (wyłączony wpis zostaje
  wyłączony) i usuwa stary plik. Robi to pod tą samą blokadą co „Zainstaluj” i „Odinstaluj”, więc nie
  przywraca wpisu usuniętego w tej samej chwili, a „Zainstaluj” nie zapisze wpisu na usuwany plik. Gdy
  wpisu nie da się przestawić albo rozpoznać, stary plik AppImage zostaje i mostek działa dalej.
- Działający mostek zauważa podmianę swojego pliku (także aktualizację pod tą samą nazwą: inny rozmiar
  albo czas zmiany), kończy pracę i uruchamia nową wersję z wpisu autostartu.
- Flatpak: z piaskownicy nie da się zapisać katalogu autostartu, więc „Zainstaluj” i „Odinstaluj” proszą system
  przez portal „Background” (`org.freedesktop.portal.Background`) o wpis `io.github.lucasterg.AsOne.desktop`
  z `flatpak run --command=asone io.github.lucasterg.AsOne --mostek` albo o jego usunięcie – w GNOME system pyta
  wtedy o zgodę, a Preferencje czekają na odpowiedź w tle. Stan AsOne czyta z tego wpisu (katalog autostartu
  tylko do odczytu: `--filesystem=xdg-config/autostart:ro`). Gdy katalogu nie było przy starcie piaskownicy,
  nie widać go w niej – wtedy o stanie mówi znacznik `autostart-portal` w katalogu `mostek`. Po
  `flatpak update` mostek działa na starej wersji do ponownego zalogowania.
- Windows i macOS jeszcze tego nie mają.
- Zdjęcia: mostek zapisuje je i uruchamia `asone --name <nazwa> -- <pliki>` – z „Jednym oknem programu”
  trafiają do otwartego okna, inaczej otwiera się nowe. Gdy procesu nie da się uruchomić albo kończy się
  błędem w ciągu 10 s (okno się nie otworzyło), mostek próbuje ponownie co 2 s, najwyżej 5 razy. Przy
  odinstalowaniu najpierw przestaje przyjmować zdjęcia, czeka (najwyżej 10 s) na wynik okien uruchomionych
  przed chwilą, a zdjęcia już przyjęte albo z okna, które zakończyło się błędem, jeszcze raz otwiera – o ile
  nie wyczerpały już 5 prób.
- „Połącz z AsOne”: mostek pyta w oknie AsOne. Pytanie trafia do plików w katalogu `mostek` w katalogu
  danych (prawa tylko dla właściciela). Każde otwarte okno je pokazuje i co sekundę potwierdza, że je
  pokazuje. Mostek otwiera nowe okno, gdy żadne okno nie pokaże pytania w ciągu 1,5 s albo gdy
  potwierdzenie wygaśnie (okno zamknięto bez odpowiedzi). Gdy nowe okno nie pokaże pytania w ciągu
  10 s, mostek próbuje znowu, najwyżej 3 razy na pytanie. Limity czasu, przerwa po „Odrzuć” i zamykanie
  pytania po zamknięciu Opcji dodatku działają tak samo jak w oknie.
- Działa najwyżej jedna kopia mostka (blokada pliku `mostek/blokada`).
