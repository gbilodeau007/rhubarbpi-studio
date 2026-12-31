# RhubarbPi Studio

A PLC programming environment in the style of TIA Portal, for Raspberry Pi and
Raspberry Pi Pico targets. Written in Rust.

**Status: all four steps done:** IDE, simulator, device runtime, and online monitoring of the device.

![Ladder editor, online with the simulator: power flow in green and live values next to each operand](docs/screenshots/ladder.png)

![ST editor, online with the simulator: syntax highlighting, and the live value of each variable beside its line](docs/screenshots/st.png)

<table>
  <tr>
    <td><img src="docs/screenshots/watch.png" alt="Watch table showing live values, with modify values ready to write"></td>
    <td><img src="docs/screenshots/trend.png" alt="Trend of four tags recorded every PLC cycle, showing the motor stopping and restarting"></td>
  </tr>
  <tr>
    <td align="center">Watch table: live values, and values to write</td>
    <td align="center">Trend, continuous: four tags recorded every PLC cycle</td>
  </tr>
  <tr>
    <td colspan="2" align="center"><img src="docs/screenshots/trend-triggered.png" width="60%" alt="Trend in triggered mode: armed on the motor's rising edge, with a quarter of the recording before the trigger, the trigger line in red and the values read out under the mouse"></td>
  </tr>
  <tr>
    <td colspan="2" align="center">Trend, triggered: recorded once when "Motor" starts, with one second before the trigger</td>
  </tr>
</table>

## Download

