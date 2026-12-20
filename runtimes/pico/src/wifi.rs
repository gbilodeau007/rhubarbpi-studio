//! Wi-Fi and the web server of a TPO_WebServer, on a Pico W or Pico 2 W (built with
//! the `wifi` feature).
//!
//! The CYW43439 Wi-Fi chip hangs off GPIO23 (power), 24 (data), 25 (chip select) and
//! 29 (clock), driven by PIO1 and DMA channel 0. Nothing is switched on until a
//! program with a web server is loaded: the firmware then starts the chip, joins the
//! program's Wi-Fi network, gets an address by DHCP and serves the page. A new
//! program with other Wi-Fi settings makes it join again. The onboard LED (on the
//! Wi-Fi chip) is on while the Pico is connected.
//!
//! Requests are answered between PLC cycles: the scan and the server share the
//! executor, so the server only runs while the scan waits for its next cycle.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use cyw43::JoinOptions;
use cyw43_pio::{PioSpi, DEFAULT_CLOCK_DIVIDER};
use embassy_futures::join::{join, join4};
use embassy_futures::select::{select, Either};
use embassy_net::tcp::TcpSocket;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{ConfigV4, IpAddress, Ipv4Address, Ipv4Cidr, Stack, StackResources, StaticConfigV4};
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, PIN_23, PIN_24, PIN_25, PIN_29, PIO1};
use embassy_rp::pio::Pio;
use embassy_rp::{bind_interrupts, dma, pio, Peri};
use embassy_time::{with_timeout, Duration, Timer};
use embedded_io_async::Write;
use plc_link::server::{Server, Storage};
use plc_vm::runtime::Gpio;

