# CYW43439 files for the Pico W firmware

The Wi-Fi build (`cargo build --release --features wifi`) loads three files from
this folder into the Pico W's (or Pico 2 W's) CYW43439 Wi-Fi chip:

- `43439A0.bin`: the chip's Wi-Fi firmware (about 230 KB)
- `43439A0_clm.bin`: its country and regulatory data
- `nvram_rp2040.txt`: the Pico W board's radio settings (build.rs turns it into the
  blob the chip takes)

They are Infineon's, distributed under Infineon's permissive binary license. Take
them from the `cyw43-firmware` folder of the Embassy project
(https://github.com/embassy-rs/embassy/tree/main/cyw43-firmware), which the `cyw43`
driver used here comes from, together with its license file. The copies here were
taken from its main branch on 2026-12-16.
