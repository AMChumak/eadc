#!/usr/bin/env bash
set -euo pipefail
repo_dir="$(cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_dir"
tool_root="${EADC_TOOL_ROOT:-$repo_dir/.tools}"
bindgen="$tool_root/bin/wasm-bindgen"
if [[ ! -x "$bindgen" ]] || [[ "$($bindgen --version)" != "wasm-bindgen 0.2.106" ]]; then
  cargo install wasm-bindgen-cli --version 0.2.106 --locked --root "$tool_root"
fi
cargo build --manifest-path apps/usb-bench-web/Cargo.toml --release --locked --target wasm32-unknown-unknown
dist_dir="$repo_dir/apps/usb-bench-web/dist"
mkdir -p "$dist_dir/pkg"
cp apps/usb-bench-web/web/* "$dist_dir/"
"$bindgen" apps/usb-bench-web/target/wasm32-unknown-unknown/release/eadc_usb_bench_web.wasm \
  --target web --no-typescript --out-dir "$dist_dir/pkg"
python3 - "$dist_dir/build.json" <<'PY'
import datetime
import json
import subprocess
import sys

def command(*args):
    return subprocess.check_output(args, text=True).strip()

with open(sys.argv[1], 'w', encoding='utf-8') as output:
    json.dump({
        'commit': command('git', 'rev-parse', 'HEAD'),
        'dirty': bool(command('git', 'status', '--porcelain')),
        'built_at': datetime.datetime.now(datetime.timezone.utc).isoformat(),
        'rustc': command('rustc', '--version'),
        'wasm_bindgen': '0.2.106',
        'profile': 'release',
        'protocol_version': 1,
    }, output, ensure_ascii=False, indent=2)
PY
printf 'Готово. Запуск: python3 -m http.server 8081 --bind 127.0.0.1 --directory apps/usb-bench-web/dist\n'