bind_interrupts!(struct Irqs {
    PIO1_IRQ_0 => pio::InterruptHandler<PIO1>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

/// What the Wi-Fi chip is wired to.
pub struct Pins {
    pub pio: Peri<'static, PIO1>,
    pub dma: Peri<'static, DMA_CH0>,
    pub pwr: Peri<'static, PIN_23>,
    pub dio: Peri<'static, PIN_24>,
    pub cs: Peri<'static, PIN_25>,
    pub clk: Peri<'static, PIN_29>,
}

/// Seconds a Wi-Fi join may take before it is tried again.
const JOIN_TIMEOUT_S: u64 = 20;

/// Requests served at the same time.
const SOCKETS: usize = 2;

/// Runs Wi-Fi and the web server for as long as the firmware runs.
pub async fn run<G: Gpio, S: Storage>(server: &RefCell<Server<G, S>>, pins: Pins) {
    // Nothing to do until a program wants a web server.
    while server.borrow().web().is_none() {
        Timer::after_millis(500).await;
    }
    let fw = cyw43::aligned_bytes!("../cyw43-firmware/43439A0.bin");
    let clm = include_bytes!("../cyw43-firmware/43439A0_clm.bin");
    let nvram = cyw43::aligned_bytes!(concat!(env!("OUT_DIR"), "/nvram.bin"));

    crate::crash::stage(crate::crash::Stage::WifiPowerUp);
    server.borrow_mut().set_note("Wi-Fi: starting the chip");
    let pwr = Output::new(pins.pwr, Level::Low);
    let cs = Output::new(pins.cs, Level::High);
    let mut pio = Pio::new(pins.pio, Irqs);
    let spi = PioSpi::new(&mut pio.common, pio.sm0, DEFAULT_CLOCK_DIVIDER, pio.irq0, cs, pins.dio, pins.clk, dma::Channel::new(pins.dma, Irqs));
    let mut state = cyw43::State::new();
    let (device, mut control, chip) = cyw43::new(&mut state, pwr, spi, fw, nvram).await;
    // The web server's sockets, DHCP, DNS and NTP.
    let mut resources = StackResources::<{ SOCKETS + 4 }>::new();
    let (stack, mut net) = embassy_net::new(device, embassy_net::Config::dhcpv4(Default::default()), &mut resources, seed());

    // Joins the program's network, and again whenever it changes or the link is lost.
    let wifi = async {
        crate::crash::stage(crate::crash::Stage::WifiInit);
        server.borrow_mut().set_note("Wi-Fi: setting up the chip");
        control.init(clm).await;
        control.set_power_management(cyw43::PowerManagementMode::PowerSave).await;
        crate::crash::stage(crate::crash::Stage::WifiRunning);
        let mut joined: Option<(String, String)> = None;
        let mut down_for = 0u32;
        let mut led = false;
        // Some routers refuse the chip's default WPA2/WPA3 offer: every other try is WPA2 only.
        let mut tries = 0u32;
        // The address setup in use: Some(None) = DHCP (as the stack starts), Some(Some(_)) =
        // a fixed address, None = none (while joining with a fixed address wanted).
        let mut applied: Option<Option<plc_vm::web::FixedIp>> = Some(None);
        loop {
            let want_ip = server.borrow().web().and_then(|w| w.fixed_ip);
            // A fixed address goes in once joined, and comes out while joining again.
            if joined.is_some() && applied != Some(want_ip) {
                applied = Some(want_ip);
                stack.set_config_v4(match want_ip {
                    None => ConfigV4::Dhcp(Default::default()),
                    Some(f) => {
                        let mut c = StaticConfigV4 {
                            address: Ipv4Cidr::new(Ipv4Address::from(f.address), f.prefix),
                            gateway: Some(Ipv4Address::from(f.gateway)),
                            dns_servers: Default::default(),
                        };
                        let _ = c.dns_servers.push(Ipv4Address::from(f.dns));
                        ConfigV4::Static(c)
                    }
                });
            }
            let fixed = matches!(applied, Some(Some(_)));
            let want = server.borrow().web().map(|w| (w.ssid.clone(), w.password.clone())).filter(|w| !w.0.is_empty());
            if want != joined || down_for >= 10 {
                if joined.take().is_some() {
                    control.leave().await;
                }
                if fixed {
                    stack.set_config_v4(ConfigV4::None);
                    applied = None;
                }
                down_for = 0;
                match &want {
                    None => server.borrow_mut().set_note("Wi-Fi: no network name set on the web server's page"),
                    Some((ssid, password)) => {
                        let mut opts = if password.is_empty() { JoinOptions::new_open() } else { JoinOptions::new(password.as_bytes()) };
                        let wpa2 = !password.is_empty() && tries % 2 == 1;
                        if wpa2 {
                            opts.auth = cyw43::JoinAuth::Wpa2;
                        }
                        tries += 1;
                        server.borrow_mut().set_note(&alloc::format!("Wi-Fi: joining \"{ssid}\"{} (try {tries})", if wpa2 { " with WPA2" } else { "" }));
                        crate::crash::stage(crate::crash::Stage::WifiJoin);
                        // The chip sometimes never reports how a join ended: give up and try again.
                        let joined_now = with_timeout(Duration::from_secs(JOIN_TIMEOUT_S), control.join(ssid, opts)).await;
                        crate::crash::stage(crate::crash::Stage::WifiRunning);
                        match joined_now {
                            Err(_timeout) => {
                                server.borrow_mut().set_note(&alloc::format!("Wi-Fi: joining \"{ssid}\": no answer after {JOIN_TIMEOUT_S} s (try {tries}), trying again"));
                                control.leave().await;
                                Timer::after_secs(2).await;
                            }
                            Ok(Ok(())) => {
                                joined = want.clone();
                                tries = 0;
                            }
                            // Wrong password, or the network is out of reach: try again soon.
                            Ok(Err(e)) => {
                                let why = match e {
                                    cyw43::JoinError::NetworkNotFound => alloc::string::String::from("network not found (it must be 2.4 GHz)"),
                                    cyw43::JoinError::AuthenticationFailure => "wrong password, or a security mode the chip can't use".into(),
                                    cyw43::JoinError::JoinFailure(code) => alloc::format!("refused (status {code})"),
                                };
                                server.borrow_mut().set_note(&alloc::format!("Wi-Fi: joining \"{ssid}\" failed after {tries} tries: {why}"));
                                Timer::after_secs(5).await;
                            }
                        }
                    }
                }
            }
            let cfg = stack.config_v4();
            let up = joined.is_some() && stack.is_link_up() && cfg.is_some();
            let ip = cfg.map_or(0, |c| u32::from(c.address.address()));
            server.borrow_mut().set_network(up, if up { ip } else { 0 });
            if let Some((ssid, _)) = &joined {
                let note = if up {
                    let clock = if server.borrow().has_network_time() { ", clock set by NTP" } else { "" };
                    let how = if fixed { "fixed" } else { "DHCP" };
                    alloc::format!("Wi-Fi: on \"{ssid}\" as {}.{}.{}.{} ({how}){clock}", ip >> 24, (ip >> 16) & 255, (ip >> 8) & 255, ip & 255)
                } else if stack.is_link_up() {
                    let how = if server.borrow().web().is_some_and(|w| w.fixed_ip.is_some()) { "fixed" } else { "DHCP" };
                    alloc::format!("Wi-Fi: on \"{ssid}\", waiting for an address ({how})")
                } else {
                    alloc::format!("Wi-Fi: lost \"{ssid}\"")
                };
                server.borrow_mut().set_note(&note);
            }
            down_for = if joined.is_some() && !stack.is_link_up() { down_for + 1 } else { 0 };
            if led != up {
                led = up;
                control.gpio_set(0, up).await;
            }
            Timer::after_secs(1).await;
        }
    };

    let http = || async {
        let (mut rx, mut tx) = ([0u8; 1024], [0u8; 2048]);
        let mut req = Vec::new();
        loop {
            serve_one(stack, server, &mut rx, &mut tx, &mut req).await;
        }
    };
    // The date and time, from a time server once on the network: again every hour.
    let ntp = async {
        loop {
            let up = stack.is_link_up() && stack.config_v4().is_some();
            let wait = if !up {
                5
            } else {
                match ntp_time(stack).await {
                    Some(unix_ms) => {
                        // Network time for two hours: a missed hourly update still
                        // counts, a long outage lets SET_CLOCK in the program take over.
                        server.borrow_mut().set_network_clock(unix_ms, 2 * 3_600_000);
                        3600
                    }
                    None => 30,
                }
            };
            Timer::after_secs(wait).await;
        }
    };
    join4(chip.run(), net.run(), join(wifi, ntp), join(http(), http())).await;
}

/// Asks a time server (pool.ntp.org, else the gateway) for the time: Unix ms (UTC).
async fn ntp_time(stack: Stack<'_>) -> Option<i64> {
    let server = match stack.dns_query("pool.ntp.org", embassy_net::dns::DnsQueryType::A).await {
        Ok(a) if !a.is_empty() => a[0],
        _ => IpAddress::Ipv4(stack.config_v4()?.gateway?),
    };
    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 2], [PacketMetadata::EMPTY; 2]);
    let (mut rx, mut tx) = ([0u8; 128], [0u8; 128]);
    let mut sock = UdpSocket::new(stack, &mut rx_meta, &mut rx, &mut tx_meta, &mut tx);
    sock.bind(50_123).ok()?;
    // Version 4, client mode.
    let mut msg = [0u8; 48];
    msg[0] = 0x23;
    sock.send_to(&msg, (server, 123)).await.ok()?;
    let n = match select(sock.recv_from(&mut msg), Timer::after_secs(3)).await {
        Either::First(Ok((n, _))) => n,
        _ => return None,
    };
    // A server's answer (mode 4) with a usable clock (stratum 1 to 15).
    if n < 48 || msg[0] & 7 != 4 || !(1..16).contains(&msg[1]) {
        return None;
    }
    let secs = u32::from_be_bytes(msg[40..44].try_into().ok()?) as i64;
    let frac = u32::from_be_bytes(msg[44..48].try_into().ok()?) as u64;
    // Seconds since 1900; after 2036 the count starts again (era 1).
    let secs = if secs < 1 << 31 { secs + (1 << 32) } else { secs };
    Some((secs - 2_208_988_800) * 1000 + ((frac * 1000) >> 32) as i64)
}

