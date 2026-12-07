export class SerialTransport {
  constructor(port) { this.port = port; this.reader = null; this.writer = null; }
  async open() {
    await this.port.open({ baudRate: 115200, bufferSize: 65536 });
    await this.port.setSignals({ dataTerminalReady: true });
    this.reader = this.port.readable.getReader();
    this.writer = this.port.writable.getWriter();
  }
  async read() {
    const { value, done } = await this.reader.read();
    if (done) throw new Error('CDC-порт закрылся');
    return value;
  }
  async write(bytes) { await this.writer.write(bytes); }
  async abort() {
    try { await this.reader?.cancel(); } catch { /* порт мог отключиться */ }
  }
  async close() {
    await this.abort();
    this.reader?.releaseLock();
    this.writer?.releaseLock();
    this.reader = this.writer = null;
    try { await this.port.setSignals({ dataTerminalReady: false }); }
    finally { await this.port.close(); }
  }
  details() { return { ...this.port.getInfo(), line_coding: 115200 }; }
}
