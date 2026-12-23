# G210 test tool

Checks the SINAMICS G210 (`joeg210`, 10.0.0.200) controlled by the Raspberry Pi over Profinet, with the
program `G210_test.piproj` from the repository folder.

**It never runs the motor:** it can't write ON, the enables or the speed setpoint, and refuses to write anything
while ON or the setpoint is not 0. It does release OFF2/OFF3 for a moment, so the drive reports "ready to switch on".

Run it in this folder:

```bash
cargo run -- watch 30       # the drive's state and every change, for 30 s
cargo run -- stop-test      # does PLC STOP stop the drive? Ends with PASS or FAIL
cargo run -- ack            # acknowledge a drive fault
cargo run -- zero           # set the command bits back to 0 at the drive
cargo run -- download       # load G210_test.piproj into the Pi (replaces its program)
python3 identify.py         # type, order number and firmware of the drive
```

`cargo run` alone lists every command. Options: `--pi ADDRESS` (default 10.0.0.94), `--project FILE`.

## When the 480 V feed is up

1. Before switching on: the motor and its load are free to turn, people are clear, and there is a stop at hand that
   doesn't depend on the Pi (the drive's STO or an emergency stop).
2. `watch 30`: `joeg210 running`, sent `0000 0000`, and no `Faulted`. Compare the active alarm with the drive's
   web page (https://10.0.0.200).
3. `stop-test`: must say PASS. Don't go on if it doesn't.
4. Set the drive up for the motor (motor data, limits, motor identification) with its web page or Startdrive.
   Motor identification can turn the motor.
5. Motor run, from a watch table in the IDE, not with this tool. Start with a low setpoint: in telegram 1,
   16#4000 is 100 % of the drive's reference speed (p2000), so 16#0666 is about 10 %.
   - On: `PLC_Control`, `EStop`, `QuickStop`, `Enable_Op`, `Enable_RFG`, `Enable_RFG_Out` and `Enable_Setpoint`
     TRUE (word 16#047E), the setpoint, then `ON` TRUE (16#047F).
   - Off: `ON` FALSE. Keep `PLC_Control` TRUE: with an all-zero word the drive keeps its last command.
6. At that low speed, also test PLC STOP and a pulled network cable: the drive must stop both times. It then has a
   fault, which `Ack_Faults` clears once `ON` is FALSE.

Names to know: `EStop` = no OFF2, `QuickStop` = no OFF3 (TRUE lets the drive run). In the status word,
`Torque_Limit`, `Motor_Temp_Alarm` and `CDS` are normally TRUE when all is well; check the G210 manual.
