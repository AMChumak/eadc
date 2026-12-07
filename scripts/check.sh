#!/usr/bin/env bash
set -euo pipefail
repo_dir="$(cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_dir"
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
for firmware in nucleo-u031r8 esp32c3 rp2040; do
  (
    cd "firmware/$firmware"
    cargo fmt -- --check
    cargo clippy --release --locked -- -D warnings
    cargo build --release --locked
    if [[ "$firmware" == rp2040 ]]; then
      cargo clippy --release --locked --features rate-500k -- -D warnings
      cargo build --release --locked --features rate-500k
    fi
  )
done
cargo fmt --manifest-path apps/analyzer/Cargo.toml -- --check
cargo test --manifest-path apps/analyzer/Cargo.toml --locked
cargo clippy --manifest-path apps/analyzer/Cargo.toml --target wasm32-unknown-unknown --release --locked -- -D warnings
cargo build --manifest-path apps/analyzer/Cargo.toml --target wasm32-unknown-unknown --release --locked
