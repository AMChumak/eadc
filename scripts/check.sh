#!/usr/bin/env bash
set -euo pipefail
repo_dir="$(cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_dir"
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
for firmware in nucleo-u031r8 esp32c3 rp2040 usb-bench; do
  (
    cd "firmware/$firmware"
    cargo fmt -- --check
    cargo clippy --release --locked -- -D warnings
    cargo build --release --locked
    if [[ "$firmware" == rp2040 ]]; then
      cargo clippy --release --locked --features rate-500k -- -D warnings
      cargo build --release --locked --features rate-500k
      cargo clippy --release --locked --features rate-500k,packed12 -- -D warnings
      cargo build --release --locked --features rate-500k,packed12
      cargo clippy --release --locked --features rate-500k,packed12,moving-average-16 -- -D warnings
      cargo build --release --locked --features rate-500k,packed12,moving-average-16
      cargo clippy --release --locked --features rate-500k,process-on-usb-core -- -D warnings
      cargo build --release --locked --features rate-500k,process-on-usb-core
      cargo clippy --release --locked --features rate-500k,runtime-filters -- -D warnings
      cargo build --release --locked --features rate-500k,runtime-filters
    fi
    if [[ "$firmware" == usb-bench ]]; then
      cargo clippy --release --locked --bin eadc-usb-vendor -- -D warnings
      cargo build --release --locked --bin eadc-usb-vendor
      for tx_size in 64 256 1024; do
        cargo clippy --release --locked --bin eadc-usb-sender --features "tx-$tx_size" -- -D warnings
        cargo build --release --locked --bin eadc-usb-sender --features "tx-$tx_size"
      done
      cargo clippy --release --locked --features tx-4096 -- -D warnings
      cargo build --release --locked --features tx-4096
      cargo clippy --release --locked --features tx-4096,chunk-64 -- -D warnings
      cargo build --release --locked --features tx-4096,chunk-64
    fi
  )
done
cargo fmt --manifest-path apps/usb-bench/Cargo.toml -- --check
cargo test --manifest-path apps/usb-bench/Cargo.toml --locked
cargo clippy --manifest-path apps/usb-bench/Cargo.toml --all-targets --locked -- -D warnings
cargo build --manifest-path apps/usb-bench/Cargo.toml --release --locked
cargo fmt --manifest-path apps/analyzer/Cargo.toml -- --check
cargo test --manifest-path apps/analyzer/Cargo.toml --locked
cargo clippy --manifest-path apps/analyzer/Cargo.toml --target wasm32-unknown-unknown --release --locked -- -D warnings
cargo build --manifest-path apps/analyzer/Cargo.toml --target wasm32-unknown-unknown --release --locked
cargo fmt --manifest-path apps/usb-bench-web/Cargo.toml -- --check
cargo test --manifest-path apps/usb-bench-web/Cargo.toml --locked
cargo clippy --manifest-path apps/usb-bench-web/Cargo.toml --target wasm32-unknown-unknown --release --locked -- -D warnings
cargo build --manifest-path apps/usb-bench-web/Cargo.toml --target wasm32-unknown-unknown --release --locked
