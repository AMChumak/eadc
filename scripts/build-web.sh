#!/usr/bin/env bash
set -euo pipefail
repo_dir="$(cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$repo_dir"
tool_root="${EADC_TOOL_ROOT:-$repo_dir/.tools}"
bindgen="$tool_root/bin/wasm-bindgen"
if [[ ! -x "$bindgen" ]] || [[ "$($bindgen --version)" != "wasm-bindgen 0.2.106" ]]; then
  cargo install wasm-bindgen-cli --version 0.2.106 --locked --root "$tool_root"
fi
cargo build --manifest-path apps/analyzer/Cargo.toml --release --locked --target wasm32-unknown-unknown
dist_dir="$repo_dir/apps/analyzer/dist"
mkdir -p "$dist_dir/pkg"
cp apps/analyzer/web/* "$dist_dir/"
"$bindgen" apps/analyzer/target/wasm32-unknown-unknown/release/eadc_analyzer.wasm \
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
        'protocol_versions': [1, 2, 3],
    }, output, ensure_ascii=False, indent=2)
PY
printf 'Готово. Запуск: python3 -m http.server 8080 --bind 127.0.0.1 --directory apps/analyzer/dist\n'
