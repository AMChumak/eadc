import init, { Session } from './pkg/eadc_analyzer.js';

const ready = init();
let session, reader, ticker, demoTicker, active = false, snapshotInFlight = false;
let visualization = true;
const fields = [
  'elapsed_s', 'bytes_per_s', 'samples_per_s', 'average_samples_per_s', 'average_bytes_per_s', 'frames', 'samples', 'bytes',
  'missing_samples', 'missing_frames', 'discontinuities', 'mode_changes', 'duplicates', 'rejected',
  'discarded_bytes', 'mean', 'stddev', 'peak_to_peak', 'interval_samples',
  'recording_mean', 'recording_stddev', 'recording_peak_to_peak',
  'mode_samples', 'mode_mean', 'mode_stddev', 'mode_peak_to_peak', 'source',
  'nominal_rate', 'sample_format_version', 'protocol_version', 'device_dropped', 'adc_overflows', 'flags', 'queue_high_water',
  'max_processing_us', 'peak_processing_us', 'service_previous_us', 'service_peak_us', 'peak_observed_service_us',
];

function snapshot(force = false) {
  if (!session || (snapshotInFlight && !force)) return;
  const report = session.report(performance.now());
  const metrics = Object.fromEntries(fields.map(key => [key, report[key]]));
  report.free();
  const envelope = visualization ? session.envelope(1000) : new Uint16Array();
  const histogram = visualization ? session.histogram() : new Uint32Array();
  snapshotInFlight = true;
  postMessage({ type: 'snapshot', metrics, envelope, histogram }, [envelope.buffer, histogram.buffer]);
}

async function stop() {
  active = false;
  clearInterval(ticker);
  clearInterval(demoTicker);
  if (reader) {
    try { await reader.cancel(); } catch { /* unplug may already have errored the stream */ }
  } else {
    snapshot(true);
    postMessage({ type: 'stopped' });
  }
}

onmessage = async ({ data }) => {
  try {
    await ready;
    if (data.type === 'ack') { snapshotInFlight = false; return; }
    if (data.type === 'visualization') { visualization = data.enabled; return; }
    if (data.type === 'stop') { await stop(); return; }
    if (data.type !== 'start' || active) return;
    session = new Session(performance.now());
    visualization = data.visualization;
    active = true;
    ticker = setInterval(snapshot, 100);
    postMessage({ type: 'started' });
    if (data.demo) {
      demoTicker = setInterval(() => session.demo_tick(performance.now()), 10);
    } else {
      reader = data.stream.getReader();
      try {
        while (active) {
          const { value, done } = await reader.read();
          if (done) break;
          session.feed(value);
        }
      } finally {
        reader.releaseLock();
        reader = undefined;
        active = false;
        clearInterval(ticker);
        snapshot(true);
        postMessage({ type: 'stopped' });
      }
    }
  } catch (error) {
    active = false;
    clearInterval(ticker);
    clearInterval(demoTicker);
    if (data.stream && !reader && !data.stream.locked) {
      try { await data.stream.cancel(); } catch { /* release port on startup error */ }
    }
    postMessage({ type: 'error', message: String(error) });
  }
};
