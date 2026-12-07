import init, { BenchDecoder, start_command, stop_command, render_svg } from './pkg/eadc_usb_bench_web.js';
import { SerialTransport } from './transport.js';
import { UsbTransport } from './usb-transport.js';

const $ = id => document.getElementById(id);
const mb = bytes => (bytes / 1e6).toFixed(6);
let build = {}, result = null, activeTransport = null, stopRequested = false;

function status(value, message) {
  $('status').textContent = value;
  if (message) $('message').textContent = message;
}
function busy(value) {
  const supported = $('transport').value === 'serial' ? 'serial' in navigator : 'usb' in navigator;
  $('start').disabled = value || !supported;
  $('stop').disabled = !value;
  for (const id of ['transport', 'warmup', 'seconds', 'repeat']) $(id).disabled = value;
  $('transfer-in').disabled = value || $('transport').value !== 'usb';
}
function options() {
  const warmup = Number($('warmup').value), seconds = Number($('seconds').value), repeat = Number($('repeat').value);
  if (!Number.isInteger(warmup) || warmup < 1 || warmup > 30 ||
      !Number.isInteger(seconds) || seconds < 1 || seconds > 300 ||
      !Number.isInteger(repeat) || repeat < 1 || repeat > 20) throw new Error('Проверь длительность и число повторов');
  const transferInBytes = Number($('transfer-in').value);
  if (![1024, 4096, 16384, 65536, 131072, 262144].includes(transferInBytes)) throw new Error('Недопустимый размер transferIn');
  return { warmup_s: warmup, seconds, repeat, transfer_in_bytes: $('transport').value === 'usb' ? transferInBytes : null };
}
function nonce() { return crypto.getRandomValues(new Uint32Array(1))[0]; }
function updateLive(snap, seconds) {
  $('payload-rate').textContent = `${mb(snap.payload_bytes / seconds)} МБ/с`;
  $('wire-rate').textContent = `${mb(snap.wire_bytes / seconds)} МБ/с`;
  $('integrity').textContent = snap.integrity_ok ? 'OK' : (snap.counts.frames ? 'Проверить' : 'Ожидание');
  $('frames').textContent = `${snap.counts.frames} кадров · ${snap.counts.missing_frames} пропусков`;
}
function addRow(trial) {
  const tr = document.createElement('tr');
  for (const value of [trial.trial, mb(trial.payload_bytes_per_s), mb(trial.wire_bytes_per_s),
    trial.counts.frames, trial.valid ? 'OK' : `Ошибка: ${trial.error || 'целостность'}`]) {
    const td = document.createElement('td'); td.textContent = String(value); tr.append(td);
  }
  $('rows').append(tr);
}
function interval(decoder, trial, start, previous) {
  const snap = JSON.parse(decoder.snapshot_json());
  const elapsed = (performance.now() - start) / 1000;
  const duration = Math.max(1e-9, elapsed - previous.elapsed_s);
  const payload = snap.payload_bytes - previous.payload_bytes;
  const wire = snap.wire_bytes - previous.wire_bytes;
  return { trial, elapsed_s: elapsed, interval_s: duration, payload_bytes: payload,
    wire_bytes: wire, payload_bytes_per_s: payload / duration, wire_bytes_per_s: wire / duration,
    frames: snap.counts.frames - previous.frames,
    missing_frames: snap.counts.missing_frames - previous.missing_frames,
    partial_interval: duration < 0.9 };
}
async function trialRun(transport, index, opt) {
  const id = nonce();
  const decoder = new BenchDecoder(id);
  const intervals = [];
  let warmupAt = null, start = null, last = { elapsed_s: 0, payload_bytes: 0, wire_bytes: 0, frames: 0, missing_frames: 0 };
  let error = null, timedOut = false;
  let lastReadAt = null, maximumReadGapMs = 0, validationWallMs = 0;
  const watchdog = setTimeout(() => { timedOut = true; void transport.abort(); }, (opt.warmup_s + opt.seconds + 10) * 1000);
  try {
    await transport.write(start_command(id));
    while (!stopRequested) {
      const bytes = await transport.read();
      const now = performance.now();
      if (start !== null && lastReadAt !== null) maximumReadGapMs = Math.max(maximumReadGapMs, now - lastReadAt);
      lastReadAt = now;
      const validationStart = performance.now();
      decoder.feed(bytes);
      if (start !== null) validationWallMs += performance.now() - validationStart;
      if (warmupAt === null && decoder.warmup_frames() > 0) warmupAt = now;
      if (start === null) {
        if (warmupAt !== null && now - warmupAt >= opt.warmup_s * 1000) {
          decoder.begin(); start = performance.now();
          status(`Прогон ${index}: измерение`, `Прогрев завершён; найдено ${decoder.warmup_frames()} кадров нужного сеанса.`);
        }
        continue;
      }
      if (now - start >= (intervals.length + 1) * 1000) {
        const row = interval(decoder, index, start, last);
        intervals.push(row);
        const snap = JSON.parse(decoder.snapshot_json());
        last = { elapsed_s: row.elapsed_s, payload_bytes: snap.payload_bytes,
          wire_bytes: snap.wire_bytes, frames: snap.counts.frames, missing_frames: snap.counts.missing_frames };
        updateLive(snap, row.elapsed_s);
      }
      if (now - start >= opt.seconds * 1000) break;
    }
  } catch (e) { error = String(e); }
  finally { clearTimeout(watchdog); decoder.end(); }
  if (timedOut) error = 'Тайм-аут чтения';
  if (stopRequested) error = 'Остановлено пользователем';
  const snap = JSON.parse(decoder.snapshot_json());
  const elapsed = start === null ? 0 : (performance.now() - start) / 1000;
  if (!error && elapsed < opt.seconds) error = 'Недостаточная длительность';
  const tail = start === null ? null : interval(decoder, index, start, last);
  if (tail && tail.interval_s > 0.001) intervals.push(tail);
  const complete = !error && elapsed >= opt.seconds;
  const fullRates = intervals.filter(x => !x.partial_interval).map(x => x.payload_bytes_per_s);
  const trial = {
    trial: index, stream_id: id, elapsed_s: elapsed, complete,
    integrity_ok: snap.integrity_ok, error,
    counts: snap.counts, device: snap.device,
    payload_bytes_per_s: elapsed > 0 ? snap.payload_bytes / elapsed : 0,
    wire_bytes_per_s: elapsed > 0 ? snap.wire_bytes / elapsed : 0,
    header_errors: snap.header_errors, payload_errors: snap.payload_errors,
    discarded_bytes: snap.discarded_bytes, trailing_partial_bytes: snap.trailing_partial_bytes,
    read_calls: snap.read_calls, device_would_block_delta: snap.device_would_block_delta,
    device_write_calls_delta: snap.device_write_calls_delta,
    device_max_poll_gap_us: snap.device_max_poll_gap_us,
    device_payload_progress_bytes_per_s: snap.device_payload_progress_bytes_per_s,
    maximum_read_gap_ms: maximumReadGapMs,
    validation_wall_fraction: elapsed > 0 ? validationWallMs / (elapsed * 1000) : 0,
    minimum_full_interval_payload_bytes_per_s: fullRates.length ? Math.min(...fullRates) : null,
    intervals, valid: complete && snap.integrity_ok,
  };
  decoder.free();
  return trial;
}
async function run() {
  if (activeTransport) return;
  let opt;
  try { opt = options(); } catch (e) { status('Ошибка', String(e)); return; }
  stopRequested = false; busy(true); $('rows').replaceChildren(); result = null;
  for (const id of ['save-json', 'save-csv', 'save-svg']) $(id).disabled = true;
  try {
    // Оба диалога выбора вызываются непосредственно из обработчика кнопки.
    const mode = $('transport').value;
    if (mode === 'serial') {
      const port = await navigator.serial.requestPort();
      activeTransport = new SerialTransport(port);
    } else {
      const device = await navigator.usb.requestDevice({ filters: [{ vendorId: 0x1209, productId: 0x0002 }] });
      activeTransport = new UsbTransport(device, stop_command(), opt.transfer_in_bytes);
    }
    await activeTransport.open();
    result = { schema: 'eadc-usb-browser-bench-v1', captured_at: new Date().toISOString(),
      transport: mode === 'serial' ? 'WebSerial CDC' : 'WebUSB vendor bulk', options: opt, build, browser: navigator.userAgent,
      device_info: activeTransport.details(), source: 'RP2040 prefilled synthetic SRAM; no ADC/DSP/GUI',
      limits: 'Browser API bytes, not USB tokens or absolute USB line limit', trials: [] };
    for (let i = 1; i <= opt.repeat && !stopRequested; i++) {
      status(`Прогон ${i}: прогрев`);
      const trial = await trialRun(activeTransport, i, opt);
      result.trials.push(trial); addRow(trial);
      if (!trial.valid) break;
    }
    status('Готово', `${result.trials.filter(t => t.valid).length}/${opt.repeat} валидных прогонов. Сохрани результаты для сравнения.`);
  } catch (e) {
    status('Ошибка', e.name === 'NotFoundError' ? 'Порт не выбран.' : String(e));
  } finally {
    if (activeTransport) {
      try { await activeTransport.close(); } catch (e) { status('Ошибка закрытия', String(e)); }
      activeTransport = null;
    }
    busy(false);
    if (result?.trials.length) for (const id of ['save-json', 'save-csv', 'save-svg']) $(id).disabled = false;
  }
}
function download(name, text, type) {
  const url = URL.createObjectURL(new Blob([text], { type }));
  const a = document.createElement('a'); a.href = url; a.download = name; a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
function csv() {
  const rows = ['trial,elapsed_s,payload_bytes_per_s,wire_bytes_per_s,frames,missing_frames,header_errors,payload_errors,valid'];
  for (const t of result.trials) rows.push([t.trial,t.elapsed_s,t.payload_bytes_per_s,t.wire_bytes_per_s,
    t.counts.frames,t.counts.missing_frames,t.header_errors,t.payload_errors,t.valid].join(','));
  return `${rows.join('\n')}\n`;
}
$('transport').onchange = () => {
  busy(false);
  $('message').textContent = $('transport').value === 'serial'
    ? 'Прошивка EADC USB CDC Bench (TX128), порт /dev/ttyACM*.'
    : 'Прошивка EADC USB Bulk Bench, vendor bulk без /dev/ttyACM*.';
};
$('start').onclick = () => void run();
$('stop').onclick = () => { stopRequested = true; void activeTransport?.abort(); };
const prefix = () => result.transport.startsWith('WebUSB') ? `webusb-r${result.options.transfer_in_bytes}` : 'webserial';
$('save-json').onclick = () => download(`eadc-usb-${prefix()}-${Date.now()}.json`, JSON.stringify(result, null, 2), 'application/json');
$('save-csv').onclick = () => download(`eadc-usb-${prefix()}-${Date.now()}.csv`, csv(), 'text/csv');
$('save-svg').onclick = () => {
  const payload = [], wire = [];
  for (const trial of result.trials) for (const row of trial.intervals.filter(x => !x.partial_interval)) {
    payload.push(row.payload_bytes_per_s); wire.push(row.wire_bytes_per_s);
  }
  download(`eadc-usb-${prefix()}-${Date.now()}.svg`, render_svg(payload, wire), 'image/svg+xml');
};
try {
  await init();
  build = await fetch('./build.json').then(r => r.json());
  $('build').textContent = `Сборка ${build.commit.slice(0, 8)}${build.dirty ? ' + dirty' : ''} · ${build.rustc}`;
  status('Готов', 'WebSerial: EADC USB CDC Bench. WebUSB: EADC USB Bulk Bench.');
  busy(false);
} catch (e) { status('Ошибка загрузки', String(e)); }
