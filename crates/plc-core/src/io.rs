//! Target devices and their GPIO-to-process-image configuration.

use crate::address::{Address, Area, Width};
use serde::{Deserialize, Serialize};

/// First byte of analog inputs/outputs in the process image (as on S7-1200 signal boards).
pub const ANALOG_START_BYTE: u32 = 64;
/// First byte of encoder and stepper channels, 8 bytes each.
pub const FAST_START_BYTE: u32 = 128;
/// Most encoder and stepper channels (matches the runtimes).
pub const MAX_FAST: usize = 15;
/// Most NeoPixel strings on a Pico (one on a Pi, on SPI0 MOSI).
pub const MAX_LED_STRINGS: usize = 4;
/// Most words in a serial telegram.
pub const MAX_SERIAL_WORDS: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Device {
    RaspberryPi4,
    RaspberryPi5,
    RaspberryPiZero2W,
    Pico,
    PicoW,
    Pico2,
    Pico2W,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// Linux single-board computer: runtime runs as a Linux process.
    RaspberryPi,
    /// RP2040/RP2350 microcontroller: runtime is firmware.
    Pico,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinInfo {
    pub gpio: u8,
    /// Physical pin on the board header, if the GPIO is broken out.
    pub header_pin: Option<u8>,
    pub analog_in: bool,
    pub hw_pwm: bool,
    /// Can drive a NeoPixel string (any Pico pin; SPI0 MOSI on a Pi).
    pub led_string: bool,
    /// Can be the TX pin of a serial port: (UART number, RX GPIO).
    pub uart: Option<(u8, u8)>,
    /// Extra description, e.g. "onboard LED", "ADC0", "I2C1 SDA".
    pub note: &'static str,
}

impl Device {
    pub const ALL: [Device; 7] = [
        Device::RaspberryPi4,
        Device::RaspberryPi5,
        Device::RaspberryPiZero2W,
        Device::Pico,
        Device::PicoW,
        Device::Pico2,
        Device::Pico2W,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Device::RaspberryPi4 => "Raspberry Pi 4",
            Device::RaspberryPi5 => "Raspberry Pi 5",
            Device::RaspberryPiZero2W => "Raspberry Pi Zero 2 W",
            Device::Pico => "Raspberry Pi Pico (RP2040)",
            Device::PicoW => "Raspberry Pi Pico W (RP2040)",
            Device::Pico2 => "Raspberry Pi Pico 2 (RP2350)",
            Device::Pico2W => "Raspberry Pi Pico 2 W (RP2350)",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Device::RaspberryPi4 | Device::RaspberryPi5 | Device::RaspberryPiZero2W => Family::RaspberryPi,
            _ => Family::Pico,
        }
    }

    /// The GPIOs a program may use on this device.
    pub fn pins(self) -> Vec<PinInfo> {
        match self.family() {
            Family::RaspberryPi => PI_HEADER
                .iter()
                .map(|&(gpio, header, note)| PinInfo {
                    gpio,
                    header_pin: Some(header),
                    analog_in: false,
                    hw_pwm: matches!(gpio, 12 | 13 | 18 | 19),
                    led_string: gpio == 10,
                    uart: (gpio == 14).then_some((0, 15)),
                    note,
                })
                .collect(),
            Family::Pico => {
                let mut v: Vec<PinInfo> = PICO_HEADER
                    .iter()
                    .map(|&(gpio, header)| PinInfo {
                        gpio,
                        header_pin: Some(header),
                        analog_in: matches!(gpio, 26..=28),
                        hw_pwm: true,
                        led_string: true,
                        // UART0 TX on GPIO0, 12 and 16, UART1 TX on GPIO4, 8 and 20; RX on the next pin.
                        uart: match gpio {
                            0 | 12 | 16 => Some((0, gpio + 1)),
                            4 | 8 | 20 => Some((1, gpio + 1)),
                            _ => None,
                        },
                        note: match gpio {
                            26 => "ADC0",
                            27 => "ADC1",
                            28 => "ADC2",
                            _ => "",
                        },
                    })
                    .collect();
                // On the non-W boards GPIO25 drives the onboard LED. On W boards the LED
                // hangs off the wireless chip and is not a plain GPIO.
                if matches!(self, Device::Pico | Device::Pico2) {
                    v.push(PinInfo { gpio: 25, header_pin: None, analog_in: false, hw_pwm: true, led_string: false, uart: None, note: "onboard LED" });
                }
                v
            }
        }
    }

    /// Whether the device can be on a network (for the web server).
    pub fn has_network(self) -> bool {
        self.family() == Family::RaspberryPi || self.has_wifi_chip()
    }

    /// A Pico with the CYW43 Wi-Fi chip: the firmware joins a Wi-Fi network itself.
    pub fn has_wifi_chip(self) -> bool {
        matches!(self, Device::PicoW | Device::Pico2W)
    }

    pub fn pin(self, gpio: u8) -> Option<PinInfo> {
        self.pins().into_iter().find(|p| p.gpio == gpio)
    }
}

