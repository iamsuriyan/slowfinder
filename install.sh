#!/bin/sh
# Installs slowfinder, for Linux on x86-64:
#   curl -fsSL https://raw.githubusercontent.com/iamsuriyan/slowfinder/main/install.sh | sh
# SLOWFINDER_DIR picks the folder (default ~/.local/bin), SLOWFINDER_URL the download.
set -eu
dir=${SLOWFINDER_DIR:-$HOME/.local/bin}
url=${SLOWFINDER_URL:-https://github.com/iamsuriyan/slowfinder/releases/latest/download/slowfinder-x86_64-linux.tar.gz}
case "$(uname -s) $(uname -m)" in
  "Linux x86_64") ;;
  *) echo "slowfinder runs only on Linux on x86-64 so far." >&2; exit 1 ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
get() {
  if command -v curl > /dev/null; then curl -fsSL "$1" -o "$2"; else wget -qO "$2" "$1"; fi
}
echo "Downloading slowfinder..."
get "$url" "$tmp/slowfinder.tar.gz"
get "$url.sha256" "$tmp/slowfinder.sha256"
expected=$(cut -d' ' -f1 "$tmp/slowfinder.sha256")
actual=$(sha256sum "$tmp/slowfinder.tar.gz" | cut -d' ' -f1)
if [ "$expected" != "$actual" ]; then
  echo "The download is damaged: its checksum does not match. Nothing was installed." >&2
  exit 1
fi
tar -xzf "$tmp/slowfinder.tar.gz" -C "$tmp"
mkdir -p "$dir"
install -m 755 "$tmp/slowfinder" "$dir/slowfinder"
echo "Installed $dir/slowfinder"
case ":$PATH:" in
  *":$dir:"*) ;;
  *) echo "To run it by name, add $dir to your PATH:"
     echo "  echo 'export PATH=\"$dir:\$PATH\"' >> ~/.bashrc" ;;
esac
echo
"$dir/slowfinder" doctor