/// Waits for one connection on the program's port and answers its request.
async fn serve_one<G: Gpio, S: Storage>(stack: Stack<'_>, server: &RefCell<Server<G, S>>, rx: &mut [u8], tx: &mut [u8], req: &mut Vec<u8>) {
    let Some(port) = server.borrow().web().map(|w| w.port) else {
        Timer::after_millis(500).await;
        return;
    };
    let mut sock = TcpSocket::new(stack, rx, tx);
    sock.set_timeout(Some(Duration::from_secs(5)));
    // Gives up now and then, to follow a new program's port.
    match select(sock.accept(port), Timer::after_secs(2)).await {
        Either::First(Ok(())) => {}
        Either::First(Err(_)) => {
            Timer::after_millis(100).await;
            return;
        }
        Either::Second(()) => return,
    }
    req.clear();
    let mut buf = [0u8; 512];
    let len = loop {
        if let Some(n) = plc_vm::web::request_len(req) {
            break Some(n);
        }
        match sock.read(&mut buf).await {
            Ok(0) | Err(_) => break None,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    };
    if let Some(n) = len {
        let answer = server.borrow_mut().web_request(&req[..n]);
        if sock.write_all(&answer).await.is_ok() {
            let _ = sock.flush().await;
        }
    }
    sock.close();
    // Lets the FIN go out before the socket is dropped.
    let _ = select(sock.flush(), Timer::after_millis(500)).await;
    sock.abort();
}

/// A random seed for the network stack, from the ring oscillator's jitter.
fn seed() -> u64 {
    let rosc = embassy_rp::pac::ROSC;
    (0..64).fold(0u64, |s, _| (s << 1) | rosc.randombit().read().randombit() as u64)
}
