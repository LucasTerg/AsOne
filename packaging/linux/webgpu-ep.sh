#!/usr/bin/env bash
# Wtyczka WebGPU dla ONNX Runtime – akceleracja GPU modeli AI (RMBG, LaMa, waifu2x) na Linuksie.
#
# Pobiera przypiętą wersję pakietu onnxruntime-ep-webgpu (Microsoft, MIT) z PyPI, sprawdza SHA-256
# i rozpakowuje do katalogu docelowego:
#   libonnxruntime_providers_webgpu.so            Dawn → Vulkan wbudowany, glibc ≥ 2.28
#   onnxruntime-ep-webgpu-LICENSE.txt
#   onnxruntime-ep-webgpu-ThirdPartyNotices.txt
#
# Użycie: packaging/linux/webgpu-ep.sh <katalog> [x86_64|aarch64]   (domyślnie: uname -m)
# Program szuka wtyczki obok siebie albo w ../lib; bez niej modele liczą się na CPU.
set -euo pipefail

VERSION=0.6.0
OUT="${1:?podaj katalog docelowy}"
ARCH="${2:-$(uname -m)}"
case "$ARCH" in
  x86_64)
    URL=https://files.pythonhosted.org/packages/98/57/656e7b4071d754674fc9f749bcd9dc0229efc685b084ca71932a34d7cad4/onnxruntime_ep_webgpu-0.6.0-py3-none-manylinux_2_28_x86_64.whl
    SHA256=791d991f2779ae23cdd273d4689413e798080cfa4b736012ec53da8cd14a7c79
    ;;
  aarch64)
    URL=https://files.pythonhosted.org/packages/0b/03/9386f307447c5805774f8a870bd1eb0e853db0848a3213d419e17f6f113c/onnxruntime_ep_webgpu-0.6.0-py3-none-manylinux_2_28_aarch64.whl
    SHA256=974d8d2cdc280bdb962ef19a306e5bd98ed17bfdfd40c8f540010fb48283740a
    ;;
  *)
    echo "webgpu-ep: brak wtyczki WebGPU dla $ARCH" >&2
    exit 1
    ;;
esac

LIB="$OUT/libonnxruntime_providers_webgpu.so"
STAMP="$OUT/.onnxruntime-ep-webgpu-$VERSION-$ARCH"
if [[ -f "$LIB" && -f "$STAMP" ]]; then
  exit 0
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "==> wtyczka WebGPU onnxruntime-ep-webgpu $VERSION ($ARCH)"
curl -fsSL --retry 5 --retry-delay 5 -o "$tmp/ep.whl" "$URL"
echo "$SHA256  $tmp/ep.whl" | sha256sum -c --quiet -
python3 -m zipfile -e "$tmp/ep.whl" "$tmp/whl"

mkdir -p "$OUT"
rm -f "$OUT"/.onnxruntime-ep-webgpu-*
install -m755 "$tmp/whl/onnxruntime_ep_webgpu/libonnxruntime_providers_webgpu.so" "$LIB"
info="$tmp/whl/onnxruntime_ep_webgpu-$VERSION.dist-info/licenses"
install -m644 "$info/LICENSE" "$OUT/onnxruntime-ep-webgpu-LICENSE.txt"
install -m644 "$info/ThirdPartyNotices.txt" "$OUT/onnxruntime-ep-webgpu-ThirdPartyNotices.txt"
touch "$STAMP"
