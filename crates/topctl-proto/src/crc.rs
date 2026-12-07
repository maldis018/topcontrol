//! CRC-16/MODBUS, as used by the Topping frame format.

/// CRC-16/MODBUS (poly 0xA001 reflected, init 0xFFFF, no final xor).
///
/// In a frame it covers bytes 2..11 (type through the last data byte) and
/// is stored big-endian in bytes 11 and 12.
pub fn crc16_modbus(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in bytes {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_check_value() {
        // The catalog check value for CRC-16/MODBUS.
        assert_eq!(crc16_modbus(b"123456789"), 0x4B37);
    }

    #[test]
    fn matches_a_real_device_frame() {
        // Echo of connectState=1 captured from the device on V1.69.
        let f = [
            0x22, 0x33, 0x20, 0x01, 0x01, 0x11, 0x01, 0x00, 0x00, 0x00, 0x01, 0x7c, 0xbd,
        ];
        assert_eq!(crc16_modbus(&f[2..11]), 0x7cbd);
    }
}