/// (BCM GPIO, physical header pin, note) for the 40-pin header. GPIO0/1 are reserved
/// for the HAT ID EEPROM and left out.
const PI_HEADER: [(u8, u8, &str); 26] = [
    (2, 3, "I2C1 SDA"),
    (3, 5, "I2C1 SCL"),
    (4, 7, ""),
    (5, 29, ""),
    (6, 31, ""),
    (7, 26, "SPI0 CE1"),
    (8, 24, "SPI0 CE0"),
    (9, 21, "SPI0 MISO"),
    (10, 19, "SPI0 MOSI"),
    (11, 23, "SPI0 SCLK"),
    (12, 32, "PWM0"),
    (13, 33, "PWM1"),
    (14, 8, "UART TX"),
    (15, 10, "UART RX"),
    (16, 36, ""),
    (17, 11, ""),
    (18, 12, "PWM0"),
    (19, 35, "PWM1"),
    (20, 38, ""),
    (21, 40, ""),
    (22, 15, ""),
    (23, 16, ""),
    (24, 18, ""),
    (25, 22, ""),
    (26, 37, ""),
    (27, 13, ""),
];

/// (GPIO, physical header pin) for the Pico's 40-pin edge.
const PICO_HEADER: [(u8, u8); 26] = [
    (0, 1),
    (1, 2),
    (2, 4),
    (3, 5),
    (4, 6),
    (5, 7),
    (6, 9),
    (7, 10),
    (8, 11),
    (9, 12),
    (10, 14),
    (11, 15),
    (12, 16),
    (13, 17),
    (14, 19),
    (15, 20),
    (16, 21),
    (17, 22),
    (18, 24),
    (19, 25),
    (20, 26),
    (21, 27),
    (22, 29),
    (26, 31),
    (27, 32),
    (28, 34),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Pull {
    #[default]
    None,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IoMode {
    DigitalIn { pull: Pull, inverted: bool },
    DigitalOut,
    /// 12-bit ADC, scaled to 0..27648 like an S7 analog input.
    AnalogIn,
    /// Duty cycle 0..27648 written to a word.
    PwmOut { freq_hz: u32 },
    /// Hobby servo: 50 Hz pulses whose width in µs is written to a word (0 = no pulses).
    ServoOut,
    /// Quadrature encoder, A on this pin and B on `b`: its count is read into a DInt.
    Encoder { b: u8 },
    /// Stepper driver, STEP on this pin and DIR on `dir`: a target position and a
    /// speed (DInt outputs), and the position reached (DInt input).
    Stepper { dir: u8 },
    /// NeoPixel (WS2812) LED string: driven by the TPO_NeoPixel whose Pin is this GPIO.
    NeoPixel,
    /// Serial port (UART), TX on this pin and RX on `rx`: telegrams of the TPO_Serial
    /// whose Pin is this GPIO.
    Serial { rx: u8 },
}

impl IoMode {
    pub fn label(&self) -> &'static str {
        match self {
            IoMode::DigitalIn { .. } => "Digital input",
            IoMode::DigitalOut => "Digital output",
            IoMode::AnalogIn => "Analog input",
            IoMode::PwmOut { .. } => "PWM output",
            IoMode::ServoOut => "Servo output",
            IoMode::Encoder { .. } => "Encoder (A/B)",
            IoMode::Stepper { .. } => "Stepper (STEP/DIR)",
            IoMode::NeoPixel => "NeoPixel LEDs",
            IoMode::Serial { .. } => "Serial port (TX/RX)",
        }
    }

    /// The second pin of a two-pin mode, and what it is called.
    pub fn second_pin(&self) -> Option<(u8, &'static str)> {
        match *self {
            IoMode::Encoder { b } => Some((b, "B")),
            IoMode::Stepper { dir } => Some((dir, "DIR")),
            IoMode::Serial { rx } => Some((rx, "RX")),
            _ => None,
        }
    }

    /// The second pin, when the user picks it (a serial port's RX is fixed).
    pub fn second_pin_mut(&mut self) -> Option<&mut u8> {
        match self {
            IoMode::Encoder { b } => Some(b),
            IoMode::Stepper { dir } => Some(dir),
            _ => None,
        }
    }

    /// Whether `pin` can work in this mode.
    pub fn supported_by(&self, pin: &PinInfo) -> bool {
        match self {
            IoMode::AnalogIn => pin.analog_in,
            IoMode::DigitalIn { .. } | IoMode::Encoder { .. } => pin.note != "onboard LED",
            IoMode::DigitalOut | IoMode::Stepper { .. } => true,
            // Linux can do software PWM on any pin, but the IDE only offers hardware PWM.
            IoMode::PwmOut { .. } | IoMode::ServoOut => pin.hw_pwm,
            IoMode::NeoPixel => pin.led_string,
            IoMode::Serial { .. } => pin.uart.is_some(),
        }
    }
}

/// One configured GPIO and the process-image address it is mapped to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IoChannel {
    pub gpio: u8,
    pub mode: IoMode,
    /// Assigned by [`assign_addresses`].
    pub address: String,
    #[serde(default)]
    pub comment: String,
}

