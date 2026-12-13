#!/bin/sh
# Build the disk image and the Windows installer, sign both with the update
# key (rongo's Update and Restart installs only a file whose signature
# checks), and point Casks/rongo.rb at the disk image. Then commit, tag
# v<version>, push, and upload the four files to the GitHub release of that
# tag:
#   gh release create v<version> target/rongo-<version>-arm64.dmg target/rongo-<version>-arm64.dmg.sig \
#     target/rongo-<version>-x64-setup.exe target/rongo-<version>-x64-setup.exe.sig
#
# The update key is ~/.config/rongo-release/update.key (or $RONGO_UPDATE_KEY);
# `cargo run -p rongo-sign -- new-key` makes it once.
set -eu
cd "$(dirname "$0")/.."
# Before anything is built: the key file is here and rongo trusts it.
cargo run -q -p rongo-sign -- check
dmg=$(./scripts/make-dmg.sh)
setup=$(./scripts/bundle-windows.sh)
# Each file's <file>.sig, then checked as rongo checks it.
for f in "$dmg" "$setup"; do
  cargo run -q -p rongo-sign -- sign "$f" >/dev/null
  cargo run -q -p rongo-sign -- verify "$f" >/dev/null
done
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
sha=$(shasum -a 256 "$dmg" | cut -d' ' -f1)
sed -i '' -e "s/^  version \".*\"/  version \"$version\"/" \
          -e "s/^  sha256 \".*\"/  sha256 \"$sha\"/" Casks/rongo.rb
echo "$dmg"
echo "$dmg.sig"
echo "$setup"
echo "$setup.sig"
echo "Casks/rongo.rb -> $version $sha"
