#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_dir"
bench="$repo_dir/apps/usb-bench/target/release/eadc-usb-bench"
port="${EADC_USB_PORT:-/dev/ttyACM0}"
boot_mount="${EADC_BOOT_MOUNT:-/media/${USER}/RPI-RP2}"
out_root="${EADC_SWEEP_OUT:-$repo_dir/artifacts/usb-cdc/tx-buffer-sweep}"
sizes=(64 128 256 1024 4096)

wait_for_boot_mount() {
  for ((attempt=0; attempt<150; attempt++)); do
    if mountpoint -q "$boot_mount"; then return 0; fi
    sleep 0.2
  done
  printf 'BOOTSEL-том не появился: %s\n' "$boot_mount" >&2
  return 1
}

wait_for_port() {
  for ((attempt=0; attempt<150; attempt++)); do
    if [[ -c "$port" ]]; then return 0; fi
    sleep 0.2
  done
  printf 'CDC-порт не появился: %s\n' "$port" >&2
  return 1
}

if [[ ! -x "$bench" ]]; then
  printf 'Сначала собери native-приёмник: cargo build --manifest-path apps/usb-bench/Cargo.toml --release --locked\n' >&2
  exit 1
fi
for size in "${sizes[@]}"; do
  if [[ "$size" == 128 || "$size" == 4096 ]]; then
    uf2="$repo_dir/firmware/usb-bench/usb-bench-tx${size}-current.uf2"
  else
    uf2="$repo_dir/firmware/usb-bench/usb-bench-tx${size}.uf2"
  fi
  if [[ ! -f "$uf2" ]]; then
    printf 'Нет прошивки: %s\n' "$uf2" >&2
    exit 1
  fi
  if [[ -e "$out_root/tx$size" ]]; then
    printf 'Каталог результатов уже существует: %s\n' "$out_root/tx$size" >&2
    exit 1
  fi
done

if ! mountpoint -q "$boot_mount"; then
  printf 'Сначала переведи vendor bulk-прошивку в BOOTSEL: зажми BOOT при подключении USB и дождись %s\n' "$boot_mount" >&2
  exit 1
fi

for size in "${sizes[@]}"; do
  if [[ "$size" == 128 || "$size" == 4096 ]]; then
    uf2="$repo_dir/firmware/usb-bench/usb-bench-tx${size}-current.uf2"
  else
    uf2="$repo_dir/firmware/usb-bench/usb-bench-tx${size}.uf2"
  fi
  printf '\nПрошивка TX%s: %s\n' "$size" "$uf2"
  cp "$uf2" "$boot_mount/"
  wait_for_port
  "$bench" run --port "$port" --warmup 2 --seconds 30 --repeat 3 \
    --out "$out_root/tx$size" --label "YD-RP2040 CDC TX$size"
  python3 - "$out_root/tx$size/summary.json" <<'PY'
import json
import statistics
import sys

with open(sys.argv[1], encoding='utf-8') as source:
    summary = json.load(source)
if not summary['all_trials_valid']:
    sys.exit('Есть невалидный прогон; серия остановлена')
mean = statistics.mean(summary['valid_payload_rates_bytes_per_s'])
print(f'Payload TX: {mean / 1e6:.6f} MB/s, {summary["valid_trials"]} valid trials')
PY
  if [[ "$size" != 4096 ]]; then
    "$bench" boot --port "$port"
    wait_for_boot_mount
  fi
done
printf '\nГотово: %s\n' "$out_root"
