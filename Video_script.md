# RhubarbPi Studio: 60-second video

## Script

| Time | On screen | Voiceover |
| --- | --- | --- |
| 0:00–0:05 | Close-up: finger presses the button, LED lights | "This five-dollar Raspberry Pi Pico is running a PLC program." |
| 0:05–0:11 | The IDE, full window | "I wrote it in RhubarbPi Studio, a free, open-source PLC IDE." |
| 0:11–0:23 | Add a contact, `Start`, then a coil, `Lamp` | "Programming is ladder or structured text. Here's one rung: a start button and a lamp." |
| 0:23–0:33 | Click **Simulate**, switch `Start` on, the rung lights up | "Test it in the simulator first. No hardware needed." |
| 0:33–0:42 | Stop the simulation, open **Device**, connect, **Download** | "Then download it to the Pico over USB." |
| 0:42–0:49 | Split screen: button and LED beside the live rung, **Monitor** on | "And watch it run, live." |
| 0:49–0:53 | The operational panel on the Pi's screen, with the green RUN triangle and the program name | "On a Raspberry Pi, you also get an operator panel…" |
| 0:53–0:57 | Quick cuts: Profinet page, CommTest network scan | "…plus Modbus, OPC UA and Profinet." |
| 0:57–1:00 | Project name and GitHub link | "It's free. The link is below." |

If it runs long, cut the Profinet and CommTest shots first, and end the voiceover at "operator panel".
Keep the button lighting the LED at the very start.

Link: https://github.com/gbilodeau007/rhubarbpi-studio

## Projects

- `Video_demo.piproj`: the one to film. The pins and tags are set, and Network 1 is empty.
- `Video_demo_finished.piproj`: the rung is done. For testing the wiring, and for the opening shot.

Don't save over `Video_demo.piproj` between takes. If it happens, this puts the empty version back, run in the project folder
(then open the file again in the IDE):

```bash
git checkout -- Video_demo.piproj
```

## Wiring (Pico)

| Part | Tag | Connect |
| --- | --- | --- |
| Push button | `Start` (%I0.0) | GPIO14 (pin 19) to GND (pin 18) |
| LED | `Lamp` (%Q0.0) | GPIO15 (pin 20) → 330 Ω resistor → LED long leg; short leg to GND (pin 23) |

The button needs no resistor: the Pico's internal pull-up is on. The input is inverted, so `Start` is TRUE while pressed.

## Clicks for the rung

1. Click the empty rung line, then **┤ ├**, and pick `"Start"`.
2. Click **( )** and pick `"Lamp"`. A red "operand is missing" message shows until each tag is picked; that's normal.
3. Click **Simulate**, then the **0** beside `Start`. It changes to **1**, and the rung and lamp turn green.
   The **push** button beside it shows a momentary press instead.

## The panel shot (Raspberry Pi)

- Needs runtime v0.13.0 or newer. The panel opens at desktop login, or from the menu as **RhubarbPi panel**.
- Film it already in RUN: that needs no button press.
- Pressing STOP or RUN on camera really stops and starts the PLC. If the Pi controls the G210, the drive faults when the
  PLC stops and needs a fault reset.
- The panel shows the Pi's name and IP address, and the messages can show other devices' names, IP addresses and MACs.
  Frame or blur them.

## Before filming

- [x] `Video_demo_finished.piproj` downloaded to the real Pico, with the button switching the LED.
- [ ] Screen recording at 1920×1080, zoomed in on the rung so it reads on a phone. OBS Studio is free.
- [ ] Pico and panel filmed with a phone, and joined afterwards.
- [ ] Waiting during connect and download cut out.
- [ ] Captions added; many people watch without sound.
- [ ] Names, IP addresses and MACs blurred in the network scan and panel shots.
