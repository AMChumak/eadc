// Browser I/O adapter. Analysis never depends on SerialPort or a USB class.
// Future transports expose the same open() -> ReadableStream<Uint8Array>, close().
export class SerialTransport {
  constructor(port) { this.port = port; this.opened = false; }
  async open() {
    await this.port.open({ baudRate: 115200, bufferSize: 65536 });
    this.opened = true;
    // CDC line coding is not a physical UART speed limit on RP2040 native USB.
    await this.port.setSignals({ dataTerminalReady: true });
    // Keep an explicit completion promise on the owning thread. A transferred
    // stream's cancellation reaches its source asynchronously, so the worker's
    // "stopped" message alone does not mean SerialPort.readable is unlocked.
    const bridge = new TransformStream();
    this.pipeCompletion = this.port.readable.pipeTo(bridge.writable).catch(() => {
      // Reader cancellation and unplug both reject pipeTo; the worker receives
      // source errors through bridge.readable and reports them to the UI.
    });
    return bridge.readable;
  }
  async close() {
    if (!this.opened) return;
    await this.pipeCompletion;
    try { await this.port.setSignals({ dataTerminalReady: false }); }
    finally { await this.port.close(); this.opened = false; }
  }
}
