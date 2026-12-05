#!/usr/bin/env bash
# ONNX Runtime dla Androida – lokalne modele AI (RMBG-1.4, LaMa, waifu2x), liczone na procesorze.
#
# Pobiera przypiętą wersję oficjalnej paczki onnxruntime-android (Microsoft, MIT) z Maven Central, sprawdza SHA-256
# i kopiuje do aplikacji samą bibliotekę natywną. Część Javy z paczki (m.in. TelemetryInitializer i klient HTTP,
# przez który ONNX Runtime wysyła telemetrię) do APK nie trafia – stąd nie zależność Gradle.
#   android/app/src/main/jniLibs/<abi>/libonnxruntime.so      (abi jak abiFilters w android/app/build.gradle.kts)
#   android/app/src/main/assets/licenses/onnxruntime-LICENSE.txt
#   android/app/src/main/assets/licenses/onnxruntime-ThirdPartyNotices.txt
# Licencje są z koła PyPI tej samej wersji (paczka z Maven Central ich nie zawiera).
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
STAMP="$MAIN/jniLibs/.onnxruntime-$VERSION"
done_already() {
  [[ -f "$STAMP" && -f "$LICENSES/onnxruntime-LICENSE.txt" && -f "$LICENSES/onnxruntime-ThirdPartyNotices.txt" ]] || return 1
  for abi in "${ABIS[@]}"; do
    [[ -f "$MAIN/jniLibs/$abi/libonnxruntime.so" ]] || return 1
  done
}
if done_already; then
  exit 0
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "==> ONNX Runtime $VERSION (Android: ${ABIS[*]})"
curl -fsSL --retry 5 --retry-delay 5 -o "$tmp/ort.aar" "$AAR_URL"
echo "$AAR_SHA256  $tmp/ort.aar" | sha256sum -c --quiet -
curl -fsSL --retry 5 --retry-delay 5 -o "$tmp/ort.whl" "$WHL_URL"
echo "$WHL_SHA256  $tmp/ort.whl" | sha256sum -c --quiet -
python3 -m zipfile -e "$tmp/ort.aar" "$tmp/aar"
python3 -m zipfile -e "$tmp/ort.whl" "$tmp/whl"

rm -f "$MAIN"/jniLibs/.onnxruntime-*
for abi in "${ABIS[@]}"; do
  install -D -m644 "$tmp/aar/jni/$abi/libonnxruntime.so" "$MAIN/jniLibs/$abi/libonnxruntime.so"
done
install -D -m644 "$tmp/whl/onnxruntime/LICENSE" "$LICENSES/onnxruntime-LICENSE.txt"
install -D -m644 "$tmp/whl/onnxruntime/ThirdPartyNotices.txt" "$LICENSES/onnxruntime-ThirdPartyNotices.txt"
touch "$STAMP"
