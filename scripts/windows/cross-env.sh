# Source this file to build NOIR for Windows (x86_64-pc-windows-gnu) from Linux:
#
#   source scripts/windows/cross-env.sh
#   cargo build --release --target x86_64-pc-windows-gnu -p noir
#
# It needs mingw-w64 (apt install gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 binutils-mingw-w64-x86-64)
# and the Windows standard library for the Rust toolchain (rustup target add x86_64-pc-windows-gnu).
# Wine runs the test binaries; it is optional.
#
# `crt-static` links the C++/gcc runtime and winpthreads into the program, so noir.exe needs no
# MinGW DLL (libgcc_s_seh-1.dll, libwinpthread-1.dll) beside it.
export CARGO_BUILD_TARGET=x86_64-pc-windows-gnu
export CARGO_TARGET_DIR="${NOIR_WIN_TARGET_DIR:-$PWD/target-win}"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
# Wine runs the test binaries through a wrapper that gives it a clean environment (see wine-run.sh)
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER="$PWD/scripts/windows/wine-run.sh"
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static"
# the private Wine prefix wine-run.sh uses (Mono and Gecko prompts are switched off there)
export NOIR_WINEPREFIX="${NOIR_WINEPREFIX:-$HOME/.noir-wineprefix}"
