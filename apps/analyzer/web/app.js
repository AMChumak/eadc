import init, { draw_trace, draw_histogram } from './pkg/eadc_analyzer.js';
import { SerialTransport } from './transport.js';

const $ = id => document.getElementById(id);
const number = (v, digits = 0) => Number(v).toLocaleString('ru-RU', { maximumFractionDigits: digits });
let worker, transport, latest, snapshotDirty = false, running = false, stopping = false, finishing = false;
let build = {}, paints = 0, paintWindow = performance.now(), paintCost = 0;
let stopResolve;

function setMessage(text) { $('message').textContent = text; }
function buttons(busy) {
  $('connect').disabled = busy || !('serial' in navigator);
  $('demo').disabled = busy;
  $('stop').disabled = !busy || stopping;
}

function updateMetrics(m) {
  $('sample-rate').textContent = `${number(m.samples_per_s)} отсч./с`;
  const bytesPerSample = m.sample_format_version === 2 ? 1.5 : 2;
  $('payload-rate').textContent = `${number(m.samples_per_s * bytesPerSample / 1e6, 3)} МБ/с отсчётов`;
  $('wire-rate').textContent = `${number(m.bytes_per_s / 1e6, 3)} МБ/с`;
  const hasData = m.interval_samples > 0;
  $('mean').textContent = hasData ? `${number(m.mean, 3)} код` : 'Нет данных';
  $('stddev').textContent = hasData ? `${number(m.stddev, 3)} кода` : '—';
  $('peak-to-peak').textContent = hasData ? `${number(m.peak_to_peak)} кодов` : '—';
  const ref = Number($('vref').value);
  const validRef = Number.isFinite(ref) && ref > 0 && ref <= 5 && hasData;
  $('mean-volts').textContent = validRef ? `≈ ${number(m.mean * ref / 4096, 5)} В по заданному Vref` : 'Задай корректное Vref для оценки напряжения';
  $('stddev-volts').textContent = validRef ? `σ ≈ ${number(m.stddev * ref / 4096 * 1000, 3)} мВ` : '—';
  const values = {
    'total-samples': number(m.samples), 'total-frames': number(m.frames),
    'missing-samples': number(m.missing_samples), 'missing-frames': number(m.missing_frames),
    errors: `${number(m.rejected)} / ${number(m.duplicates)}`,
    discontinuities: number(m.discontinuities),
    'mode-changes': number(m.mode_changes),
    'mode-samples': number(m.mode_samples),
    source: m.source === 0 ? 'АЦП RP2040' : m.source === 1 ? 'Синтетический (демо)' : 'Ожидание данных',
    'nominal-rate': `${number(m.nominal_rate)} отсч./с`,
    'sample-format': m.sample_format_version === 2 ? '12 бит, упаковка по 2 отсчёта' : m.sample_format_version === 1 ? '16 бит на отсчёт' : '—',
    strategy: ({ 0: 'Проходная', 256: 'Скользящее среднее, 16 отсчётов',
      512: 'EMA, α = 1/4', 768: 'EMA, α = 1/16' })[m.flags & 0xff00] ?? 'Неизвестный режим',
    architecture: (m.flags & 2) ? 'Core 1: АЦП · Core 0: обработка и USB' : 'Core 1: АЦП и обработка · Core 0: USB',
    'adc-overflows': number(m.adc_overflows), 'device-dropped': number(m.device_dropped),
    processing: `${m.queue_high_water} блоков / ≤ ${m.max_processing_us} мкс`,
    service: m.protocol_version >= 3
      ? `${number(m.peak_observed_service_us)} мкс в замере / 1 024 мкс · стратегия ≤ ${number(m.peak_processing_us)} мкс`
      : 'Нет телеметрии в прошивке',
    elapsed: `${number(m.elapsed_s, 1)} с`,
  };
  for (const [id, value] of Object.entries(values)) $(id).textContent = value;
  $('export').disabled = m.samples === 0;
  if (m.flags & 1) setMessage('Обнаружено переполнение FIFO: точное число потерянных отсчётов неизвестно, временная шкала нарушена.');
}

async function finish() {
  if (finishing || (!running && !transport)) return;
  finishing = true;
  running = false;
  stopping = true;
  buttons(true);
  if (transport) {
    try { await transport.close(); }
    catch (error) { setMessage(`Порт завершён с ошибкой: ${error}`); }
    transport = undefined;
  }
  worker?.terminate();
  worker = undefined;
  stopping = false;
  finishing = false;
  buttons(false);
  $('status').textContent = 'Приём остановлен';
  if (latest) {
    const m = latest.metrics;
    updateMetrics({ ...m, mean: m.mode_mean, stddev: m.mode_stddev,
      peak_to_peak: m.mode_peak_to_peak, interval_samples: m.mode_samples,
      samples_per_s: m.average_samples_per_s, bytes_per_s: m.average_bytes_per_s });
    $('plot-caption').textContent = 'Приём остановлен. Уровень и разброс: с последней смены фильтра; скорость: за весь замер. Графики: последние отсчёты.';
  }
  stopResolve?.(); stopResolve = undefined;
}

