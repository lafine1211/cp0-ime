#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
PKG_NAME="cp0-ime"
VERSION="0.1.2"
ARCH="arm64"
DEB_NAME="${PKG_NAME}_${VERSION}_${ARCH}.deb"

mkdir -p "${ROOT_DIR}/build"

run_in_arm64() {
    if [ "$(uname -s)" = "Linux" ] && [ "$(uname -m)" = "aarch64" ] && command -v cargo >/dev/null 2>&1 && command -v dpkg-deb >/dev/null 2>&1; then
        bash -c "$1"
    else
        docker run --rm --platform linux/arm64 \
            -v "${ROOT_DIR}:/work" -w /work rust:1-bookworm \
            bash -c "$1"
    fi
}

run_in_arm64 "
set -euo pipefail
cargo test
cargo build --release

STAGE=/tmp/${PKG_NAME}-deb-stage
rm -rf \"\${STAGE}\"
mkdir -p \"\${STAGE}/DEBIAN\" \
         \"\${STAGE}/usr/bin\" \
         \"\${STAGE}/usr/share/APPLaunch/applications\" \
         \"\${STAGE}/usr/share/APPLaunch/share/images\" \
         \"\${STAGE}/usr/share/doc/${PKG_NAME}\"

install -m 0755 target/release/cp0-ime \"\${STAGE}/usr/bin/cp0-ime\"
install -m 0644 packaging/cp0-ime.desktop \"\${STAGE}/usr/share/APPLaunch/applications/cp0-ime.desktop\"
install -m 0644 packaging/cp0-ime.png \"\${STAGE}/usr/share/APPLaunch/share/images/cp0-ime.png\"
install -m 0644 LICENSE \"\${STAGE}/usr/share/doc/${PKG_NAME}/copyright\"

INSTALLED_KB=\$(du -sk \"\${STAGE}/usr\" | awk '{print \$1}')

cat > \"\${STAGE}/DEBIAN/control\" <<CTRL
Package: ${PKG_NAME}
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Maintainer: lafine1211 <lafine1211@users.noreply.github.com>
Installed-Size: \${INSTALLED_KB}
Depends: libc6 (>= 2.34), anthy, libanthy1t64 | libanthy1
Homepage: https://github.com/lafine1211/cp0-ime
Description: Japanese IME terminal wrapper for CardputerZero built-in LCD
 Lightweight zero-dependency Rust PTY front-end processor (FEP) providing
 Romaji-to-Kana/Kanji conversion via libanthy on CardputerZero's built-in
 1.9-inch LCD terminal.
CTRL

dpkg-deb --build --root-owner-group \"\${STAGE}\" \"build/${DEB_NAME}\"
rm -rf \"\${STAGE}\"
dpkg-deb -I \"build/${DEB_NAME}\"
dpkg-deb -c \"build/${DEB_NAME}\"
"

echo "Built: ${ROOT_DIR}/build/${DEB_NAME}"
