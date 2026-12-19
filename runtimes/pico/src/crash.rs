//! What made the firmware stop, kept across the restart that follows.
//!
//! A panic or a hard fault writes its reason to RAM that start-up leaves alone, then
//! restarts the chip; a hang is caught by the watchdog. The next start finds the
//! reason, reports it in the runtime's name (the IDE's Device panel shows it) and
//! starts in safe mode: the PLC in STOP and Wi-Fi off, so the board stays reachable
//! over USB instead of crashing again. Power-cycling forgets it.

use core::fmt::Write;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;

/// Where the firmware was, for a report of a hang or crash.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Stage {
    Starting = 0,
    Running = 1,
    WifiPowerUp = 2,
    WifiInit = 3,
    WifiJoin = 4,
    WifiRunning = 5,
}

impl Stage {
    const ALL: [Stage; 6] = [Stage::Starting, Stage::Running, Stage::WifiPowerUp, Stage::WifiInit, Stage::WifiJoin, Stage::WifiRunning];

    fn describe(self) -> &'static str {
        match self {
            Stage::Starting => "starting",
            Stage::Running => "running",
            Stage::WifiPowerUp => "loading the Wi-Fi chip's firmware",
            Stage::WifiInit => "setting up the Wi-Fi chip",
            Stage::WifiJoin => "joining the Wi-Fi network",
            Stage::WifiRunning => "on Wi-Fi",
        }
    }
}

const MAGIC: u32 = 0x4352_5348; // "CRSH"

#[repr(C)]
struct Record {
    magic: u32,
    stage: u32,
    len: u32,
    text: [u8; 160],
}

// Not zeroed at start-up, so it survives a restart (not a power cut).
#[unsafe(link_section = ".uninit.CRASH")]
static mut RECORD: MaybeUninit<Record> = MaybeUninit::uninit();

// The stage lives in watchdog scratch registers 0 and 1 (the boot ROM uses 4 to 7).
// Register 0 says the firmware's own watchdog is running, so that the watchdog
// restart that ends a UF2 copy is not taken for a hang.
const ARMED: u32 = 0x5744_4F47; // "WDOG"

fn wd() -> embassy_rp::pac::watchdog::Watchdog {
    embassy_rp::pac::WATCHDOG
}

/// Notes that the watchdog is running: from now on its restart means a hang.
pub fn armed() {
    wd().scratch0().write_value(ARMED);
}

/// Notes that the next restart is on purpose (into the USB bootloader): not a hang.
pub fn disarm() {
    wd().scratch0().write_value(0);
}

/// Plain memory, only touched through raw pointers, on core 0.
fn record() -> *mut Record {
    addr_of_mut!(RECORD).cast()
}

/// Notes where the firmware is now.
pub fn stage(s: Stage) {
    wd().scratch1().write_value(s as u32);
}

fn current_stage() -> Stage {
    let n = wd().scratch1().read();
    Stage::ALL.into_iter().find(|s| *s as u32 == n).unwrap_or(Stage::Starting)
}

struct Text<'a>(&'a mut [u8], usize);

impl Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            if self.1 < self.0.len() {
                self.0[self.1] = b;
                self.1 += 1;
            }
        }
        Ok(())
    }
}

/// Keeps a reason for the next start, without overwriting an earlier one.
fn keep(args: core::fmt::Arguments) {
    let r = record();
    // SAFETY: as in record().
    unsafe {
        if (*r).magic == MAGIC {
            return;
        }
        let mut t = Text(&mut (*r).text, 0);
        let _ = t.write_fmt(args);
        (*r).len = t.1 as u32;
        (*r).stage = current_stage() as u32;
        (*r).magic = MAGIC;
    }
}

/// Why the last run stopped, if it crashed or hung, as "<what> while <stage>".
/// Clears it, so the start after this one is normal again. `timed_out`: the watchdog
/// restarted the chip.
pub fn take(timed_out: bool) -> Option<alloc::string::String> {
    if timed_out && wd().scratch0().read() == ARMED {
        keep(format_args!("stopped responding"));
    }
    wd().scratch0().write_value(0);
    let r = record();
    // SAFETY: as in record(); the length is checked.
    let found = unsafe {
        let r = &mut *r;
        if r.magic != MAGIC {
            None
        } else {
            r.magic = 0;
            let len = (r.len as usize).min(r.text.len());
            let text = alloc::string::String::from_utf8_lossy(&r.text[..len]).into_owned();
            let at = Stage::ALL.into_iter().find(|s| *s as u32 == r.stage).unwrap_or(Stage::Starting);
            Some(alloc::format!("{text} while {}", at.describe()))
        }
    };
    stage(Stage::Starting);
    found
}

/// Restarts the whole chip. (`SCB::sys_reset` restarts only the core that calls it on
/// these chips: the other core then runs on while the first boots, and USB is not
/// reset.) The watchdog resets everything but the oscillators, and leaves the
/// reason as "forced", not "timed out".
fn restart() -> ! {
    embassy_rp::pac::PSM.wdsel().write_value(embassy_rp::pac::psm::regs::Wdsel(0x0001_ffff & !0b11));
    wd().ctrl().write(|w| w.set_trigger(true));
    loop {
        cortex_m::asm::nop();
    }
}

fn core() -> u32 {
    embassy_rp::pac::SIO.cpuid().read()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    match info.location() {
        Some(l) => keep(format_args!("panic on core {} at {}:{}: {}", core(), l.file(), l.line(), info.message())),
        None => keep(format_args!("panic on core {}: {}", core(), info.message())),
    }
    restart()
}

#[cortex_m_rt::exception]
unsafe fn HardFault(ef: &cortex_m_rt::ExceptionFrame) -> ! {
    keep(format_args!("hard fault on core {} at {:#010x}", core(), ef.pc()));
    restart()
}
