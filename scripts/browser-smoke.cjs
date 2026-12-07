// Optional integration test: build web, serve dist on localhost, then run with
// EADC_PLAYWRIGHT_MODULE=/path/to/node_modules/playwright node scripts/browser-smoke.cjs
const { chromium } = require(process.env.EADC_PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');

(async () => {
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 1100 } });
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    await page.goto(process.env.EADC_TEST_URL || 'http://127.0.0.1:8080');
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Готов к подключению');
    await page.click('#demo');
    await page.waitForFunction(() => Number(document.getElementById('total-samples').textContent.replace(/\D/g, '')) > 100_000);
    assert.match(await page.textContent('#source'), /Синтетический/);
    assert.match(await page.textContent('#peak-to-peak'), /4 кодов/);
    const before = await page.textContent('#total-samples');
    await page.uncheck('#drawing');
    await page.waitForFunction(previous => document.getElementById('total-samples').textContent !== previous, before);
    await page.check('#drawing');
    await page.screenshot({ path: '/tmp/eadc-analyzer-demo.png', fullPage: true });
    await page.click('#stop');
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Приём остановлен');
    const stopped = await page.textContent('#total-samples');
    await page.waitForTimeout(250);
    assert.equal(await page.textContent('#total-samples'), stopped);
    const downloadPromise = page.waitForEvent('download');
    await page.click('#export');
    const download = await downloadPromise;
    const stream = await download.createReadStream();
    let json = '';
    for await (const chunk of stream) json += chunk;
    const result = JSON.parse(json);
    assert.equal(result.schema, 'eadc-measurement-v1');
    assert.equal(result.metrics.source, 1);
    assert(result.metrics.recording_mean > 2047.9 && result.metrics.recording_mean < 2048.1);
    assert(result.metrics.recording_stddev > 1.39 && result.metrics.recording_stddev < 1.44);
    await page.click('#demo');
    await page.waitForFunction(() => document.getElementById('status').textContent.startsWith('Демо'));
    await page.click('#stop');
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Приём остановлен');

    // Test the actual WebSerial adapter/transferable-stream path without a board.
    // The fixture emulates only browser SerialPort methods, not firmware hardware.
    await page.evaluate(() => {
      function frame(sequence) {
        const bytes = new Uint8Array(60);
        const v = new DataView(bytes.buffer);
        bytes.set([69, 65, 68, 67, 1, 0]);
        v.setUint32(8, sequence, true);
        v.setUint32(12, 100000, true);
        v.setBigUint64(16, BigInt(sequence) * 4n, true);
        v.setUint16(40, 4, true);
        for (let i = 0; i < 4; i++) v.setUint16(48 + 2 * i, 2048, true);
        let crc = 0xffffffff;
        for (const byte of bytes.subarray(0, 56)) {
          crc ^= byte;
          for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
        }
        v.setUint32(56, (crc ^ 0xffffffff) >>> 0, true);
        return bytes;
      }
      window.fakePort = {
        signals: [], closed: false,
        async open() {
          this.closed = false;
          let sequence = 0;
          this.readable = new ReadableStream({
            start: controller => {
              this.controller = controller;
              this.timer = setInterval(() => {
                const bytes = frame(sequence++);
                controller.enqueue(bytes.slice(0, 17));
                controller.enqueue(bytes.slice(17));
              }, 5);
            },
            cancel: () => { clearInterval(this.timer); },
          });
        },
        async setSignals(signals) { this.signals.push(signals.dataTerminalReady); },
        async close() {
          clearInterval(this.timer);
          if (this.readable.locked) throw new Error('Readable stream still locked during close');
          this.closed = true;
        },
      };
      Object.defineProperty(navigator, 'serial', { configurable: true, value: {
        requestPort: async () => window.fakePort,
      }});
    });
    await page.click('#connect');
    await page.waitForFunction(() => document.getElementById('source').textContent === 'АЦП RP2040');
    await page.waitForFunction(() => document.getElementById('peak-to-peak').textContent.startsWith('0 '));
    assert.equal(await page.textContent('#errors'), '0 / 0');
    await page.click('#stop');
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Приём остановлен');
    assert.equal(await page.evaluate(() => window.fakePort.closed), true);
    assert.deepEqual(await page.evaluate(() => window.fakePort.signals), [true, false]);
    await page.click('#connect');
    await page.waitForFunction(() => document.getElementById('source').textContent === 'АЦП RP2040');
    await page.evaluate(() => {
      clearInterval(window.fakePort.timer);
      window.fakePort.controller.error(new Error('Simulated unplug'));
    });
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Приём остановлен');
    assert.equal(await page.evaluate(() => window.fakePort.closed), true);
    assert.deepEqual(errors, []);
    console.log('PASS: demo, rendering toggle, final summary/export, restart, WebSerial stream transfer, cancellation and unplug.');
    console.log('Demo snapshot (synthetic only):', JSON.stringify(result.metrics));
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
