// Optional integration test: build apps/usb-bench-web/dist, then
// EADC_PLAYWRIGHT_MODULE=/tmp/eadc-browser/node_modules/playwright node scripts/usb-web-smoke.cjs
const { chromium } = require(process.env.EADC_PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

(async () => {
  const browser = await chromium.launch({ headless: true });
  try {
    const page = await browser.newPage({ acceptDownloads: true });
    const errors = [];
    page.on('pageerror', e => errors.push(String(e)));
    const dist = path.resolve(__dirname, '../apps/usb-bench-web/dist');
    await page.route('http://127.0.0.1:8081/**', route => {
      const name = new URL(route.request().url()).pathname.replace(/^\//, '') || 'index.html';
      const file = path.resolve(dist, name);
      if (!file.startsWith(`${dist}${path.sep}`)) return route.abort();
      const mime = file.endsWith('.wasm') ? 'application/wasm' : file.endsWith('.js') ? 'text/javascript'
        : file.endsWith('.css') ? 'text/css' : file.endsWith('.json') ? 'application/json' : 'text/html';
      return route.fulfill({ status: 200, contentType: mime, body: fs.readFileSync(file) });
    });
    await page.addInitScript(() => {
      function crc32(bytes) {
        let crc = 0xffffffff;
        for (const byte of bytes) {
          crc ^= byte;
          for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
        }
        return (crc ^ 0xffffffff) >>> 0;
      }
      const payload = new Uint8Array(4096);
      for (let i = 0; i < payload.length; i++) payload[i] = ((i * 73 + 19) ^ (i >> 8)) & 255;
      const payloadCrc = crc32(payload);
      function frame(id, sequence) {
        const bytes = new Uint8Array(4224), v = new DataView(bytes.buffer);
        bytes.set(new TextEncoder().encode('EADCUSB1'));
        v.setUint16(8, 1, true); v.setUint16(10, 128, true); v.setUint32(12, 4096, true);
        v.setUint32(16, id, true); v.setUint32(20, sequence, true);
        v.setBigUint64(24, BigInt(sequence) * 4096n, true);
        v.setBigUint64(32, BigInt(sequence) * 1000n + 1n, true);
        v.setUint32(48, 128, true); v.setUint32(52, 125000000, true);
        v.setUint32(56, payloadCrc, true); v.setUint32(60, 4096, true);
        bytes.set(new TextEncoder().encode('0123456789012345678901234567890123456789'), 64);
        v.setUint16(108, 64, true); v.setUint32(112, 1, true);
        v.setUint32(124, crc32(bytes.subarray(0, 124)), true);
        bytes.set(payload, 128);
        return bytes;
      }
      window.fixtureFrame = frame;
      window.fakePort = {
        signals: [], closed: false, timer: null, controller: null,
        async open() {
          this.closed = false;
          this.readable = new ReadableStream({
            start: controller => { this.controller = controller; },
            cancel: () => { clearInterval(this.timer); },
          });
          this.writable = new WritableStream({ write: bytes => {
            if (bytes.length !== 12 || new TextDecoder().decode(bytes.subarray(0, 8)) !== 'EADCGO1\n') throw Error('Bad START');
            const id = new DataView(bytes.buffer, bytes.byteOffset).getUint32(8, true);
            clearInterval(this.timer);
            let seq = 0;
            this.timer = setInterval(() => {
              const b = frame(id, seq++);
              this.controller.enqueue(b.slice(0, 51));
              this.controller.enqueue(b.slice(51));
            }, 3);
          }});
        },
        getInfo() { return { usbVendorId: 0x1209, usbProductId: 1 }; },
        async setSignals(x) { this.signals.push(x.dataTerminalReady); },
        async close() { clearInterval(this.timer); this.closed = true; },
      };
      Object.defineProperty(navigator, 'serial', { configurable: true, value: {
        requestPort: async () => window.fakePort,
      }});
    });
    await page.goto(process.env.EADC_USB_TEST_URL || 'http://127.0.0.1:8081');
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Готов');
    await page.fill('#warmup', '1');
    await page.fill('#seconds', '1');
    await page.fill('#repeat', '1');
    await page.click('#start');
    await page.waitForFunction(() => document.getElementById('status').textContent === 'Готово', null, { timeout: 10000 });
    assert.match(await page.textContent('#rows'), /OK/);
    const jsonPromise = page.waitForEvent('download');
    await page.click('#save-json');
    const jsonDownload = await jsonPromise;
    let output = '';
    for await (const chunk of await jsonDownload.createReadStream()) output += chunk;
    const result = JSON.parse(output);
    assert.equal(result.schema, 'eadc-usb-browser-bench-v1');
    assert.equal(result.transport, 'WebSerial CDC');
    assert.equal(result.trials.length, 1);
    assert.equal(result.trials[0].valid, true);
    assert(result.trials[0].counts.frames > 10);
    assert.equal(result.trials[0].counts.missing_frames, 0);
    assert.equal(result.trials[0].payload_errors, 0);
    const svgPromise = page.waitForEvent('download');
    await page.click('#save-svg');
    let svg = '';
    for await (const chunk of await (await svgPromise).createReadStream()) svg += chunk;
    assert(svg.startsWith('<svg'));
    assert.equal(await page.evaluate(() => window.fakePort.closed), true);
    assert.deepEqual(await page.evaluate(() => window.fakePort.signals), [true, false]);

    await page.evaluate(() => {
      window.fakeUsb = {
        vendorId: 0x1209, productId: 2, manufacturerName: 'EADC laboratory',
        productName: 'EADC USB Bulk Bench', serialNumber: 'EADC-BULK-001',
        configuration: null, closed: false, claimed: false, stopped: false, queue: [], requestedLengths: [],
        async open() { this.closed = false; },
        async selectConfiguration() { this.configuration = { interfaces: [{ interfaceNumber: 0,
          alternates: [{ interfaceClass: 0xff, endpoints: [
            { type: 'bulk', direction: 'in', endpointNumber: 1 },
            { type: 'bulk', direction: 'out', endpointNumber: 1 },
          ] }] }] }; },
        async claimInterface(n) { if (n !== 0) throw Error('Wrong interface'); this.claimed = true; },
        async transferOut(_ep, bytes) {
          const command = new TextDecoder().decode(bytes.subarray(0, 8));
          if (command === 'EADCGO1\n') {
            this.id = new DataView(bytes.buffer, bytes.byteOffset).getUint32(8, true);
            this.seq = 0; this.stopped = false; this.queue = []; this.requestedLengths = [];
          } else if (command === 'EADCSTOP') this.stopped = true;
          else throw Error('Wrong OUT command');
          return { status: 'ok', bytesWritten: bytes.length };
        },
        async transferIn(_ep, length) {
          this.requestedLengths.push(length);
          await new Promise(resolve => setTimeout(resolve, 3));
          if (!this.queue.length) {
            const bytes = window.fixtureFrame(this.id, this.seq++);
            this.queue.push(bytes.slice(0, 51), bytes.slice(51));
          }
          const bytes = this.queue.shift();
          return { status: 'ok', data: new DataView(bytes.buffer) };
        },
        async close() { this.closed = true; },
      };
      Object.defineProperty(navigator, 'usb', { configurable: true, value: {
        requestDevice: async () => window.fakeUsb,
      }});
    });
    await page.selectOption('#transport', 'usb');
    for (const size of [4096, 131072, 262144]) {
      await page.selectOption('#transfer-in', String(size));
      await page.click('#start');
      await page.waitForFunction(() => document.getElementById('status').textContent === 'Готово', null, { timeout: 10000 });
      const usbPromise = page.waitForEvent('download');
      await page.click('#save-json');
      let usbJson = '';
      for await (const chunk of await (await usbPromise).createReadStream()) usbJson += chunk;
      const usbResult = JSON.parse(usbJson);
      assert.equal(usbResult.transport, 'WebUSB vendor bulk');
      assert.equal(usbResult.options.transfer_in_bytes, size);
      assert.equal(usbResult.device_info.transfer_in_bytes, size);
      assert.equal(usbResult.trials[0].valid, true);
      assert(usbResult.trials[0].counts.frames > 10);
      assert.equal(await page.evaluate(() => window.fakeUsb.claimed), true);
      assert.equal(await page.evaluate(() => window.fakeUsb.stopped), true);
      assert.equal(await page.evaluate(() => window.fakeUsb.closed), true);
      assert.deepEqual(await page.evaluate(() => [...new Set(window.fakeUsb.requestedLengths)]), [size]);
    }
    assert.deepEqual(errors, []);
    console.log('PASS: WebSerial and WebUSB mocks, fragmented frames, CRC/sequence, reports, SVG, close');
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
