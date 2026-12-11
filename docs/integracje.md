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
