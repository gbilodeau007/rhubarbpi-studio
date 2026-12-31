# RhubarbPi Studio: testing list

What has been tested on real hardware or real systems, and what still needs testing.
Automated tests (`cargo test --workspace`) cover the compiler, VM and link protocol on every change and are not listed here.

Hardware on hand: Raspberry Pi 5 (64-bit Raspberry Pi OS), Pico W (RP2040), plain Pico (RP2040).
Development PC: Linux Mint VM (x86-64), with the Picos passed through over USB.

## Needed

Order: everything on the Raspberry Pi first, then the Picos.

### Waiting for hardware
- [ ] **Pico 2 W build** (RP2350, Wi-Fi): no board yet. Steps:
  1. Plug it in holding BOOTSEL and pass the RP2350 drive (USB ID 2e8a:000f) through to the VM.
  2. Copy the newest `rhubarbpi-pico2w-rp2350-*.uf2` onto it.
  3. Check it reports "Pico 2 W", runs a web-server program in RUN, joins Wi-Fi, gets NTP time and serves its page.
  4. Run Device › Update runtime from the IDE.
  5. Update the release notes.
- [ ] **Pico 2 build** (RP2350, no Wi-Fi): no board yet. Same steps without the Wi-Fi checks; also SET_CLOCK.
- [ ] Raspberry Pi 4 and Zero 2 W.
- [ ] armv7 runtime on a real 32-bit Raspberry Pi OS (so far only on the Pi 5's 64-bit kernel).
- [ ] A real Windows PC: the installer, the IDE's graphics (DX12, else OpenGL), a Pico over a COM port.
- [ ] A real Mac: the .dmg, and a Pico over /dev/cu.usbmodem…

### I/O and technology objects on real wiring
- [ ] Pico PWM output on a scope or an LED.
- [ ] RC servo (TPO_RCServo) with a real servo.
- [ ] Stepper (TPO_Stepper) with a real driver and motor.
- [ ] Encoders (TPO_EncDial, TPO_EncPos) with a real encoder.
- [ ] NeoPixel (TPO_NeoPixel) with real LEDs, on the Pico and on the Pi (SPI0, GPIO10).
- [ ] Serial (TPO_Serial) on a real UART: Pico and Pi, including 7 data bits.
- [ ] Raspberry Pi GPIO outputs wired and driven by a program, including together with Modbus.

### Operational panel on the Pi
- [ ] `sudo plc-runtime --install` when the installed runtime is already up to date: the PLC must keep running.
- [ ] The "Runtime Version" line on the Pi's own screen, and the open panel reloading itself after a runtime update (both ends newer than v0.13.0).
- [ ] **Upload from Pi** on a second computer, after a power cycle of the Pi, and after a runtime update.

### Network and protocols
- [ ] Modbus TCP with a third-party device or tool (Modbus Poll, a drive, an HMI).
- [ ] Modbus TCP on the armv7 runtime.
- [ ] EtherNet/IP adapter (`TPO_EtherNetIP`) with a real Logix controller (Generic Ethernet Module, Data - DINT); so far
      only against scanners of our own. Data both ways, a wrong size (LastError), controller to Program mode, cable out
      and in again, PLC STOP, an RPI of 10 ms for an hour (Opened must not grow), and RSLinx finding the device.
- [ ] PROFINET device (`TPO_Profinet`) with a real controller. It needs a vendor ID and a device ID of our own first. So far
      only against FieldLink's controller, over a simulated network and over virtual Ethernet on a PC. The exported GSD file
      in TIA Portal (it was only compared with another maker's file and read by FieldLink, not checked against the GSDML
      schema), data both ways, the PLC and the controller each to STOP and back (the controller must take the data again by
      itself), a changed SendDB with the old file (LastError 3), a wrong IP address and name (LastError 4), cable out and in
      again, 4 ms for an hour on a Pi (Opened must not grow), and together with a device the Pi controls.
- [ ] EtherNet/IP client (`TPO_LogixClient`) with a real Logix controller; so far only against our own simulated one
      (`cargo run -p plc-logix --example logix_sim`) and cpppo 6.1.0, a Logix simulator by others (test `foreign_controller`
      in `plc-logix`: BOOL, SINT, INT, DINT, REAL, parts of arrays, a structure member, the route to a slot). cpppo has no
      BOOL arrays, no Read Modify Write and no program tags, so those are only checked against our own. Each type read and
      written, a BOOL array from the middle of a word (its other bits must not change), a UDT member, a program tag, a wrong
      slot, a missing tag, External Access Read Only and None, and unplugging the cable. Start with tags nothing depends on.
- [ ] Modbus RTU master and slave (`TPO_ModbusRTUMaster`, `TPO_ModbusRTUSlave`) on real wires: so far only over
      pseudo-terminals on a PC. A USB RS-485 adapter on a Pi at 9600 and 19200 baud with a real slave (drive, meter), two
      slaves on one line, one of them switched off, the adapter unplugged and plugged in again, an HMI or PLC as the
      master, and GPIO14/15 with a transceiver that switches by itself.
- [ ] CSV files (`TPO_CSV`) on a real Pi: so far only the runtime on a PC (all five modes, refused names and links, the
      scan during reads of a 10 MB file, a killed runtime) and the simulator. On the SD card: the scan while a log is
      appended every second and a big file read, a pulled power plug while appending and overwriting, and the
      daily file changing at local midnight.
- [ ] CSV files in Excel or LibreOffice: a log opened, and an edited recipe saved there and read back, with a comma and
      with a semicolon and decimal comma.
- [ ] OPC UA with a third-party client (for example UaExpert); so far only `pi_opcua_client`.
- [ ] Profinet: a non-zero speed setpoint and actual speed through COM_Write / COM_Read (with the G210 motor run).
- [ ] HW_IO (0.14.0) with a real Profinet device: an FB with HW_IO inputs reading and writing the G210's telegram, better still one FB for two devices.
- [ ] CommTest's Network scan from Windows with Npcap, and with real devices in another subnet than the PC. The development VM is behind NAT: use a PC on the devices' network.
- [ ] Profinet with the cable pulled and put back, and a run of an hour or more.
- [ ] G210 motor run (ON and a speed setpoint): waiting for the 480 V feed and the drive's motor setup. Steps and the no-motion checks: `tools/g210-test/README.md`. Include PLC STOP and a pulled cable while it turns, with a stop at hand that doesn't depend on the Pi.
- [ ] Pico W: the 2-hour network time window (after Wi-Fi is lost, SET_CLOCK takes over).

### Updates
- [ ] Updating a Pico from 0.3.x firmware through the IDE (the BOOTSEL path).
- [ ] The 0.16.0 firmware on a Pico (no new functions for it since 0.13.0), once testing on the Pi is done, and the armv7 runtime on a real Pi.

### IDE, clicked through by hand
- [ ] Box › Date & time › SET_CLOCK in the ladder editor, and the SET_CLOCK snippet in the ST editor.
- [ ] Modbus server and client pages.
- [ ] OPC UA page.
- [ ] Web server page.
- [ ] Trend and watch table operand pickers.
- [ ] Project › Open Recent Project on Windows and on a Mac (clicked through on Linux only).
- [ ] HW_IO picked as the type of an Input in the block interface, and the block called from the ladder and ST editors.

## Done

### Raspberry Pi Pico (RP2040, no Wi-Fi)
- [x] Firmware runs, answers the IDE over USB, takes a download and runs it in RUN (2026-12-11).
- [x] Program survives a power cycle (flash storage) (2026-12-11).
- [x] Analog input reads (unconnected GPIO26, noise) (2026-12-11).
- [x] Conveyor demo runs (2026-12-12, again on 0.3.0 on 2026-12-16).
- [x] Clock from the IDE (SetClock) without Wi-Fi: _TOD/_Date/_Weekday within about 10 ms of the PC (2026-12-19, on the Pico W with non-W firmware).
- [x] Update to 0.7.0 with the bootloader request and a copy to the drive (2026-12-20).
- [x] SET_CLOCK (2026-12-20):
  - no clock at start;
  - set → RET_VAL 0, and the clock keeps time;
  - correct weekday and date, including a summer-time date and running past midnight;
  - a date before 2024 → RET_VAL 2;
  - the IDE's clock still takes over afterwards.
- [x] A wired push button (GPIO14, pull-up, inverted) switching an LED (GPIO15, 330 Ω) with `Video_demo_finished.piproj`,
  on runtime 0.10.0: downloaded over USB with a test client, button and LED confirmed by the user (2026-12-24).

### Raspberry Pi Pico W (RP2040, Wi-Fi)
- [x] Joins Wi-Fi (WPA2/WPA3, with the WPA2-only fallback), gets a DHCP address, serves the web page and /api/tags (2026-12-16).
- [x] Web page writes: accepted, out of range (400), read-only (403), and Enable FALSE (409) (2026-12-16).
- [x] Safe mode and whole-chip restart after a crash (2026-12-16).
- [x] NTP clock (2026-12-19).
- [x] Device › Update runtime from the IDE: 0.4.0→0.4.0 and 0.4.0→0.4.1, with the program kept in RUN (2026-12-19).
- [x] Fixed IP address, including a cold power-up (with the join-timeout fix in 0.4.2) (2026-12-19).
- [x] Update 0.4.2→0.7.0, then 5 minutes on Wi-Fi with NTP and the web page and no drops, after moving it to a better spot (2026-12-20).
- Tip: if a Pico drops off USB, or its bootloader drive doesn't appear, try another cable first. If Wi-Fi keeps reporting "network not found", move it closer to the router.

### Raspberry Pi 5 (64-bit Raspberry Pi OS)
- [x] Released aarch64 and armv7 runtimes run (armv7 on the 64-bit kernel) (2026-12-19).
- [x] OPC UA: `pi_opcua_client` test passes, encrypted, with login; refused in STOP (2026-12-19).
- [x] Installed as a systemd service, started at boot (2026-12-19).
- [x] `sudo ./plc-runtime-panel --install` over an older service: unit kept, runtime replaced, program back in RUN, G210
  reconnected over Profinet, and the panel's Chromium window started on the logged-in desktop (2026-12-24).
- [x] The panel's window started by itself after a reboot of the Pi (2026-12-24).
- [x] The panel used on the Pi itself: worked as expected (tried by the user, 2026-12-24).
- [x] Runtime updated in place to v0.13.0 over the IDE's update request, with a test client: program back in RUN, panel
  answering. The G210 refused the first Profinet connection and reconnected 5 s later (2026-12-24).
  The drive faults whenever its master stops, and keeps the fault until it is reset: intended, for safety.
- [x] Runtime updated in place from v0.13.0 to the v0.15.0 code (built before its version number was raised), with a test
  client: program back in RUN, G210 reconnected 5 s later, the panel's data shows the runtime's version (2026-12-26).
- [x] The released v0.15.0 aarch64 runtime installed the same way: installed file matches the release, program back in RUN,
  G210 reconnected 5 s later, the panel's data shows 0.15.0 (2026-12-26).
- [x] The released v0.16.0 aarch64 runtime installed over v0.15.1 the same way: installed file matches the release, program
  back in RUN, OPC UA answering on its port, G210 reconnected 5 s later with its intended fault, no motor run (2026-12-30).
  None of the new objects of v0.16.0 was in the program.
- [x] Upload from Pi with the released v0.15.0 runtime and IDE, on a second copy of the runtime (port 7979, no GPIO)
  (2026-12-26): project stored with the download, kept over a restart of the runtime, and opened from an IDE with another
  project and fresh settings. Same as the original but for its three passwords and PINs, which the Pi's file doesn't hold.
- [x] Modbus TCP server and client (2026-12-19):
  - function codes 1–6, 15 and 16;
  - Real values with the high word first;
  - exceptions 2 and 6;
  - reconnects by itself.
- [x] Modbus and OPC UA demos under the service with GPIO enabled (no outputs wired) (2026-12-20).
- [x] Modbus + OPC UA combined demo, each protocol seeing the other's writes (2026-12-20).
- [x] Updates in place over the network: 0.5.0→0.6.0 and 0.6.0→0.7.0, same process, program kept in RUN (2026-12-20).
- [x] SET_CLOCK (2026-12-20):
  - with NTP synced, RET_VAL 1 (network time kept);
  - with NTP off and the clock unsynced, RET_VAL 0 and the clock runs on;
  - with NTP back on, network time takes over again.
- [x] COM_Read / COM_Write RET_VAL with a Profinet device configured but never connected: 16#80A0 and 16#80A1 (runtime 0.10.0, 2026-12-23).
- [x] Profinet IO with a real drive, SINAMICS G210 (6SL4313-0CA08-0AA0, V6.7, `joeg210`, telegram 1, 8 ms, runtime 0.10.0), no motor run (2026-12-23):
  - found by name, connected and running in about 0.3 s;
  - COM_Read / COM_Write RET_VAL 0; status word read; PLC control, OFF2 and OFF3 bits each answered by the drive's status word;
  - 45 s without a drop;
  - connection released and made again in about 0.5 s; the drive reports a fault after losing the connection;
  - fault acknowledge;
  - PLC STOP: with 0.10.0 the drive kept its last command (all-zero control word, bit 10 off); with outputs marked invalid in STOP (after 0.10.0) it faults and inhibits switching on within 0.3 s.

### CommTest
- [x] Network scan on Linux, 0.12.0 (2026-12-23):
  - simulated network: ordinary devices in the PC's subnet and in another one, a simulated Profinet station in a third subnet, and one without an IP address, all found and the Profinet ones marked;
  - the installed .deb on the development VM's own adapter (NAT network): found the host computer, the only other machine there, with IP address, MAC and name;
  - real network, from a Linux PC outside the VM: found the SINAMICS G210 and marked it as Profinet (run by the user, 2026-12-23).

### IDE and installers
- [x] Linux .deb installed on the development VM (file types, icon, launching, files opening in the running window); 0.7.0 code on 2026-12-20.
- [x] Windows installer: in Wine, and on a GitHub windows-latest runner (file association, open files handed to the running window, uninstall); runs in every Installers workflow.
- [x] macOS .dmg: built and smoke-tested on a GitHub macOS runner (opening files at launch and in the running app).
- [x] IDE GUI clicked through for the v0.4 features (fold strips, Technology menu, time zone settings) (2026-12-19).
- [x] Installers workflow attached all installers and filled in their checksums for v0.6.0 and v0.7.0.
- [x] v0.14.0 release (2026-12-25):
  - the plain Linux IDE and CommTest opened on a virtual screen (Ubuntu 24.04, software graphics); the IDE loaded the Conveyor demo without errors;
  - the Installers workflow installed the Linux and Windows installers, started the IDE and CommTest on Windows and on a Mac, and attached all six installers;
  - all 15 files downloaded from the release page match the checksums in its notes.
- [x] v0.15.0 release (2026-12-26):
  - the plain Linux IDE and CommTest opened on a virtual screen (software graphics); the IDE loaded the Conveyor demo without errors;
  - the Installers workflow installed the Linux and Windows installers, started the IDE and CommTest on Windows and on a Mac, and attached all six installers;
  - all 15 files downloaded from the release page match the checksums in its notes.
- [x] v0.15.1 release (2026-12-29):
  - the OPC UA server's `_Diagnostics` go on while no tag changes: the runtime built for a Linux PC, demo in STOP, read with `pi_opcua_client`;
  - the plain Linux IDE and CommTest opened (software graphics); the IDE loaded the Conveyor demo;
  - the Installers workflow installed the Linux and Windows installers, started the IDE and CommTest on Windows and on a Mac, and attached all six installers;
  - all 15 files downloaded from the release page match the checksums in its notes.
- [x] v0.16.0 release (2026-12-30):
  - the plain Linux IDE and CommTest opened (software graphics); the IDE loaded the Conveyor demo;
  - the Installers workflow installed the Linux and Windows installers, started the IDE and CommTest on Windows and on a Mac, and attached all six installers;
  - all 15 files downloaded from the release page match the checksums in its notes.
