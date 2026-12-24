#!/usr/bin/env bash
# Builds dist/stremio-central-server-<version>-linux-x86_64.tar.gz.
# Meant for a clean Ubuntu 22.04 container (its glibc, 2.35, is the oldest one supported):
#   docker run --rm -v "$PWD:/src" -w /src ubuntu:22.04 packaging/linux/build.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
SRC=$PWD
. packaging/versions.env
VERSION=$(cat VERSION)
WORK=${WORK:-$SRC/build/linux}
NAME=stremio-central-server-$VERSION-linux-x86_64
export DEBIAN_FRONTEND=noninteractive CARGO_HOME=$WORK/cargo RUSTUP_HOME=$WORK/rustup
export PATH=$CARGO_HOME/bin:$WORK/node/bin:$PATH
mkdir -p "$WORK"
step() { echo; echo "==> $*"; }
fetch() { curl --fail --location --silent --show-error --retry 5 --output "$2" "$1"; }

step "Build tools"
apt-get update -qq
apt-get install -y -qq --no-install-recommends ca-certificates curl git xz-utils python3 build-essential cmake \
  ninja-build pkg-config libssl-dev libboost-dev libclang-dev libgtk-3-dev libayatana-appindicator3-dev libxdo-dev >/dev/null
if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
  fetch https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init "$WORK/rustup-init"
  chmod +x "$WORK/rustup-init"
  "$WORK/rustup-init" -y --profile minimal --no-modify-path --default-toolchain "$RUST_VERSION"
fi
if [ ! -x "$WORK/node/bin/node" ]; then
  n=node-v$NODE_VERSION-linux-x64.tar.xz
  fetch "https://nodejs.org/dist/v$NODE_VERSION/$n" "$WORK/$n"
  fetch "https://nodejs.org/dist/v$NODE_VERSION/SHASUMS256.txt" "$WORK/node.sums"
  (cd "$WORK" && grep " $n\$" node.sums | sha256sum --check --strict)
  mkdir -p "$WORK/node" && tar -xf "$WORK/$n" -C "$WORK/node" --strip-components=1
fi
command -v pnpm >/dev/null || npm install --global --silent "pnpm@$PNPM_VERSION"

step "libtorrent"
# Inside the work folder, so that it can be kept from one build to the next.
export LIBTORRENT_PREFIX=$WORK/libtorrent PKG_CONFIG_PATH=$WORK/libtorrent/lib/pkgconfig
pkg-config --exact-version=2.1.1 libtorrent-rasterbar || bash packaging/linux/install-libtorrent.sh

step "Server"
(cd server && CARGO_TARGET_DIR=$WORK/target cargo build --release --locked -p server --bin server)

step "Core of the web player"
command -v wasm-pack >/dev/null || CARGO_TARGET_DIR=$WORK/wasm-pack cargo install wasm-pack --version "$WASM_PACK_VERSION" --locked
# wasm-pack would download wasm-opt itself with its own certificates, which fails behind a proxy.
if ! command -v wasm-opt >/dev/null; then
  b=binaryen-version_$BINARYEN_VERSION-x86_64-linux.tar.gz
  fetch "https://github.com/WebAssembly/binaryen/releases/download/version_$BINARYEN_VERSION/$b" "$WORK/$b"
  mkdir -p "$WORK/binaryen" && tar -xzf "$WORK/$b" -C "$WORK/binaryen" --strip-components=1
  export PATH=$WORK/binaryen/bin:$PATH
fi
(cd core/stremio-core-web && npm ci --no-audit --no-fund && CARGO_TARGET_DIR=$WORK/core npm run build)

step "Web player"
(cd web && pnpm install --frozen-lockfile && COMMIT_HASH="v$VERSION" pnpm run build)

step "whisper.cpp (Vulkan on any GPU, every kind of processor)"
# A kept copy of another version is thrown away.
if [ "$(git -C "$WORK/whisper.cpp" rev-parse HEAD 2>/dev/null)" != "$WHISPER_COMMIT" ]; then
  rm -rf "$WORK/whisper.cpp" "$WORK/whisper-build"
  git init -q "$WORK/whisper.cpp"
  git -C "$WORK/whisper.cpp" fetch -q --depth 1 https://github.com/ggml-org/whisper.cpp "$WHISPER_COMMIT"
  git -C "$WORK/whisper.cpp" checkout -q FETCH_HEAD
fi
if [ ! -x "$WORK/vk/bin/glslc" ]; then
  fetch "https://github.com/mamba-org/micromamba-releases/releases/$MICROMAMBA_VERSION/download/micromamba-linux-64" "$WORK/micromamba"
  chmod +x "$WORK/micromamba"
  # Ubuntu 22.04 has no glslc and its Vulkan headers are too old.
  "$WORK/micromamba" create -y -q -r "$WORK/mamba" -p "$WORK/vk" -c conda-forge --override-channels \
    shaderc libvulkan-headers libvulkan-loader spirv-headers
fi
cmake -G Ninja -S "$WORK/whisper.cpp" -B "$WORK/whisper-build" -DCMAKE_BUILD_TYPE=Release \
  -DGGML_NATIVE=OFF -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_VULKAN=ON -DBUILD_SHARED_LIBS=ON \
  -DWHISPER_BUILD_TESTS=OFF -DCMAKE_BUILD_RPATH_USE_ORIGIN=ON -DCMAKE_INSTALL_RPATH='$ORIGIN' -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON \
  -DVulkan_INCLUDE_DIR="$WORK/vk/include" -DVulkan_LIBRARY="$WORK/vk/lib/libvulkan.so" \
  -DVulkan_GLSLC_EXECUTABLE="$WORK/vk/bin/glslc" -DSPIRV-Headers_DIR="$WORK/vk/share/cmake/SPIRV-Headers"
cmake --build "$WORK/whisper-build"

step "Package"
OUT=$WORK/$NAME
rm -rf "$OUT" && mkdir -p "$OUT/subtitles/whisper/bin" "$OUT/tools/ffmpeg" "$OUT/licenses" dist
cp "$WORK/target/release/server" "$OUT/"
strip "$OUT/server"
cp -r web/build "$OUT/web"
cp subtitles/*.py subtitles/requirements.txt "$OUT/subtitles/"
find "$WORK/whisper-build" \( -name whisper-cli -o -name whisper-server -o -name '*.so*' \) \( -type f -o -type l \) \
  -exec cp -a {} "$OUT/subtitles/whisper/bin/" \;
f=jellyfin-ffmpeg_${FFMPEG_VERSION}_portable_linux64-gpl.tar.xz
[ -f "$WORK/$f" ] || fetch "https://github.com/jellyfin/jellyfin-ffmpeg/releases/download/v$FFMPEG_VERSION/$f" "$WORK/$f"
tar -xf "$WORK/$f" -C "$OUT/tools/ffmpeg"
cp packaging/linux/install.sh packaging/linux/uninstall.sh packaging/linux/stremio-central-server.service VERSION "$OUT/"
cp README.md "$OUT/"
chmod 755 "$OUT"/*.sh "$OUT/server"
cp server/LICENSE "$OUT/licenses/stream-server.txt"
cp web/LICENSE.md "$OUT/licenses/stremio-web.md"
cp core/LICENSE.md "$OUT/licenses/stremio-core.md"
cp "$WORK/whisper.cpp/LICENSE" "$OUT/licenses/whisper.cpp.txt"
cp packaging/THIRD-PARTY.md "$OUT/licenses/"
tar -C "$WORK" --owner=0 --group=0 -czf "dist/$NAME.tar.gz" "$NAME"
(cd dist && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
ls -la dist
