export class UsbTransport {
  constructor(device, stopBytes, transferInBytes) {
    this.device = device;
    this.stopBytes = stopBytes;
    this.transferInBytes = transferInBytes;
    this.opened = false;
    this.claimed = false;
  }
  async open() {
    await this.device.open();
    this.opened = true;
    if (!this.device.configuration) await this.device.selectConfiguration(1);
    const iface = this.device.configuration.interfaces.find(i => i.alternates.some(a =>
      a.interfaceClass === 0xff && a.endpoints.some(e => e.type === 'bulk' && e.direction === 'in') &&
      a.endpoints.some(e => e.type === 'bulk' && e.direction === 'out')));
    if (!iface) throw new Error('В устройстве нет vendor bulk-интерфейса с IN и OUT');
    this.interfaceNumber = iface.interfaceNumber;
    await this.device.claimInterface(this.interfaceNumber);
    this.claimed = true;
    const alternate = iface.alternates.find(a => a.interfaceClass === 0xff &&
      a.endpoints.some(e => e.type === 'bulk' && e.direction === 'in') &&
      a.endpoints.some(e => e.type === 'bulk' && e.direction === 'out'));
    this.inEndpoint = alternate.endpoints.find(e => e.type === 'bulk' && e.direction === 'in').endpointNumber;
    this.outEndpoint = alternate.endpoints.find(e => e.type === 'bulk' && e.direction === 'out').endpointNumber;
  }
  async read() {
    const result = await this.device.transferIn(this.inEndpoint, this.transferInBytes);
    if (result.status !== 'ok' || !result.data) throw new Error(`USB IN: ${result.status}`);
    return new Uint8Array(result.data.buffer, result.data.byteOffset, result.data.byteLength);
  }
  async write(bytes) {
    const result = await this.device.transferOut(this.outEndpoint, bytes);
    if (result.status !== 'ok' || result.bytesWritten !== bytes.length) throw new Error(`USB OUT: ${result.status}`);
  }
  async abort() {
    if (!this.opened) return;
    this.opened = false;
    this.claimed = false;
    await this.device.close();
  }
  async close() {
    if (!this.opened) return;
    try { if (this.claimed) await this.write(this.stopBytes); }
    finally { await this.abort(); }
  }
  details() {
    return { vendor_id: this.device.vendorId, product_id: this.device.productId,
      manufacturer: this.device.manufacturerName, product: this.device.productName,
      serial: this.device.serialNumber, interface_number: this.interfaceNumber,
      in_endpoint: this.inEndpoint, out_endpoint: this.outEndpoint, transfer_in_bytes: this.transferInBytes };
  }
}
