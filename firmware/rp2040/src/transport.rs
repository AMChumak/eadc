//! USB owns a packet until ALL bytes have been accepted by the CDC class.
//! WouldBlock retains the byte offset; no waiting inside a USB poll iteration.
use eadc_protocol::Packet;
use rp2040_hal::usb::UsbBus;
use usb_device::UsbError;
use usbd_serial::SerialPort;

pub struct Pending {
    pub packet: &'static mut Packet,
    offset: usize,
}

impl Pending {
    pub fn new(packet: &'static mut Packet) -> Self {
        Self { packet, offset: 0 }
    }

    pub fn step(&mut self, serial: &mut SerialPort<'_, UsbBus>) -> Result<bool, UsbError> {
        let bytes = self.packet.as_bytes();
        // Let CDC accept as much of the remaining frame as its TX buffer can
        // hold. Its internal flush still emits USB packets of at most 64 bytes.
        match serial.write(&bytes[self.offset..]) {
            Ok(n) => self.offset += n,
            Err(UsbError::WouldBlock) => return Ok(false),
            Err(error) => return Err(error),
        }
        Ok(self.offset == bytes.len())
    }
}
