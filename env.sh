# Source this file to put woi's self-contained Rust toolchain on PATH.
# Works from bash/zsh; paths are relative to this script so the folder is relocatable.
if [ -n "${BASH_SOURCE:-}" ]; then
    _woi_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
elif [ -n "${ZSH_VERSION:-}" ]; then
    _woi_root="$(cd "$(dirname "${(%):-%x}")" && pwd)"
else
    _woi_root="/Users/r23/Desktop/woi"
fi
# Without a local .toolchain/ (a fresh clone), the normal rustup install in
# ~/.cargo is used and rust-toolchain.toml picks the Rust version.
if [ -d "$_woi_root/.toolchain" ]; then
    export CARGO_HOME="$_woi_root/.toolchain/cargo"
    export RUSTUP_HOME="$_woi_root/.toolchain/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
unset _woi_root
