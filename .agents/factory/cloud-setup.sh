#!/usr/bin/env bash
# Prepares a cloud factory runner (Ubuntu 24.04) for Toolbox's pre-commit
# suite. Safe to run twice. Runs start it from the repository root, and
# continue only after it prints "cloud-setup: ready":
#   bash <(git show origin/main:.agents/factory/cloud-setup.sh)
# Pasted into the cloud environment's setup script, its packages are cached
# between runs; the steps that need the checkout then run on the first call.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then sudo=""; else sudo="sudo"; fi

packages=(
  # Helpers the native tests require (.githooks/pre-commit checks for them).
  qpdf poppler-utils tesseract-ocr
  # Tauri's Linux build dependencies, for cargo test.
  build-essential pkg-config libssl-dev libwebkit2gtk-4.1-dev libxdo-dev
  libayatana-appindicator3-dev librsvg2-dev
  unzip
)

missing=()
for package in "${packages[@]}"; do
  dpkg -s "$package" >/dev/null 2>&1 || missing+=("$package")
done
if [ "${#missing[@]}" -gt 0 ]; then
  $sudo apt-get update -qq </dev/null
  DEBIAN_FRONTEND=noninteractive $sudo apt-get install -y -qq "${missing[@]}" </dev/null
fi

for tool in cargo qpdf pdftotext pdftoppm tesseract node npm curl unzip; do
  command -v "$tool" >/dev/null 2>&1 || { echo "cloud-setup: $tool is still missing" >&2; exit 1; }
done

root=$(git rev-parse --show-toplevel 2>/dev/null || true)
app="$root/ToolboxTauri"
if [ -z "$root" ] || [ ! -f "$app/package.json" ]; then
  echo "cloud-setup: packages ready; run again from the Toolbox checkout to finish"
  exit 0
fi

[ -d "$app/node_modules" ] || (cd "$app" && npm ci --no-audit --no-fund </dev/null)

# Playwright: the cloud blocks Playwright's download host but ships Chromium
# in $PLAYWRIGHT_BROWSERS_PATH, often a newer build than this Playwright
# expects. Point each expected build at the newest shipped one.
browsers="${PLAYWRIGHT_BROWSERS_PATH:-}"
if [ -n "$browsers" ] && [ -d "$browsers" ]; then
  for pair in chromium:chromium chromium-headless-shell:chromium_headless_shell; do
    name=${pair%%:*}
    dir=${pair##*:}
    revision=$(node -p "require('$app/node_modules/playwright-core/browsers.json').browsers.find(b => b.name === '$name').revision")
    [ -e "$browsers/$dir-$revision" ] && continue
    shipped=$(ls -d "$browsers/$dir"-[0-9]* 2>/dev/null | sort -V | tail -1 || true)
    [ -n "$shipped" ] || { echo "cloud-setup: no shipped $dir build in $browsers" >&2; exit 1; }
    $sudo ln -sfn "$shipped" "$browsers/$dir-$revision"
  done
fi

# libheif: heif-rs's build script downloads its static binaries with a client
# that rejects the cloud proxy's certificate. Fetch them with curl, and point
# the build at them through a Cargo config beside the checkout, where every
# cargo call made inside it (the pre-commit hook's too) reads it.
heif_version=$(awk '/^name = "heif-rs"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$app/src-tauri/Cargo.lock")
if [ -n "$heif_version" ]; then
  case "$(uname -m)" in
    x86_64) heif_arch=x64 ;;
    aarch64) heif_arch=arm64 ;;
    *) echo "cloud-setup: no libheif binaries for $(uname -m)" >&2; exit 1 ;;
  esac
  heif_dir="/opt/binaries-heif-$heif_version"
  if [ ! -d "$heif_dir/lib" ] || [ ! -d "$heif_dir/include" ]; then
    download=$(mktemp -d)
    curl -fsSL -o "$download/heif.zip" \
      "https://github.com/vegidio/binaries-heif/releases/download/$heif_version/static_linux_$heif_arch.zip"
    $sudo mkdir -p "$heif_dir"
    $sudo unzip -q -o "$download/heif.zip" -d "$heif_dir"
    rm -rf "$download"
  fi

  cargo_config="$(dirname "$root")/.cargo/config.toml"
  marker="# Written by Toolbox's .agents/factory/cloud-setup.sh"
  if [ -e "$cargo_config" ] && ! grep -qF "$marker" "$cargo_config"; then
    echo "cloud-setup: $cargo_config exists and isn't ours; set HEIF_BINARIES_DIR=$heif_dir yourself" >&2
    exit 1
  fi
  mkdir -p "$(dirname "$cargo_config")"
  printf '%s\n[env]\nHEIF_BINARIES_DIR = "%s"\n' "$marker" "$heif_dir" > "$cargo_config"
fi

echo "cloud-setup: ready"
