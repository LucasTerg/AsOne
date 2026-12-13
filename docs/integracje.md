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
samym API co mostek, więc dodatek działa bez zmian: w jego Opcjach zostaje adres
`http://127.0.0.1:47321`, a token kopiuje się z Preferencji („Kopiuj”).

| Zgłoszenie | Odpowiedź |
|---|---|
| `GET /health` | `{"ok": true, "asone_found": true, "asone_bin": "odbiornik w AsOne 0.1.x", "receiver": "asone", "version": "0.1.x"}` |
| `POST /open` z `{"name": "…", "images": [{"filename": "…", "data_base64": "…"}]}` | `{"ok": true, "name": "…", "saved": ["…"], "count": N}` |

Błąd: `{"ok": false, "error": "…"}` z kodem 400, 403, 404, 405, 408, 411, 413, 431, 500 albo 503.

- Zdjęcia zapisują się w folderze z Preferencji (domyślnie `Pobrane/AsOne`), w podfolderze z nazwy
  produktu, i od razu otwierają się w tym oknie. Nazwa produktu działa jak `--name` (sama nazwa, bez
  zdjęć, zmienia tylko nazwę w oknie).
- Każde zgłoszenie wymaga nagłówka `X-AsOne-Token`. Token jest w pliku `addons-token` w katalogu danych
  AsOne (prawa tylko dla właściciela); „Nowy token” w Preferencjach unieważnia stary od razu, także
  w innym otwartym oknie AsOne – odbiornik sprawdza token z pliku przy każdym zgłoszeniu i jeszcze raz
  przed zapisem zdjęć.
- `Host` musi być `127.0.0.1:47321` albo `localhost:47321`. `POST` i `OPTIONS` tylko z nagłówkiem
  `Origin: chrome-extension://…`; `GET` także bez `Origin` (worker dodatku go nie wysyła), ale nie ze
  strony WWW.
- Limity: treść do 128 MiB z wymaganym `Content-Length`, do 100 zdjęć w zgłoszeniu, najwyżej
  4 połączenia naraz, nagłówki i treść w 30 s łącznie. Zdjęcia tylko w formatach, które AsOne otwiera
  (JPEG, PNG, WebP, AVIF, TIFF, BMP – rozpoznawane po zawartości). Pliki nigdy nie są nadpisywane:
  przy powtórzonej nazwie powstaje `nazwa-2.jpg`.
- Gdy port jest zajęty (działa mostek albo drugie okno AsOne), Preferencje pokazują „Port 47321 zajęty”,
  a okno co kilka sekund próbuje ponownie. Mostek przydaje się nadal wtedy, gdy zdjęcia mają trafiać
  do AsOne, który jeszcze nie jest otwarty.