async function start(demo) {
  if (running || stopping) return;
  running = true;
  buttons(true);
  $('status').textContent = demo ? 'Демо · синтетический источник' : 'Подключение…';
  latest = undefined;
  $('export').disabled = true;
  let stream;
  try {
    if (!demo) {
      // requestPort is called directly from the click handler's activation.
      const port = await navigator.serial.requestPort();
      transport = new SerialTransport(port);
      stream = await transport.open();
    }
    worker = new Worker('./worker.js', { type: 'module' });
    worker.onmessage = ({ data }) => {
      if (data.type === 'started') {
        $('status').textContent = demo ? 'Демо · синтетический источник' : 'Приём · WebSerial';
        setMessage(demo ? 'Синтетический постоянный уровень с небольшим шумом. Это проверка приложения, не измерение платы.' : 'Приём сырых отсчётов АЦП. Статистика учитывает все принятые корректные отсчёты.');
      } else if (data.type === 'snapshot') {
        latest = data;
        snapshotDirty = true;
        updateMetrics(data.metrics);
        worker?.postMessage({ type: 'ack' });
      } else if (data.type === 'error') {
        setMessage(`Ошибка приёма: ${data.message}`);
        void finish();
      } else if (data.type === 'stopped') {
        void finish();
      }
    };
    worker.onerror = event => { setMessage(`Ошибка анализатора: ${event.message}`); void finish(); };
    const message = { type: 'start', demo, stream, visualization: $('drawing').checked };
    worker.postMessage(message, stream ? [stream] : []);
  } catch (error) {
    // If transfer failed, cancel the still-owned stream before closing the port.
    if (stream && !stream.locked) { try { await stream.cancel(); } catch { /* disconnected */ } }
    setMessage(error.name === 'NotFoundError' ? 'Порт не выбран.' : `Не удалось подключиться: ${error}`);
    await finish();
  }
}

$('connect').onclick = () => void start(false);
$('demo').onclick = () => void start(true);
$('stop').onclick = async () => {
  if (!worker || stopping) return;
  stopping = true;
  buttons(true);
  const stopped = new Promise(resolve => { stopResolve = resolve; });
  worker.postMessage({ type: 'stop' });
  await stopped;
};
$('drawing').onchange = () => {
  worker?.postMessage({ type: 'visualization', enabled: $('drawing').checked });
  $('plot-caption').textContent = $('drawing').checked
    ? 'Графики: до 16 384 последних отсчётов. Статистика сверху: за последний интервал обновления.'
    : 'Отрисовка отключена. Приём, проверка потерь и статистика продолжаются.';
};
$('auto-scale').onchange = () => { snapshotDirty = true; };
$('vref').oninput = () => { if (latest) updateMetrics(latest.metrics); };
$('export').onclick = () => {
  if (!latest) return;
  const result = {
    schema: 'eadc-measurement-v1', captured_at: new Date().toISOString(),
    build, browser: navigator.userAgent, vref_assumed: Number($('vref').value),
    drawing: $('drawing').checked, auto_scale: $('auto-scale').checked,
    metrics: latest.metrics,
    note: 'recording_* относится ко всему приёму, mode_* — к текущему фильтру с последней смены, mean/stddev — к последнему интервалу. Настройки генератора и проводки записывать отдельно.',
  };
  const link = document.createElement('a');
  const url = URL.createObjectURL(new Blob([JSON.stringify(result, null, 2)], { type: 'application/json' }));
  link.href = url;
  link.download = `eadc-${Date.now()}.json`;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
};

function paint(now) {
  if (latest && snapshotDirty && $('drawing').checked) {
    const start = performance.now();
    draw_trace($('trace'), latest.envelope, $('auto-scale').checked);
    draw_histogram($('histogram'), latest.histogram);
    paintCost += performance.now() - start;
    snapshotDirty = false;
    paints += 1;
  }
  if (now - paintWindow >= 1000) {
    $('render-performance').textContent = `${number(paints * 1000 / (now - paintWindow), 1)} fps · ${number(paints ? paintCost / paints : 0, 2)} мс/отрисовку`;
    paints = 0; paintCost = 0; paintWindow = now;
  }
  requestAnimationFrame(paint);
}

try {
  await init();
  build = await fetch('./build.json', { cache: 'no-store' }).then(response => response.json());
  $('build').textContent = `Сборка ${build.commit.slice(0, 8)}${build.dirty ? ' + незакоммиченные изменения' : ''} · ${build.rustc}`;
  $('status').textContent = 'Готов к подключению';
  buttons(false);
  if (!('serial' in navigator)) setMessage('WebSerial недоступен в этом браузере. Демо работает без него; для платы открой приложение в браузере с поддержкой WebSerial.');
  draw_trace($('trace'), new Uint16Array(), true);
  draw_histogram($('histogram'), new Uint32Array());
  requestAnimationFrame(paint);
} catch (error) {
  $('status').textContent = 'Ошибка загрузки';
  setMessage(`Не удалось загрузить анализатор: ${error}. Собери приложение и открой через HTTP на localhost.`);
}