impl IoChannel {
    pub fn new(gpio: u8, mode: IoMode) -> Self {
        IoChannel { gpio, mode, address: String::new(), comment: String::new() }
    }

    /// Every address the channel uses, with what it holds and its PLC type. Most
    /// channels have one; a stepper has its target, speed and position.
    pub fn addresses(&self) -> Vec<(String, &'static str, &'static str)> {
        let ty = match self.mode {
            IoMode::DigitalIn { .. } | IoMode::DigitalOut => "Bool",
            IoMode::AnalogIn | IoMode::PwmOut { .. } | IoMode::ServoOut => "Int",
            IoMode::Encoder { .. } | IoMode::Stepper { .. } => "DInt",
            IoMode::NeoPixel | IoMode::Serial { .. } => return Vec::new(),
        };
        let mut v = vec![(self.address.clone(), "", ty)];
        if let IoMode::Stepper { .. } = self.mode
            && let Ok(a) = self.address.parse::<Address>()
        {
            v[0].1 = "target";
            v.push((Address { area: Area::Q, byte: a.byte + 4, width: Width::DWord }.to_string(), "speed", ty));
            v.push((Address { area: Area::I, byte: a.byte, width: Width::DWord }.to_string(), "pos", ty));
        }
        v
    }
}

/// Sorts channels by GPIO and gives each one a process-image address: digital inputs
/// `%I0.0, %I0.1, ...`, digital outputs `%Q0.0, ...`, analog inputs `%IW64, %IW66, ...`
/// PWM and servo outputs `%QW64, %QW66, ...`, encoders `%ID128, %ID136, ...` and
/// steppers `%QD128` (target; speed at `%QD132`, position at `%ID128`), sharing the
/// 8-byte slots from 128 with the encoders.
pub fn assign_addresses(channels: &mut [IoChannel]) {
    channels.sort_by_key(|c| c.gpio);
    let (mut di, mut dq, mut ai, mut aq, mut fast) = (0u32, 0u32, 0u32, 0u32, 0u32);
    for c in channels {
        let addr = match c.mode {
            IoMode::DigitalIn { .. } => {
                di += 1;
                Address::bit(Area::I, (di - 1) / 8, ((di - 1) % 8) as u8)
            }
            IoMode::DigitalOut => {
                dq += 1;
                Address::bit(Area::Q, (dq - 1) / 8, ((dq - 1) % 8) as u8)
            }
            IoMode::AnalogIn => {
                ai += 1;
                Address::word(Area::I, ANALOG_START_BYTE + 2 * (ai - 1))
            }
            IoMode::PwmOut { .. } | IoMode::ServoOut => {
                aq += 1;
                Address::word(Area::Q, ANALOG_START_BYTE + 2 * (aq - 1))
            }
            // No process image: the LEDs are set through their TPO_NeoPixel, the
            // telegrams go through their TPO_Serial.
            IoMode::NeoPixel | IoMode::Serial { .. } => {
                c.address = String::new();
                continue;
            }
            IoMode::Encoder { .. } | IoMode::Stepper { .. } => {
                fast += 1;
                let area = if matches!(c.mode, IoMode::Encoder { .. }) { Area::I } else { Area::Q };
                Address { area, byte: FAST_START_BYTE + 8 * (fast - 1), width: Width::DWord }
            }
        };
        c.address = addr.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_tables() {
        assert_eq!(Device::RaspberryPi4.pins().len(), 26);
        assert_eq!(Device::Pico.pins().len(), 27); // 26 + onboard LED
        assert_eq!(Device::PicoW.pins().len(), 26);
        assert!(Device::Pico.pin(26).unwrap().analog_in);
        assert!(!Device::RaspberryPi5.pins().iter().any(|p| p.analog_in));
        assert_eq!(Device::RaspberryPi4.pin(17).unwrap().header_pin, Some(11));
    }

    #[test]
    fn serial_pins() {
        assert_eq!(Device::RaspberryPi4.pin(14).unwrap().uart, Some((0, 15)));
        assert_eq!(Device::Pico.pin(8).unwrap().uart, Some((1, 9)));
        assert_eq!(Device::Pico.pin(1).unwrap().uart, None);
        assert!(IoMode::Serial { rx: 1 }.supported_by(&Device::Pico.pin(0).unwrap()));
    }

    #[test]
    fn mode_support() {
        let p = Device::Pico.pin(5).unwrap();
        assert!(!IoMode::AnalogIn.supported_by(&p));
        assert!(IoMode::PwmOut { freq_hz: 1000 }.supported_by(&p));
        let led = Device::Pico.pin(25).unwrap();
        assert!(!IoMode::DigitalIn { pull: Pull::None, inverted: false }.supported_by(&led));
        let pi4 = Device::RaspberryPi4.pin(4).unwrap();
        assert!(!IoMode::PwmOut { freq_hz: 1000 }.supported_by(&pi4));
    }

    #[test]
    fn addresses_are_assigned_in_gpio_order() {
        let din = IoMode::DigitalIn { pull: Pull::Up, inverted: false };
        let mut ch: Vec<IoChannel> = (0..10).rev().map(|g| IoChannel::new(g, din)).collect();
        ch.push(IoChannel::new(15, IoMode::DigitalOut));
        ch.push(IoChannel::new(26, IoMode::AnalogIn));
        ch.push(IoChannel::new(27, IoMode::AnalogIn));
        ch.push(IoChannel::new(16, IoMode::PwmOut { freq_hz: 1000 }));
        ch.push(IoChannel::new(18, IoMode::ServoOut));
        ch.push(IoChannel::new(20, IoMode::Stepper { dir: 21 }));
        ch.push(IoChannel::new(12, IoMode::Encoder { b: 13 }));
        assign_addresses(&mut ch);
        let addr = |g: u8| ch.iter().find(|c| c.gpio == g).unwrap().address.clone();
        assert_eq!(addr(0), "%I0.0");
        assert_eq!(addr(7), "%I0.7");
        assert_eq!(addr(8), "%I1.0");
        assert_eq!(addr(15), "%Q0.0");
        assert_eq!(addr(16), "%QW64");
        assert_eq!(addr(18), "%QW66");
        assert_eq!(addr(26), "%IW64");
        assert_eq!(addr(27), "%IW66");
        assert_eq!(addr(12), "%ID128");
        assert_eq!(addr(20), "%QD136");
        let st = ch.iter().find(|c| c.gpio == 20).unwrap().addresses();
        assert_eq!(st.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["%QD136", "%QD140", "%ID136"]);
        assert_eq!(ch[0].gpio, 0);
    }
}
