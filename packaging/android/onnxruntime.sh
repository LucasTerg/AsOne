#!/usr/bin/env bash
# ONNX Runtime dla Androida – lokalne modele AI (RMBG-1.4, LaMa, waifu2x), liczone na procesorze.
#
# Pobiera przypiętą wersję oficjalnej paczki onnxruntime-android (Microsoft, MIT) z Maven Central i kopiuje do
# aplikacji samą bibliotekę natywną. Część Javy z paczki (m.in. TelemetryInitializer i klient HTTP, przez który
# ONNX Runtime wysyła telemetrię) do APK nie trafia – stąd nie zależność Gradle.
#   android/app/src/main/jniLibs/<abi>/libonnxruntime.so      (abi jak abiFilters w android/app/build.gradle.kts)
#   android/app/src/main/assets/licenses/onnxruntime-LICENSE.txt
#   android/app/src/main/assets/licenses/onnxruntime-ThirdPartyNotices.txt
# Licencje są z koła PyPI tej samej wersji (paczka z Maven Central ich nie zawiera).
#
# Archiwa zostają w ONNXRUNTIME_CACHE (domyślnie ~/.cache/asone-onnxruntime) i nie są pobierane drugi raz, ale
# przy każdym uruchomieniu skrypt sprawdza ich SHA-256 i kopiuje pliki od nowa – do APK nie trafi biblioteka
# podmieniona albo uszkodzona w jniLibs od poprzedniego budowania.
#
# Użycie: packaging/android/onnxruntime.sh   (przed Gradle; jniLibs wypełnia też cargo ndk)
set -euo pipefail

VERSION=1.32.0
AAR_URL=https://repo1.maven.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/$VERSION/onnxruntime-android-$VERSION.aar
AAR_SHA256=8e8dbb412ed4939675a157702f0c1e3621b436a645af7f7244536ac20bfad628
WHL_URL=https://files.pythonhosted.org/packages/5d/e1/2ee4e15cebe7c2868e1d9ef391450db0951e6bbb2f01b2eb926722e19397/onnxruntime-$VERSION-cp312-cp312-win_arm64.whl
WHL_SHA256=64d394c69d561af3efd4d4f49dcac8f11d0ce135a20701c16d53b74056cd4cf8
ABIS=(arm64-v8a x86_64)

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MAIN="$ROOT/android/app/src/main"
LICENSES="$MAIN/assets/licenses"
CACHE="${ONNXRUNTIME_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/asone-onnxruntime}"
mkdir -p "$CACHE"

# fetch <adres> <sha256> <plik w CACHE>: plik z CACHE, jeśli ma właściwą sumę; inaczej pobiera i zapisuje
# w CACHE dopiero po sprawdzeniu sumy.
fetch() {
  local url=$1 sum=$2 dest="$CACHE/$3"
  if [[ -f "$dest" ]] && echo "$sum  $dest" | sha256sum -c --quiet - >/dev/null 2>&1; then
    return
  fi
  echo "==> pobieranie $url"
  # Własna nazwa tymczasowa – dwa równoległe budowania ze wspólnym CACHE sobie nie przeszkadzają.
  local part
  part="$(mktemp "$dest.XXXXXX.part")"
  if ! curl -fsSL --retry 5 --retry-delay 5 -o "$part" "$url" || ! echo "$sum  $part" | sha256sum -c --quiet -; then
    rm -f "$part"
    echo "błąd: $url – pobieranie albo suma SHA-256" >&2
    exit 1
  fi
  mv -f "$part" "$dest"
}

echo "==> ONNX Runtime $VERSION (Android: ${ABIS[*]})"
fetch "$AAR_URL" "$AAR_SHA256" "onnxruntime-android-$VERSION.aar"
fetch "$WHL_URL" "$WHL_SHA256" "onnxruntime-$VERSION-cp312-cp312-win_arm64.whl"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
python3 -m zipfile -e "$CACHE/onnxruntime-android-$VERSION.aar" "$tmp/aar"
python3 -m zipfile -e "$CACHE/onnxruntime-$VERSION-cp312-cp312-win_arm64.whl" "$tmp/whl"

for abi in "${ABIS[@]}"; do
  install -D -m644 "$tmp/aar/jni/$abi/libonnxruntime.so" "$MAIN/jniLibs/$abi/libonnxruntime.so"
done
install -D -m644 "$tmp/whl/onnxruntime/LICENSE" "$LICENSES/onnxruntime-LICENSE.txt"
install -D -m644 "$tmp/whl/onnxruntime/ThirdPartyNotices.txt" "$LICENSES/onnxruntime-ThirdPartyNotices.txt"
# Znacznik z poprzedniej wersji skryptu – już niepotrzebny.
rm -f "$MAIN"/jniLibs/.onnxruntime-*