Ready-built files are on the [Releases page](https://github.com/gbilodeau007/rhubarbpi-studio/releases/latest).
For the current release, **v0.15.1**:

| For | Download |
| --- | --- |
| The IDE, on a Linux PC (x86-64) | [rhubarbpi-studio-linux-x86_64-v0.15.1.tar.gz](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-studio-linux-x86_64-v0.15.1.tar.gz) |
| Raspberry Pi, 64-bit Raspberry Pi OS (Pi 3/4/5, Zero 2 W) | [rhubarbpi-runtime-pi-aarch64-v0.15.1.tar.gz](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-runtime-pi-aarch64-v0.15.1.tar.gz) |
| Raspberry Pi, 32-bit Raspberry Pi OS | [rhubarbpi-runtime-pi-armv7-v0.15.1.tar.gz](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-runtime-pi-armv7-v0.15.1.tar.gz) |
| Raspberry Pi Pico (RP2040) | [rhubarbpi-pico-rp2040-v0.15.1.uf2](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-pico-rp2040-v0.15.1.uf2) |
| Raspberry Pi Pico W (RP2040, with Wi-Fi) | [rhubarbpi-picow-rp2040-v0.15.1.uf2](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-picow-rp2040-v0.15.1.uf2) |
| Raspberry Pi Pico 2 (RP2350) | [rhubarbpi-pico2-rp2350-v0.15.1.uf2](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-pico2-rp2350-v0.15.1.uf2) |
| Raspberry Pi Pico 2 W (RP2350, with Wi-Fi) | [rhubarbpi-pico2w-rp2350-v0.15.1.uf2](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-pico2w-rp2350-v0.15.1.uf2) |
| CommTest (Modbus TCP, OPC UA and Profinet test tool), Linux PC (x86-64) | [rhubarbpi-commtest-linux-x86_64-v0.15.1.tar.gz](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-commtest-linux-x86_64-v0.15.1.tar.gz) |
| CommTest, Windows 10/11 (64-bit) | [rhubarbpi-commtest-windows-x86_64-v0.15.1.zip](https://github.com/gbilodeau007/rhubarbpi-studio/releases/download/v0.15.1/rhubarbpi-commtest-windows-x86_64-v0.15.1.zip) |

- **IDE:** unpack it and run `rhubarbpi-studio`. It needs glibc 2.39 or newer (Ubuntu 24.04, Linux Mint 22, Debian 13 or later); on older systems, build from source as shown below.
- **Raspberry Pi:** `uname -m` on the Pi tells you which file: `aarch64` means 64-bit, `armv7l` means 32-bit. Unpack it on the Pi and run `sudo ./plc-runtime` (see [Raspberry Pi](#raspberry-pi) below).
- **CommTest:** unpack it and run `rhubarbpi-commtest` (`rhubarbpi-commtest.exe` on Windows); nothing to install. See [CommTest](#commtest-modbus-tcp-and-opc-ua-test-tool) below.
- **Pico:** hold BOOTSEL while plugging it in, then copy the `.uf2` file onto the drive that appears. On a Pico W or Pico 2 W, take the W file if you want the web server; the plain file also runs there, without Wi-Fi. This replaces whatever was on the Pico (see [Raspberry Pi Pico / Pico 2](#raspberry-pi-pico--pico-2) below).

The release notes list what has been tested on real hardware, and the SHA-256 checksums.

## Build and run

```bash
# one-time: install Rust (https://rustup.rs) if `cargo` is missing
cargo run --release -p plc-ide                 # opens the example project
cargo run --release -p plc-ide -- my.piproj   # opens a project file
cargo test --workspace
```

On Linux, eframe needs the usual X11/Wayland libraries (present on any desktop install).

### Linux installer

`packaging/build-installer.sh` builds the release IDE and packs it into `target/installer/`:

| File | Installs |
| --- | --- |
| `rhubarbpi-studio-<version>-linux-x86_64.run` | `sh <file>` for you only, in `~/.local`, without root; `sudo sh <file> --system` for every user, in `/usr/local`. `--uninstall` removes it, `--help` lists the options. |
| `rhubarbpi-studio_<version>_amd64.deb` | Debian, Ubuntu, Mint: `sudo apt install ./<file>`; `sudo apt remove rhubarbpi-studio` removes it. |
| `rhubarbpi-studio-<version>-linux-x86_64.tar.gz` | The same files as the `.run`, to unpack and run `install.sh` yourself. |

Each one adds RhubarbPi Studio to the applications menu with its icon, opens `.piproj` and `.pilib` files with it on a double-click, and puts the Conveyor demo in `share/rhubarbpi-studio/examples`. It also installs [CommTest](#commtest-modbus-tcp-and-opc-ua-test-tool) (`rhubarbpi-commtest`), with its own menu entry; uninstalling removes both. To talk to a Pico over USB your user must be in the `dialout` group; the `.run` installer says so if you are not.

### Windows installer

`packaging/build-installer-windows.sh` cross-compiles the IDE for 64-bit Windows on Linux and makes, in `target/installer/`:

| File | Installs |
| --- | --- |
| `rhubarbpi-studio-<version>-windows-x86_64-setup.exe` | Asks for administrator rights and installs into `Program Files`, with a Start menu shortcut, an optional desktop shortcut, and `.piproj`/`.pilib` files opening in the IDE. [CommTest](#commtest-modbus-tcp-and-opc-ua-test-tool) is a part you can leave out (on by default), with its own Start menu shortcut. Remove it from **Settings › Apps**. `/S` installs silently. |
| `rhubarbpi-studio-<version>-windows-x86_64.zip` | Just the programs (the IDE and CommTest), to unpack and run without installing. |

It needs Windows 10 or 11. The build needs `rustup target add x86_64-pc-windows-gnu` and `sudo apt install mingw-w64 nsis`. On Windows the Pico shows up as a `COMn` port. If Direct3D 12 is missing (some virtual machines and remote desktops), the IDE starts again with OpenGL.

### macOS installer

`packaging/build-installer-macos.sh` runs on a Mac (Rust and the Xcode command line tools) and makes `target/installer/rhubarbpi-studio-<version>-macos-universal.dmg`: one app for Apple Silicon and Intel Macs, macOS 11 or later, and **RhubarbPi CommTest** beside it. Open the disk image and drag **RhubarbPi Studio** (and CommTest, if you want it) onto **Applications**. Finder then opens `.piproj` and `.pilib` files with it. On a Mac the Pico shows up as `/dev/cu.usbmodem…`.

Without a Mac, the **macOS installer** workflow (`.github/workflows/macos.yml`, run it from the Actions tab) builds the same disk image on GitHub, installs it, starts the IDE and CommTest, opens a project and a library, and keeps the `.dmg` and screenshots as artifacts.

The apps are signed ad hoc, not with an Apple Developer ID, so macOS blocks each one the first time: open it, then go to **System Settings › Privacy & Security** and click **Open Anyway** (on macOS 14 and earlier, Control-click the app and choose **Open** instead).

### All installers at once

The **Installers** workflow (`.github/workflows/installers.yml`, run it from the Actions tab) builds all of them on GitHub: Linux and Windows on Ubuntu, macOS on a Mac. It installs each one and starts the IDE as a test, the Windows one on a real Windows machine, where it also checks that files go to the open window. Its **installers** artifact holds every file with `SHA256SUMS`.

It runs by itself whenever a release tag such as `v0.4.0` is pushed (including the tag `gh release create` makes), and attaches the installers to that tag's release; if the tag has no release yet, it makes a draft one for you to write and publish. It stops before attaching anything if the version in `Cargo.toml` doesn't match the tag. Run by hand, give it a release tag (for example `v0.3.1`) to attach the files to that release, or none to only build. When it attaches files, it replaces ones of the same name and updates their checksum lines in the release notes.

### Opening files

**Project › Open Recent Project** lists the last 10 projects you opened or saved, the latest first, with their folders. If a file isn't there any more, the IDE says so and asks whether to take it off the list (its drive may just not be connected). The list is kept between sessions and shared by all open windows.

With any of the installers, a double-click on a file opens it in RhubarbPi Studio, and so does giving it on the command line (on Linux `rhubarbpi-studio Conveyor_demo.piproj`, on macOS `open Conveyor_demo.piproj`). A `.piproj` project replaces the open project; if that one has unsaved changes, the IDE asks first. A `.pilib` library opens in the Libraries panel, beside the project.

If the IDE is already open, the file goes to that window, which comes to the front, instead of opening a second window. On Linux and Windows, starting the IDE from the applications menu or the Start menu, without a file, still opens a new window, so you can work on two projects side by side; files you open later go to the window that was opened first, or once that one is closed, to the next IDE you start. On Linux the running IDE takes files through a socket in `$XDG_RUNTIME_DIR`, on Windows through a named pipe, and on macOS Finder sends them itself.

## Running programs on a device

Which pin does what is set in **Device configuration** (project tree): pick the board, then a mode for each GPIO.
Addresses are assigned automatically, and each pin can be given a PLC tag.

![Device configuration for a Pico: GPIO table with digital inputs and an output, each with its address and tag, and the mode list open](docs/screenshots/device-config.png)

The IDE compiles the project into a program image and downloads it over the network
(Raspberry Pi) or USB (Pico). The device stores it, and after a power cut it comes back
in the state it was left in (RUN or STOP). Open **🔗 Device** in the toolbar, enter the Pi's address or pick
the Pico's USB port, then **Connect**, **Download** and **Run**.
The panel shows RUN/STOP, cycle times, faults, and whether the device runs the same program as the project.

A download to a Raspberry Pi also stores the project itself on the Pi (runtime v0.15.0 or newer), so it can be read back
on another computer: make or open a project for a Raspberry Pi, connect to the Pi, and choose **📂 Upload from Pi**. The PLC keeps running.

- The Pi's port 7878 has no login: **anyone on that network can read the stored project**, as they can already load or stop its program.
- For that reason, the OPC UA and Wi-Fi passwords and the web page's PinCode are not stored. After an upload the IDE lists
  what to type again, and the project doesn't compile without them (except the Wi-Fi password, which a Pi doesn't use).
  A password written in the program's code or in a comment is stored with it.
- With an older runtime the download works as before, without the project. A download from an older IDE removes the stored one.

When the device runs this project's program, the IDE goes online with it (the status bar says
**● Online: device …**). The editors show power flow and values, and watch tables and trends work
on the device just as they do on the simulator. Otherwise, a running simulation is the online source.

![Device panel connected to a Raspberry Pi runtime: program downloaded and in RUN, the same as the project, with the IDE online](docs/screenshots/device.png)

![Device panel connected to a real Raspberry Pi Pico over USB (/dev/ttyACM0): Conveyor demo in RUN, the same as the project, with live values from the Pico's analog input in the ladder editor](docs/screenshots/device-pico.png)

![Trend recorded by a real Pico, every PLC cycle: the onboard LED blinking every 500 ms, and the noise on its unconnected analog input (GPIO26) in raw counts and in percent](docs/screenshots/trend-pico.png)

![Triggered trend on a real Pico: armed to record when the analog input rises above 5250, with half of a 1-second window before the trigger; the spike that fired it lines up with the onboard LED switching on](docs/screenshots/trend-pico-triggered.png)

![Watch table online with a real Pico: live values of the analog input and its scaled percentage, and four memory values written to the Pico with Modify all ticked (1234, 16#00FF, TRUE and -50000, read back as 16#FFFF3CB0)](docs/screenshots/watch-pico.png)

![ST editor online with a real Pico: a 500 ms supervision block with live values from the board, such as the level from its analog input, the alarm and state, and a counter counting up](docs/screenshots/st-pico.png)

![Ladder editor online with a real Pico: power flow in green through the conveyor call, the scaling of the analog input (Level = 5117, 18.5 %), and the heartbeat rung driving the onboard LED](docs/screenshots/ladder-pico.png)

### Raspberry Pi

The runtime is one static binary: download it (see [Download](#download)), or cross-compile it yourself (no toolchain needed on the Pi):

```bash
rustup target add aarch64-unknown-linux-musl     # 64-bit Raspberry Pi OS
cargo build --release -p plc-runtime-pi --target aarch64-unknown-linux-musl
scp target/aarch64-unknown-linux-musl/release/plc-runtime pi@raspberrypi.local:
```

For 32-bit Raspberry Pi OS use `armv7-unknown-linux-musleabihf`. On the Pi:

```bash
sudo ./plc-runtime --install    # as a service, started now and at every boot, with the operational panel
sudo ./plc-runtime              # or just run it: TCP port 7878, program kept in /var/lib/plc-runtime
./plc-runtime --help            # --port, --bind, --data, --no-gpio, --serial, --name, --panel-port, …
```

Without root, the program is stored in `~/.local/share/plc-runtime`. The user needs to be in the `gpio` group.
`--no-gpio` runs anywhere, without touching pins; it is handy for trying the IDE against `127.0.0.1`.
`--install` copies the program to `/usr/local/bin/plc-runtime`, adds the systemd unit `plc-runtime` (an existing one is
kept as it is) and restarts the service, so a running PLC program restarts too. Other options given with it, such as
`--name "Pump station 1"`, go to the service.

**Operational panel (runtime v0.13.0 or newer).** The runtime has a panel for the Pi's own screen: PLC name, address and type, the version of the
runtime (v0.15.0 or newer), the name of the loaded program, RUN and STOP, and the runtime's messages (newest first). It is part of `plc-runtime`, so it is loaded,
updated and started with it. After `--install`, it opens in a window when the Pi's desktop starts, and from the menu
as **RhubarbPi panel**; this needs Chromium (part of Raspberry Pi OS with desktop) or another browser.

- RUN takes two presses, because it switches outputs on; it does a warm restart, as after power-on. STOP acts at once.
- The PLC name is the Pi's host name, unless the runtime is started with `--name`.
- Only the Pi itself can open the panel, at `http://127.0.0.1:7880/`. With `--panel-bind 0.0.0.0` other computers can
  too, by the Pi's IP address or `.local` name. There is no password: anyone on that network can then press RUN and STOP.
- `--panel-port` changes the port, and `--no-panel` leaves the panel out.
- On a Pi whose service already runs an older version: update it from the IDE (**Device ▸ Update runtime…**), then run
  `sudo plc-runtime --install` once on the Pi for the window. The PLC keeps running.

Digital inputs and outputs work on any free GPIO. PWM outputs are offered on GPIO12, 13, 18 and 19, the pins marked
PWM0/PWM1 on the Pi. The Pi has no analog inputs.

![Device configuration for a Raspberry Pi 4: GPIO table with header pin numbers and alternate functions (I2C, SPI, UART, PWM), two digital inputs, a PWM output at 1000 Hz on GPIO12 and a digital output; the mode list is open, with Analog input and PWM output greyed out for GPIO4](docs/screenshots/device-config-pi.png)

![Device panel connected to the Raspberry Pi runtime over TCP: RUN, program "Conveyor demo" the same as the project, cycle statistics, and the log of the download and cold restart. For this screenshot the runtime ran on a PC with --no-gpio (address 127.0.0.1), not on a Pi](docs/screenshots/device-pi.png)

![Watch table for a Raspberry Pi 4 target, running in the simulator: live GPIO inputs and outputs with the motor running and its run time, plus three ticked rows written with Modify all ticked (the Fan_speed PWM output at 20736, %MW10 = -1234 read back as 16#FB2E, and %M12.0 = TRUE)](docs/screenshots/watch-pi.png)

![Trend for a Raspberry Pi 4 target, recorded in the simulator: the motor starts and its run time ramps up, the Fan_speed PWM output steps from 0 to 13824 and 27648 as it is written from a watch table, then the motor stops and the fan goes back to 0](docs/screenshots/trend-pi.png)

![ST editor for a Raspberry Pi 4 target, online with the simulator: a 500 ms block that ramps the fan up while the motor runs, with live values in the column beside the code (fan at 62.5 %, Fan_speed PWM output at 17280, state 1 "ramping up") and the same output as a bar in the simulator panel](docs/screenshots/st-pi.png)

![Ladder editor for a Raspberry Pi 4 target, online with the simulator: power flow through the conveyor call, the heartbeat LED rung, and a status lamp on GPIO26 with a parallel branch (lit while the motor runs, blinking while Stop is open); the simulator panel shows the same outputs](docs/screenshots/ladder-pi.png)

### Raspberry Pi Pico / Pico 2

The firmware can be downloaded ready-built (see [Download](#download)). Its source is in `runtimes/pico`, outside the workspace because it builds for the microcontroller:

```bash
cd runtimes/pico
rustup target add thumbv6m-none-eabi thumbv8m.main-none-eabihf
cargo build --release                                          # Pico (RP2040)
python3 uf2.py target/thumbv6m-none-eabi/release/plc-runtime-pico plc-pico.uf2
cargo build --release --target thumbv8m.main-none-eabihf --no-default-features --features rp2350   # Pico 2
python3 uf2.py target/thumbv8m.main-none-eabihf/release/plc-runtime-pico plc-pico2.uf2
cargo build --release --features wifi                          # Pico W: Wi-Fi for TPO_WebServer
python3 uf2.py target/thumbv6m-none-eabi/release/plc-runtime-pico plc-picow.uf2
cargo build --release --target thumbv8m.main-none-eabihf --no-default-features --features rp2350,wifi   # Pico 2 W
python3 uf2.py target/thumbv8m.main-none-eabihf/release/plc-runtime-pico plc-pico2w.uf2
```

The Wi-Fi builds need the CYW43439 firmware files in `runtimes/pico/cyw43-firmware` (see the README there).

Hold BOOTSEL while plugging in the Pico and copy the `.uf2` file onto the drive that appears.
The Pico then shows up as a USB serial port (`/dev/ttyACM0`); your user must be in the `dialout` group.

Later updates can go through the IDE: **Device ▸ Update runtime…** checks that the `.uf2` file fits the project's
board (Pico, Pico W, Pico 2, Pico 2 W), restarts the Pico into its bootloader (firmware 0.4 or newer; with older
firmware, hold BOOTSEL while plugging it in), copies the file onto the RPI-RP2 drive and connects again. The
program stored on the Pico stays. On Linux the drive must be mounted (most desktops do it by themselves).
The same button sends a new `plc-runtime` to a Raspberry Pi (0.4 or newer): it checks the CPU (aarch64 or armv7),
replaces its own file and restarts, so the runtime's folder must be writable by the user it runs as.

On the Pico, the program is stored in the last 52 KiB of flash (132 KiB on the Pico 2).
Supported I/O: digital in/out, analog in (GPIO26–28, 0..27648), hardware PWM, servo outputs, quadrature encoders
and stepper drivers. Encoders and steppers run on the Pico's second core, so the PLC scan never makes them miss a
count or a step.
Limits: 48 KiB program and 48 KiB PLC memory on the Pico; 128 KiB each on the Pico 2. The wireless chip of a Pico W
or Pico 2 W is used only by the Wi-Fi firmware, and only once a program with a web server is downloaded. The IDE's
Device panel shows its Wi-Fi status after the runtime name (joining, why a join failed, or the address it got).
If the firmware crashes or stops responding, it restarts in safe mode (PLC in STOP, Wi-Fi off) and the Device panel
says why; starting the PLC runs the program again, and unplugging the Pico returns fully to normal.

## What the IDE does

![PLC tag table with names, types, addresses, comments and the GPIO each input or output is wired to; a Setpoint word at %MW0 is flagged in red, and the inspector warns that it overlaps the Blink bit at %M0.0](docs/screenshots/tags.png)

- **Project tree:** device, program blocks, technology objects, PLC tags and PLC data types. Right-click to rename, delete or create an instance DB.
- **More room to work:** the arrows beside the project tree and the right-hand panels (simulation, device, libraries) fold them into a thin strip and back; folded panels keep running.
- **Blocks:** OB (program cycle, startup, up to 3 cyclic interrupts with interval and phase), FB, FC, DB (global or instance) and UDT.
- **DB from a data type:** right-click a PLC data type › Create DB (or the button on its page, or Add new block › DB ›
  Type). The DB has the type's members and follows later changes of the type; each simple member can have its own start
  value in the DB, and Retain keeps the whole DB over a warm restart.
- **Block interface editor:** Input, Output, InOut, Static, Temp, Constant and the FC return type, with only the sections each block type allows.
- **Ladder editor:** contacts (NO/NC/P/N), coils (normal, negated, S, R), parallel branches, boxes (TON/TOF/TP, CTU/CTD, compare, MOVE, math, SHL/SHR, SWAP) and FC/FB calls.
  - The ribbon has MOVE as a button of its own, and separate menus for boxes, **Call block** and **Technology** objects.
  - SHL/SHR shift an Int, DInt, Word… by N bits (SHR keeps the sign of Int and DInt, as in TIA Portal); SWAP reverses the bytes of a 16- or 32-bit value (high byte first ↔ low byte first). Both are also ST functions.
  - Operands are edited in place, with suggestions that go on after every `.` and `[`: through structures, DBs, block instances and arrays, at any depth.
  - Double-click a call box to open its FC or FB.
  - Inserting a timer creates its instance DB, or a static multi-instance when the timer is inside an FB.
  - Call boxes follow changes to the called block's interface.
- **ST/SCL editor:** syntax highlighting, line numbers, errors marked per line, and snippets. Double-click the name in a call to open its FC or FB (for an instance, its FB).
- **Device configuration:** a GPIO table for each board (Pi 4/5/Zero 2 W, Pico/Pico W/Pico 2/Pico 2 W).
  - Pins map to digital in/out, analog in, PWM or servo output, with pull-up/down and invert options.
  - Encoders (A/B) and steppers (STEP/DIR) take two pins; the second is picked on the first pin's row.
    An encoder's count is a DInt at `%ID128…` (4 counts per line, up when A leads B). A stepper has a target
    position (`%QD128`) and a speed in steps/s (`%QD132`) as outputs, and the steps made so far (`%ID128`) as an
    input; the device makes the pulses (up to 50 kHz) and stops exactly on the target. Up to 15 encoders and
    steppers in all.
  - A servo output sends 50 Hz pulses; its word (`%QW`) is the pulse width in µs. On a Pico, two pins on the
    same PWM slice (GPIO 0/1, 2/3, … 14/15, 16/17, …) must run at the same frequency, so a servo and a 1 kHz PWM
    output can't share one.
  - A NeoPixel channel drives a string of WS2812B LEDs, set from its `TPO_NeoPixel` object (no process image
    address). On a Pico, any pin and up to 4 strings; on a Raspberry Pi, one string on GPIO10 (SPI0 MOSI:
    enable SPI with `sudo raspi-config`).
  - A serial port (UART) carries the telegrams of a `TPO_Serial` object (no process image address): TX on the
    chosen pin and RX on the next. On a Pico, TX on GPIO0, 12 or 16 (UART0) or GPIO4, 8 or 20 (UART1), up to 2
    ports; on a Raspberry Pi, GPIO14/15 (`/dev/serial0`: enable the serial port and turn off its login shell with
    `sudo raspi-config`; `--serial PATH` picks another device, such as a USB adapter).
  - Addresses (`%I0.0`, `%Q0.0`, `%IW64`, `%QW64`) are assigned automatically, and tags follow their pin when addresses shift.

  ![Device configuration for a Pico with a stepper on GPIO10 (DIR on GPIO11) using %QD128 target, %QD132 speed and %ID128 position, each with a tag; a KY-040 knob on GPIO12/13 at %ID136, a belt encoder on GPIO18/19 at %ID144, and the second pins shown as "DIR of GPIO10" and "B of GPIO12"](docs/screenshots/device-config-motion.png)
- **PLC tag table:** checks that each tag's type matches its address width, and flags overlapping addresses.
- **System tags:** built-in, read-only Bools that work in any block, quoted or not, with no tag table entry
  (like the system and clock memory of a TIA Portal CPU): `_Always_On`, `_Always_Off`, and the clocks
  `_Clock_30ms`, `_Clock_100ms`, `_Clock_1s` and `_Clock_2s`, which are TRUE for the first half of their period.
  The tag table lists them with their live values. Programs that use them need firmware or a Pi runtime
  v0.3.0 or newer; programs without them still run on v0.2.0.
- **Date and time:** `Date` and `Time_Of_Day` (`TOD`) data types with literals `D#2025-06-30` and `TOD#08:30:00.5`,
  compared and moved like other values and converted with `X_TO_Y` (`TOD_TO_DINT` gives ms since midnight).
  The system tags `_TOD`, `_Date`, `_Weekday` (1 = Sunday … 7 = Saturday) and `_Time_Valid` give the local date and
  time, in the time zone set in Project properties (UTC offset, and European or North American summer time).
  A Pico W gets the time from the network (NTP, pool.ntp.org) once on Wi-Fi; a Raspberry Pi uses its system clock
  while NTP keeps it synchronised (Ethernet or Wi-Fi); the simulator uses the PC's clock. Programs that use
  these tags need firmware or a Pi runtime v0.4.0 or newer.
- **Setting the clock from the program:** without network time (a Pico without Wi-Fi, a Pico W or Pi off the network)
  the program can set the date and time with `SET_CLOCK` (ST: `#status := SET_CLOCK(DATE := "SetDate", TOD := "SetTime");`,
  ladder: Box › Date & time › SET_CLOCK). DATE and TOD are local time in the project's time zone. RET_VAL is 0 when
  the clock was set, 1 when the device has network time (which always wins, so nothing changes) and 2 for a date
  before 2024 or a time of day past 24:00. Call it once, on an edge (P contact, R_TRIG): a call every scan sets the
  same time again and again, so the clock stands still. The IDE also sends the PC's time when it connects to a
  device without network time. A time set this way runs on until a power cycle (no battery clock). Needs firmware
  or a Pi runtime v0.7.0 or newer.
- **Block transfer, `COM_Read` and `COM_Write`:** copy a number of bytes between IO addresses and a DB, like DPRD_DAT and
  DPWR_DAT in TIA Portal, for Profinet telegrams and any other data in the inputs and outputs.
  Ladder: Box › Communication. ST: `#status := COM_Read(LADDR := %IB4, LEN := 12, RECORD => "Drive_DB");` and
  `#status := COM_Write(LADDR := %QB4, LEN := 12, RECORD := "Drive_DB");`.
  - LADDR is the first byte, a constant: `%IB4` / `%QB4`, a tag there, or just `4`. LEN is a constant number of bytes; leave it out
    for the whole record. RECORD is a DB, or a structure or array in one (a DB made from a data type fits well).
  - To use one FC or FB for several devices (IDE v0.14.0 or newer), give it an Input of type `HW_IO` and connect that to LADDR
    (`COM_Read(LADDR := #Laddr_In, …)`). In the call, connect a tag at the device's first byte (e.g. `"Drive1_In"` at
    `%IB4`), `%IB4` or `4`: the block gets the address, not the value there. It can pass the address on to a block it
    calls. For the data, use an InOut of a PLC data type. Every address is checked at the call that gives it.
  - The record is laid out as in a Siemens DB with standard access, so device manuals can be followed as they are: Bools
    are packed eight to a byte, larger values, structures and arrays start at an even byte, and Profinet numbers are
    turned around from high byte first. IO that isn't Profinet is read the way a tag at the same address is.
  - RET_VAL (Int) is 0 when all is well, 16#80A0 (-32608) when a Profinet device read from has no valid inputs, and
    16#80A1 (-32607) when a device written to isn't connected. Other IO always gives 0, and so does the simulator.
    Using RET_VAL needs a runtime v0.10.0 or newer; without it the blocks run on older ones too.
- **Pico W network address:** the web server's page sets whether the Pico W gets its address by DHCP or uses a fixed
  address (subnet mask, gateway and DNS server). A Raspberry Pi uses the network settings of Raspberry Pi OS.
- **Live checking:** an inspector lists errors and warnings; click one to jump to it.
- **Compiler (Ctrl+B):** compiles ladder and ST to bytecode for the PLC virtual machine. Type errors are reported with their line or network.
  - ST supports IF/CASE/FOR/WHILE/REPEAT, arrays, UDTs, FC calls with return values, FB and timer instances, `X_TO_Y` conversions, and math/limit/shift functions.
  - Integers wrap like on a real PLC (Int 32767 + 1 = -32768); implicit conversions only widen.
  - Strings are not supported yet.
- **Simulator (F5):** runs the program in real time inside the IDE.
  - Run, Stop, warm Run and cold Reset; adjustable cycle time; cyclic interrupt OBs run on their schedule.
  - Toggle or push the digital inputs, slide the analog inputs, and see the outputs as lamps.
  - **Monitor:** ladder wires show power flow (green = powered); operands show their values. ST blocks get a value column beside the code. Inside an FB, values come from the instance it was last called with.
  - Runtime faults (division by zero, array index out of range, a cycle that runs too long) stop the PLC and point to the line or network.
  - **Download** reloads a changed program; the simulated inputs keep their state.

  The panel follows the target. On a Pico it has analog inputs on sliders; on a Raspberry Pi, which has none, it has
  only digital inputs, and PWM outputs show their duty cycle as a bar.

  <img src="docs/screenshots/simulator.png" width="380" alt="Simulator panel for a Pico in RUN with a 10 ms cycle: Start and Stop inputs with push buttons and a toggle, the Level analog input on a slider at 18000, and the Motor and Led outputs lit as green lamps">
  <img src="docs/screenshots/simulator-pi.png" width="380" alt="Simulator panel for a Raspberry Pi 4 in RUN: Start and Stop digital inputs on GPIO2 and GPIO3, the Motor output lit, and the Fan_speed PWM output on GPIO12 shown as a bar at 18432 of 27648">

- **Watch tables (VAT):** named tables of operands (`"Motor"`, `%MW10`, `"Data".motors[2].speed`), saved with the project.
  Each row shows its live value and can be modified on its own; "Modify all ticked" writes several at once.

  <img src="docs/screenshots/watch-modify.png" alt="Watch table after Modify all ticked: the four ticked memory rows now read back the values written (16#04D2 for 1234, 16#00FF, TRUE, 16#000186A0 for 100000), next to live tags such as Motor and the motor run time">

- **Trends:** named charts of up to 4 tags, recorded every PLC cycle (on the device too, by the runtime itself), one lane per tag.
  - Record continuously (scrolling window), or arm a trigger on a tag: rising/falling edge, or a value rising above or falling below a limit.
  - Set the recording length and how much of it comes before the trigger. Hover the chart to read the values at that moment.
- **Technology objects (TPO):** ready-made objects in their own folder of the project tree, like technology objects
  in TIA Portal. Each one is a DB holding its configuration; call it from ladder (Box ⏷ › Technology objects)
  or from ST. Its page shows the object as a box with live values on its pins, the configuration (start values,
  and while online a Write button to change a value in the running PLC), and the servo outputs it can drive.
  - **Ramp function generator (`TPO_RFG`):** ramps SP_Out towards the setpoint SP, at AccRate moving away from 0
    and DecRate moving towards it (units per second), limited to MinValue..MaxValue. Run off ramps down to 0;
    Disable skips the ramp. At_SP is TRUE when the output has reached the setpoint.
  - **RC servo (`TPO_RCServo`):** moves a hobby servo to Position at limited speed, in degrees (0..Range) or
    percent. Pulse is the pulse width in µs (MinPulse..MaxPulse, 1000..2000 by default): connect it to a servo
    output. Move off holds the position; InPos and ActPos report where it is.
  - **Stepper motor (`TPO_Stepper`):** positions a stepper on a step/direction driver (A4988, DRV8825, TMC…) in
    units of your choice (StepsPerUnit), with MaxSpeed, Acc and Dec. Move goes to Position and stops exactly on
    the step; Jog_Fwd/Jog_Bwd run at JogSpeed; Home makes the current position HomePos. Connect ActSteps, Target
    and Speed to a Stepper channel: inserting the box in ladder does it for you when there is one.
  - **Encoder, dial type (`TPO_EncDial`):** a knob such as a KY-040 steps Value by Step per click, between
    MinValue and MaxValue, stopping or wrapping at the ends; Set loads SetValue.
  - **Encoder, motor/machine position (`TPO_EncPos`):** turns an encoder count into Position and Velocity in
    units (CountsPerUnit), with homing and a smoothing filter.
  - **NeoPixel LED string (`TPO_NeoPixel`):** up to 300 WS2812B LEDs. Mode picks the effect: solid Color,
    blinking between Color and Color2, a bar graph of Value % (the LED at the edge partly lit), a chase, a
    rainbow, or manual, where Set stores Color in LED Index (-1 = all). Brightness scales every colour (mind the
    5 V supply: about 60 mA per LED at full white); Speed sets the blink, chase or rainbow rate; ColorOrder is
    GRB or RGB. The page picks the NeoPixel channel it drives. The device sends the colours only when they
    change, in the background (PIO and DMA on a Pico, SPI on a Pi), so a long string doesn't slow the scan.
  - **Serial communication, RS232 (`TPO_Serial`):** exchanges telegrams of 1 to 50 words with another device.
    The settings are the baud rate, byte size (7 or 8 bits), parity, stop bits, the number of words (the same
    both ways), the checksum, the send and receive DBs (global DBs, by number; their first Words words are the
    data), and a timeout. A rising edge of Send sends the words of SendDB; a good telegram received is copied
    into RecvDB and sets NewData for one call. Valid is TRUE while the last telegram received was good (and
    came within Timeout); GoodCount, BadCount and SentCount count telegrams, and Reset clears them. The pins are
    3.3 V: for RS232 levels put a converter such as a MAX3232 in between. The telegram, with 8 data bits:

    ```text
    STX (02) | N | word 1 high byte, low byte | … | word N | checksum | ETX (03)
    ```

    With 7 data bits the same bytes go as uppercase hex text: `:` N, the words and the checksum in hex, then
    CR LF. The checksum covers N and the data bytes: an 8-bit sum, an 8-bit XOR, or a CRC-16/Modbus (two bytes,
    low byte first). A telegram with the wrong length, checksum or framing, or cut off for longer than 20
    character times (at least 50 ms), counts as bad and leaves RecvDB as it was. Needs firmware or a Pi runtime
    v0.3.0 or newer.
  - **Web server (`TPO_WebServer`):** serves a page listing the tags you choose (tags, DB members, addresses),
    refreshed every second, for a phone or PC on the same network. Tags marked writable get a field (TRUE/FALSE
    buttons for a Bool) to change them; changes land between two PLC cycles, only in RUN and while Enable is
    TRUE. PinCode (up to 8 digits) asks for a PIN before a change; after 5 wrong PINs, changes are refused for
    30 s. Port is 80 by default. Outputs: Active (on the network), Written (one call after a change), Requests,
    Writes, and Address (the IPv4 address, 16#C0A80105 = 192.168.1.5). The same values are JSON at `/api/tags`;
    `POST /api/write` with `tag=<name>&value=<v>&pin=<PIN>` changes one. One web server per program, on a
    Raspberry Pi (on its own network connection), or on a Pico W or Pico 2 W, which joins the Wi-Fi network set
    on the object's page (the password is saved in the project and sent with the program) and lights its LED
    while connected. It is plain HTTP without login: use it on a network you trust. Needs a Pi runtime v0.3.0
    or newer, or the Pico W / Pico 2 W firmware (the files with a W).
  - **OPC UA server (`TPO_OPCUA`):** makes the tags you choose available to OPC UA clients (SCADA, HMIs, other
    PLCs, UaExpert, or the [pi_opcua](https://github.com/gbilodeau007/pi_opcua) test client). Each tag is a
    variable `ns=2;s=Tags.<name>` in the folder Objects ▸ <project> ▸ Tags, with its PLC type (Bool, Int,
    Real, Word…; a Time is a DInt of ms); clients can read and subscribe to it, and change the writable ones
    while the PLC is in RUN and Enable is TRUE (otherwise writes are answered BadOutOfService). Values follow the
    PLC every 50 ms; a write lands between two cycles. Port is 4840 by default. Security 0 lets clients connect
    without security or signed and encrypted (Basic256Sha256, Aes128/Aes256); 1 allows signed and encrypted
    connections only. With a user name and password set on the object's page, clients must log in; without
    one, access is anonymous. Client certificates are trusted automatically; the server's certificate lists the
    Pi's name and addresses and is made again when they change. Outputs: Active (listening), Written, Writes and
    Address. One OPC UA server per program, on a Raspberry Pi only (runtime v0.5.0 or newer); the Pico can't run
    it.
  - **Modbus TCP server (`TPO_ModbusServer`, slave):** lets Modbus TCP clients (SCADA, HMIs, other PLCs,
    gateways) read and write the PLC, laid out as a Siemens MB_SERVER does: coils are the outputs (coil 0 =
    `%Q0.0`, 2048 coils), discrete inputs the inputs `%I`, input registers the input words `%IW`, and holding
    registers the words of the DB chosen in HoldDB (register *n* is its bytes 2*n* and 2*n*+1), or `%MW0`… with
    no DB. DInt, Real, DWord and Time members take two registers, high word first (WordOrder 1: low word first);
    LReal and LInt four. Function codes 1–6, 15 and 16; any unit identifier is answered. Requests are answered
    between two cycles; writes are taken in RUN while Enable is TRUE, otherwise clients get exception 6 (busy).
    Port 502 by default (the runtime runs as root as a service). Outputs: Active, Written, Requests, Writes and
    Address. Modbus has no login: use it on a network you trust. One per program.
  - **Modbus TCP client (`TPO_ModbusClient`, master):** reads and writes another Modbus TCP device (a drive, a
    meter, remote I/O, another PLC), like MB_CLIENT. On its page you set the server's address and list up to 32
    jobs: read coils, discrete inputs, holding or input registers, or write coils or holding registers (FC 5/6
    for one item, 15/16 for more), each from or to a PLC operand: consecutive bits from an I/Q/M address or
    consecutive Bools of a DB for coils, and words for registers (through the following members of the DB, with
    32- and 64-bit members ordered as WordOrder says). The jobs run one after the other every Interval ms (or
    once per rising edge of Req with Interval 0) while the PLC is in RUN and Enable is TRUE. Outputs: Connected,
    Done, Error, Status (0 OK, 1–255 the server's exception, 16#8001 cannot connect, 16#8002 timeout, 16#8003
    connection closed, 16#8004 bad answer, 16#8005 host not found), Rounds and Errors. The client reconnects by
    itself. Up to 8 clients per program. Both Modbus objects need a Raspberry Pi with runtime v0.6.0 or newer;
    the Pico can't run them.
  - **EtherNet/IP adapter (`TPO_EtherNetIP`):** makes the Pi a remote I/O device of an Allen-Bradley Logix controller
    or another EtherNet/IP scanner. The controller opens one cyclic (implicit, class 1) connection; the bytes of SendDB
    go to it and its outputs come into RecvDB, up to 496 bytes each way, every RPI (2 ms to 3.2 s). In Studio 5000 it is
    a Generic Ethernet Module with Comm Format *Data - DINT*; the object's page shows the instances (100 in, 150 out)
    and sizes to enter. In STOP or with Enable FALSE the connection ends, so the controller sees a module fault; when
    the controller is lost or leaves Run mode, RecvDB goes to zero (or stays, with OnLoss 1). Outputs: Active,
    Connected, Run, LastError (why a connection was refused), Controller and Opened. One adapter per program, on TCP
    port 44818 and UDP port 2222, on a Raspberry Pi with runtime v0.16.0 or newer. The device has no ODVA vendor number
    (it answers 0, or what you set in VendorID) and no EDS file, and it was **not tested with a real controller yet**.
    EtherNet/IP has no login: use it on a network you trust, and not for safety functions.
  - **PROFINET device (`TPO_Profinet`):** makes the Pi an IO device (I-device) of another controller such as a SIMATIC
    S7, also while it controls PROFINET devices of its own on the same port. The controller gets SendDB as its inputs
    and its outputs come into RecvDB, up to 512 bytes each way, every 2 to 512 ms (real-time class 1). The object's
    page has **Export GSD…** for the GSDML file that the controller's engineering tool needs; export it again when the
    variables of either DB change, or the controller is told that the modules differ (LastError 3). Numbers go high
    byte first.
    **It needs a vendor ID and a device ID of your own**, which PROFIBUS & PROFINET International gives to
    manufacturers: both start empty, and until they are set the device doesn't run and no GSD file is written. The name
    of station is the project's and the IP address the Pi's own: enter the same in the controller's project; a
    controller that wants to give others is refused (LastError 4 or 5). In STOP the connection stays with the data
    marked bad; when the controller is lost or in STOP, RecvDB goes to zero (or stays, with OnLoss 1). One per program,
    one controller at a time, on a Raspberry Pi with runtime v0.16.0 or newer; not in the simulator, no IRT, no
    PROFIsafe. It was tested only on a simulated network and between two programs on one PC, **not with a real
    controller or engineering tool yet**.
  - **Modbus RTU master (`TPO_ModbusRTUMaster`):** reads and writes the slaves on an RS-485 or RS-232 line (drives,
    meters, remote I/O). On its page you set the Pi's serial port and list up to 32 jobs as for the TCP client, each
    naming its slave (1–247; 0 writes to all of them), so one object serves the whole line. When a job fails the
    others still run: FailedJob and Status tell of the first one, and a slave that doesn't answer is not asked again
    in that round. Baud (19200), Parity (even), StopBits (1), Interval and Timeout can be changed online. Outputs:
    PortOpen, Done, Error, Status (0 OK, 1–255 the slave's exception, 16#8002 timeout, 16#8004 bad answer, 16#8006
    port can't be opened or was lost, 16#8007 bad checksum), Rounds, Errors and FailedJob.
  - **Modbus RTU slave (`TPO_ModbusRTUSlave`):** answers a master on such a line, with the same tables as the Modbus TCP
    server, under the slave address in UnitId. Outputs: Active, Written, Requests, Writes and Errors (bad frames).
    For both: the port is `/dev/ttyUSB0` for a USB adapter (or its lasting name under `/dev/serial/by-id/`), or
    `/dev/serial0` for GPIO14/15 with a transceiver, with the login shell turned off on it in `raspi-config`. The
    adapter must switch between sending and receiving by itself and not echo what it sends; there is no output for a
    DE/RE pin. A port that is unplugged is opened again by itself. Up to 8 objects, each with its own port, on a
    Raspberry Pi with runtime v0.16.0 or newer (an older one refuses the program); the Pico can't run them.
  - **EtherNet/IP client for Allen-Bradley tags (`TPO_LogixClient`):** reads and writes tags of a Logix controller
    (ControlLogix, CompactLogix) by name. On its page you set the controller's address and list up to 32 jobs, each
    reading or writing one AB tag (`Speed`, `Line[2].Motor.Run`, `Program:MainProgram.Count`) from or to a PLC operand:
    BOOL, SINT, INT, DINT or REAL, or part of an array (up to 100 DINT or REAL, 200 INT, 400 SINT, 3169 BOOL per job).
    Strings, whole structures and single bits of an integer are not supported. Nothing is configured in Studio 5000, but
    the tags' External Access must allow it. Slot is the CPU's slot in its rack (0 for a CompactLogix). The jobs run one
    after the other every Interval ms (or once per rising edge of Req with Interval 0) while the PLC is in RUN and
    Enable is TRUE; a write job writes in every round. Outputs: Connected, Done, Error, Rounds, Errors, FailedJob (which
    job failed) and Status (0 OK; low word 1–255 the controller's CIP status, high word its extended status; 16#8001
    cannot connect, 16#8002 timeout, 16#8003 connection closed, 16#8004 bad answer, 16#8005 host not found, 16#8006
    session refused, 16#8007 other data type). Up to 8 clients per program, on a Raspberry Pi only (runtime v0.15.0 or
    newer; an older one refuses the program). EtherNet/IP has no login: use it on a network you trust. **Not tested with
    a real controller yet**, only with simulated ones (ours and cpppo); `cargo run -p plc-logix --example logix_sim` starts a simulated one.
  - **CSV files (`TPO_CSV`):** writes records of a DB to CSV files on the Pi and reads them back: a log for a
    spreadsheet, or recipes from one. On its page you choose the records: a DB or a member of one. An array gives a row
    per element, anything else one row, and each member of the data type is a column (inner ones as `motor.speed`; an
    Array of Char is a text). A rising edge of Req does what Mode says: 1 Create (a new file with the column names;
    an error if it exists), 2 Append (makes the file if there is none), 3 Overwrite, 4 Read (Rows records from Row
    on; 0 = as many as the DB holds), 5 Delete. The file name can hold `{date}`, `{time}`, `{no}` (the FileNo input;
    `{no:4}` with leading zeros) and `{name}` (an Array of Char of the program), so `log_{date}.csv` starts a file
    every day. Separator comma, semicolon or tab; decimal comma; header row or not; a date and time column if wanted.
    With a header, columns are read by name in any order, and appending checks them. A read is all or nothing: a value
    that doesn't fit changes no record. The records written are those at the end of the cycle of Req, and the
    file work is done beside the scan: Busy, Done, Error, Status, RowsDone, FileRows, ErrorRow, and Missed (requests that
    came while Busy, not carried out). Status: 16#8001 bad Mode, 8002 bad file name, 8003 no such file, 8004 it exists,
    8005 over 10 MB, 8006 folder full (100 MB or 1000 files), 8007 disk nearly full (100 MB are left free), 8008 other
    columns, 8009 a value doesn't fit, 800A bad Row or Rows, 800B date not known, 800C refused by the system (its error
    number in the high word), 800D not a regular file. All files are in one folder, `csv` in the runtime's data
    (`/var/lib/plc-runtime/csv` as a service; copy them with `scp`); names with a folder in them and links are refused. The
    PLC never deletes a file by itself. A row appended in the last seconds before a power cut can be lost. In the
    simulator the files are in a folder of your computer, which the panel opens. Up to 16 per program, on a Raspberry Pi
    only (runtime v0.16.0 or newer; an older one refuses the program).
  - **Profinet IO (the Pi as IO controller):** the **🌐 Profinet IO** item under the PLC (Raspberry Pi projects
    only) is the hardware configuration for Profinet devices, as in TIA Portal. Install a device's GSDML file
    (or use FieldLink's library and its built-in sample device), add the device from the catalog, give it its
    name of station and IP address, and plug its modules into the slots. Each submodule's inputs and outputs get
    `%I`/`%Q` addresses from `%IB4` on, clear of the Pi's own I/O and of each other (and editable); **🏷 Create
    tags** adds a tag for each data item, typed from the GSDML (Unsigned16 → UInt, Float32 → Real, …). A
    FieldLink project (`.flproj`) can be imported, parameter records and all. The update time is 1–512 ms, with a
    watchdog factor. The runtime (v0.9.0 or newer) connects the devices over the Pi's Ethernet port (`eth0` by
    default; set on the page) after the program is downloaded: name resolution, IP address, connect,
    parameter records, then cyclic data. Inputs are copied into `%I` before each cycle and `%Q` sent after it;
    numbers are converted from Profinet's big-endian byte order, so `%IW4` holds an Unsigned16 as the device
    sends it. Inputs read 0 while a device is not connected or marks its data bad. While the PLC is in STOP,
    devices get zero outputs marked invalid (IOPS bad; runtimes up to v0.10.0 marked them valid), so a drive
    faults and stops, and needs its fault acknowledged afterwards. In RUN, stop a PROFIdrive drive by clearing
    ON with "control by PLC" (control word bit 10) still set: an all-zero control word makes it keep its last
    command. A lost device is connected again every 5 s; state changes are in the runtime's
    log. Online, with the Pi running this project's program, the page shows each device's state (running,
    connecting, error or offline, with the error, and the frames exchanged), and the device panel how many
    devices exchange data and which don't (runtime v0.9.1 or newer). Up to 32 devices. Built on [FieldLink](https://github.com/gbilodeau007/fieldlink_ProfiNet) (a git
    dependency at a release tag), which stays its own app for deeper device work. The simulator does not run
    Profinet (inputs read 0).
  - In the simulator, encoders get ◀ ▶ buttons (one click of a knob), a count to drag, and a spin rate; steppers
    move towards their target at the commanded speed; LED strings are drawn as they would light; a serial port
    loops its telegrams back to itself (TX → RX, on by default) and shows how many were sent, good and bad; the web
    server's page is served on this computer (http://127.0.0.1, on port 8080 if the object's port can't be used),
    with a link in the simulation panel; so is the OPC UA server (opc.tcp://127.0.0.1:4840/, or 4841–4849), whose
    address the panel shows, and the Modbus server (127.0.0.1:502, or 5020–5029 when 502 needs administrator
    rights). A Modbus RTU object uses a serial port of this computer, picked in the panel. Modbus and EtherNet/IP clients connect from this computer, so a simulated client can already talk to (and write to) the real device.

  ![Technology object page for a ramp function generator, online with the simulator: the TPO_RFG box with live values on its pins (SP 80, Run TRUE, SP_Out 80, At_SP TRUE), the table of inputs and outputs, and the configuration with AccRate 20, DecRate 40, MaxValue 100 and MinValue 0 units/s](docs/screenshots/tpo-rfg.png)

  ![Technology object page for a stepper motor, online with the simulator, mid-move: the TPO_Stepper box with Move TRUE, Position 140 mm and ActSteps 11324, braking at 1480 steps/s towards Target 11200; the configuration (80 steps/mm, 50 mm/s, 100 mm/s²) and the Stepper channel on GPIO10 + DIR GPIO11, marked connected. The simulator panel shows the stepper moving back at 1480 steps/s](docs/screenshots/tpo-stepper.png)

  ![Technology object page for a belt encoder, online with the simulator: the encoder spinning at 320 counts/s reads 8.0 mm/s at 40 counts/mm, at 32.75 mm from where it was homed; the page lists both Encoder channels, with GPIO18 + B GPIO19 marked connected](docs/screenshots/tpo-encoder.png)

  ![Technology object page for a NeoPixel string, online with the simulator: the TPO_NeoPixel box in bar-graph mode (Mode 3, green on dim blue) with Value 66.9 %, and its configuration of 10 LEDs at 30 % brightness. The simulator panel shows that string with six LEDs lit green and most of a seventh, and a second string of 24 LEDs in rainbow mode while the motor runs](docs/screenshots/tpo-neopixel.png)

  ![Technology object page for a serial link, online with the simulator: the TPO_Serial box with Enable, Valid and NewData TRUE, GoodCount 14, BadCount 0 and SentCount 26, and a picture of the telegram (STX, N, the words, checksum, ETX). The configuration shows 9600 baud, 8 data bits, no parity, 1 stop bit, 3 words, an 8-bit sum checksum, SendDB DB11 "Tx" and RecvDB DB12 "Rx". The simulator panel shows the port on GPIO0 with loopback on](docs/screenshots/tpo-serial.png)

  ![Technology object page for an RC servo following a tank level in percent: Move TRUE, Position 63.3 %, the ramped ActPos at 60.5 % and its 1605 µs pulse, the configuration with the unit set to percent, and GPIO16 listed as the servo output it drives; the simulator panel shows the same pulse as a bar](docs/screenshots/tpo-servo.png)

- **Global libraries:** `.pilib` files of blocks (OB, FB, FC, DB) and PLC data types to reuse across projects, like
  a global library in TIA Portal. Open the Libraries panel from the toolbar.
  - Right-click a block or data type in the project tree › Add to library. What it needs comes with it: the data
    types it uses, the FBs and FCs it calls, and the FB of an instance DB. Global DBs and tags stay behind.
  - Click Add beside a library item to copy it, with what it needs, into the project. Block numbers are kept when
    they are free. If the project already has an item of that name with different content, you're asked before it
    is replaced (and Ctrl+Z undoes it).
  - The open libraries are reopened at the next start.

  <img src="docs/screenshots/library.png" alt="Libraries panel beside the ladder editor: the Machine_parts library open, with the MotorData data type, the Conveyor FB, the Limit_pct FC and the RFG_1 technology object, each with an Add or Update button">

- **Help (F1):** a window over the IDE that you can move, resize and keep open while you work. Press F1 again to change its topic.
  - F1 opens it at what is selected: a contact, coil or box in ladder; the word under the cursor or highlighted in ST
    (a statement, function, timer, called block, address…); a technology object or block just clicked in the project
    tree. With nothing selected it is about the open editor.
  - **Help › Help contents** has every topic, with a search box.
  - A topic tells what the instruction does, its inputs and outputs with their types, limits and the devices or runtime
    version it needs, and shows a ladder and an ST example.
  - Your own FCs and FBs are in it too, with their comment and interface: write the comment under Properties, and one
    beside each parameter.

  ![Help window over the ladder editor at the topic of the selected TON box: what the timer does, its inputs and outputs with types and meaning, notes, and a ladder example; the contents and the search box are at its left](docs/screenshots/help.png)

- **Undo/redo**, and saving and loading `.piproj` files (pretty-printed JSON). Saves are atomic, and you're asked before unsaved changes are lost.

### Ladder shortcuts

| Key | Action |
| --- | --- |
| F1 | Help on the selection (in every editor) |
| Shift+F2 / Shift+F3 | Normally open / closed contact |
| Shift+F7 | Coil |
| Shift+F8 | Open a parallel branch around the selection |
| Enter or F2, double-click | Edit operand (inside a call box, a double-click opens the FC or FB) |
| Tab (while editing) | Accept the first suggestion, or what is there if it is a complete name |
| Del | Delete the selection |
| ← → | Previous / next element |

## CommTest: Modbus TCP, OPC UA and Profinet test tool

`rhubarbpi-commtest` is a separate desktop app, apart from the IDE, for looking at third-party devices before you
program the PLC to talk to them: what a device answers, at which addresses, in which word order, and how fast. It
uses the same Modbus TCP, OPC UA and Profinet code as the runtime.

```bash
cargo run --release -p plc-commtest
```

The IDE's Linux, Windows and macOS installers install it too (see above), or take it on its own from the release's `rhubarbpi-commtest-…` files.

**Modbus TCP tab (client/master)**
- Device address, port, unit ID and timeout. It reconnects by itself once a second when the device goes away.
- **Read blocks:** any number of coil, discrete input, holding or input register ranges, each polled at its own
  rate or read on demand. Each block shows the raw words in hex, and the values as Int, UInt, hex, binary, ASCII,
  or 32/64-bit Int, DInt and Real in any of the four word/byte orders (ABCD, CDAB, BADC, DCBA). Both the address
  (0-based) and the register number (40001…) are shown. Click a coil to flip it; ✏ copies a row to the Write panel.
- **Write:** one or more values, typed as in the read blocks (`12.5`, `1 2 3`, `16#FF`), with FC 5/6 for one value
  or FC 15/16 for several (or always FC 15/16 for devices that need it). Exceptions are shown by name.
- **Scan:** which unit IDs answer, or which addresses of a table are readable. A request that fails with exception
  2 or 3 is split into single addresses, and the result is shown as ranges.
- **Traffic:** every frame sent and received in hex with a decoded line, the response time, and counts of
  requests, exceptions and failures. Save the log to a file, or copy it.

**OPC UA tab (client)**
- Lists the server's endpoints; pick one, or set the security mode and policy yourself. Anonymous or user/password
  login. "Trust any certificate" accepts the server's certificate without asking (for testing).
- Browse the address space from Objects, or go to a node id (`ns=2;s=Tags.Speed`).
- A node's attributes: class, data type, access, value, status, source and server times, and how long the read took.
- Write a value, converted to the node's data type (or one you choose).
- **Watch** variables by subscription at a rate you set, with each one's change count and status.

**Profinet tab (IO controller for one device)**
- Pick the network adapter (the one wired to the devices, with an IPv4 address in their subnet), or
  **Simulation** for FieldLink's simulated device, which needs no hardware.
- **Scan** (DCP identify) lists every device that answers: name of station, IP address, MAC, type, vendor and
  device id. On one: set its name of station or IP address (permanent or temporary), or blink its LED to find it.
- **Use for connect** picks the device's GSDML file by its vendor and device id; plug its modules, set the update
  time, and **Connect**. The log shows each step (name resolution, IP, connect, parameter records, application
  ready). Once running, each submodule's inputs are shown in hex and decoded per GSDML item, red when the device
  marks them bad; type outputs in hex and **Send**.

**Network scan tab (Ethernet devices on one network adapter)**
- Pick one of the PC's network adapters (NIC) and press **Scan**. The list shows each device's name, IP address and
  MAC, and marks the ones that speak **Profinet**, with their type, role, vendor and device id.
- Devices do not have to be in the PC's subnet, and the adapter needs no IP address. Profinet devices answer from any
  subnet, also without an address. Other devices are found by ARP in the adapter's own subnet (at most the /22 around
  its address) and in the ranges under **Also search** (`192.168.0.0/24`, `10.0.0.1-10.0.0.50`, up to two /16); the /24
  of any other private address heard on the way is searched too. A device whose address is in none of these may show with its MAC
  only, or not at all if it stays silent: add its subnet.
- Names are the Profinet name of station, else the LLDP, mDNS or NetBIOS name. Many devices have none of these.
- The scan only asks, at 500 requests a second, and changes nothing on the devices. It covers the adapter's own
  Ethernet segment, not networks behind a router.

**Raw Ethernet** (Profinet and Network scan tabs)
- Raw Ethernet needs the `CAP_NET_RAW` capability on Linux: the `.deb` sets it; after the tarball's `install.sh`
  run `sudo setcap cap_net_raw+ep ~/.local/bin/rhubarbpi-commtest` (or the path it printed). Windows needs
  [Npcap](https://npcap.com); macOS has no raw Ethernet, so only the Profinet tab's Simulation works there.

The device settings, read blocks, watch list, Profinet device and scan ranges are saved when the app closes (in `rhubarbpi-commtest` under
`~/.config`, or `%APPDATA%` on Windows). The OPC UA password is never saved.

## Layout

```
crates/
  plc-core/   project model, no GUI; shared by the IDE, compiler and runtime
    project.rs   Project, blocks, interfaces, tags, rename, save/load
    ladder.rs    LAD networks as a series/parallel tree, path-based edit operations
    st_lexer.rs  ST/SCL lexer (highlighting now, parser input later)
    types.rs     data types (Int, Array[0..9] of Real, "UDT", ...)
    address.rs   %I/%Q/%M addresses
    io.rs        boards, pin tables, I/O address assignment
    validate.rs  project checks
    profinet.rs  Profinet IO devices, modules and their %I/%Q addresses
    example.rs   the demo project
  plc-vm/     no_std bytecode VM (runs in the IDE now, on Pi/Pico later)
    ops.rs       instruction set
    vm.rs        interpreter, flat bit-addressed memory (I, Q, M, DBs, call frames)
    stdfb.rs     TON/TOF/TP, CTU/CTD/CTUD, R_TRIG/F_TRIG
    plc.rs       scan cycle: startup, cycle and cyclic interrupt OBs, watchdog
    opcua.rs     TPO_OPCUA: the block and the value exchange with the server
    logix.rs     TPO_LogixClient: the block, CIP requests for its jobs, answers into memory
    enip.rs      TPO_EtherNetIP: the block, and its data between the PLC and the connection
    pndev.rs     TPO_Profinet: the block, and its data between the PLC and the connection
    rtu.rs       TPO_ModbusRTUMaster/TPO_ModbusRTUSlave: the blocks, frames and checksums, picking out requests
    csv.rs       TPO_CSV: the block, its requests after a cycle and their results before one
    modbus.rs    TPO_ModbusServer/TPO_ModbusClient: the blocks, answering requests from memory, client jobs
    profinet.rs  Profinet devices in the program image, and copying their IO data to and from %I/%Q
  plc-opcua/  the OPC UA server of a program, on pi_opcua (Pi runtime and simulator)
  plc-logix/  EtherNet/IP transport: sessions and the client threads, the adapter (adapter/) with its objects and
              cyclic I/O (Pi runtime and simulator), and a simulated Logix controller for tests
  plc-profinet/  TPO_Profinet: the PLC as an IO device (device/), the UDP port it shares with the controller (udp.rs),
              and the GSDML file (gsd.rs), on FieldLink's frames and blocks
  plc-csv/    the files of TPO_CSV: names and limits (lib.rs), rows to and from records (format.rs) (Pi runtime and
              simulator)
  plc-modbus/ Modbus transport: TCP server and client threads (lib.rs), RTU master and slave on a serial port (rtu.rs)
              (Pi runtime and simulator)
  plc-commtest/  CommTest, the standalone Modbus TCP, OPC UA and Profinet test tool (values.rs: word orders and
              formats, mbproto.rs: requests and answers, modbus.rs, opcua.rs and profinet.rs: the tabs, log.rs: the
              traffic log)
  plc-compiler/  project → VM program
    parser.rs    ST parser
    compile.rs   types, memory layout, block signatures, debug info
    codegen.rs   ST and ladder code generation
    functions.rs the standard functions and their parameters, for the compiler and the IDE's help
    image.rs     program image file format (PLCI): program + pin map, with checksum
    runtime.rs   device-side scan loop and GPIO mapping, shared by the Pi and Pico runtimes
  plc-link/   IDE ↔ device protocol (no_std): COBS frames with CRC, requests/answers,
              the device-side handler (server.rs) and the IDE client (client.rs, `std` feature)
  plc-ide/    egui/eframe desktop app
    app.rs, tree.rs, dialogs.rs, history.rs (undo), sim.rs (simulator panel), device.rs (device panel),
    online.rs (monitoring shared by simulator and device), trend.rs (trend recording and chart),
    profinet.rs (GSDML catalog, plugging modules, FieldLink import, tags),
    editors/{block,ladder,st,io,tables,tools,settings,profinet}.rs,
    help/ (topics.rs: the help's topics, find.rs: F1, from the selection to its topic, mod.rs: the window)
runtimes/
  pi/         Linux runtime for the Raspberry Pi: TCP server, GPIO via rppal, program on disk,
              Profinet IO controller (profinet.rs, on fieldlink-core),
              operational panel and --install (panel.rs, panel.html)
  pico/       embassy firmware for RP2040/RP2350: USB serial, GPIO/ADC/PWM, program in flash
```

## License

MIT; see [LICENSE](LICENSE).
