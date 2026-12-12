//! Technology Pi Objects (TPOs): ready-made function blocks for common machine
//! functions, in the spirit of TIA Portal's technology objects.
//!
//! A TPO lives in the project as an instance DB of a built-in FB such as `TPO_RFG`.
//! Its configuration (rates, limits, ranges) is part of the instance data and is set
//! by start values in the DB, edited on the object's configuration page. The VM's
//! `stdfb` module holds the memory layout and the code; this module describes the
//! objects for the IDE and gives the configuration defaults.

/// The kinds of technology object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TpoType {
    /// Ramp function generator: ramps an output towards a setpoint.
    Rfg,
    /// Hobby (RC) servo: ramps a position and turns it into a pulse width.
    RcServo,
}

/// One configuration value of a TPO.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TpoParam {
    pub name: &'static str,
    /// "Real" or "Int".
    pub data_type: &'static str,
    pub default: &'static str,
    pub unit: &'static str,
    pub help: &'static str,
    /// For an Int that selects between options: the option labels, by value.
    pub options: &'static [&'static str],
}

/// A parameter on the call: a box pin or an ST call argument.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TpoPin {
    pub name: &'static str,
    pub data_type: &'static str,
    pub help: &'static str,
}

const fn param(name: &'static str, data_type: &'static str, default: &'static str, unit: &'static str, help: &'static str) -> TpoParam {
    TpoParam { name, data_type, default, unit, help, options: &[] }
}

const fn pin(name: &'static str, data_type: &'static str, help: &'static str) -> TpoPin {
    TpoPin { name, data_type, help }
}

const RFG_PARAMS: &[TpoParam] = &[
    param("AccRate", "Real", "10.0", "units/s", "How fast SP_Out moves away from 0. 0 = at once."),
    param("DecRate", "Real", "10.0", "units/s", "How fast SP_Out moves towards 0. 0 = at once."),
    param("MaxValue", "Real", "100.0", "units", "The setpoint is limited to this value."),
    param("MinValue", "Real", "-100.0", "units", "The setpoint is limited to this value."),
];
const RFG_INPUTS: &[TpoPin] = &[
    pin("SP", "Real", "Setpoint to ramp to, limited to MinValue..MaxValue."),
    pin("Run", "Bool", "TRUE: ramp to SP. FALSE: ramp down to 0 at DecRate."),
    pin("Disable", "Bool", "TRUE: no ramp; SP_Out follows the target at once."),
];
const RFG_OUTPUTS: &[TpoPin] = &[
    pin("SP_Out", "Real", "The ramped setpoint."),
    pin("At_SP", "Bool", "TRUE when running and SP_Out has reached the (limited) setpoint."),
];

const SERVO_PARAMS: &[TpoParam] = &[
    param("AccRate", "Real", "90.0", "units/s", "How fast the position rises. 0 = at once."),
    param("DecRate", "Real", "90.0", "units/s", "How fast the position falls. 0 = at once."),
    param("Range", "Real", "180.0", "°", "Range of motion of the servo, in degrees."),
    TpoParam {
        name: "Unit",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "Unit of Position, ActPos and the rates: degrees (0..Range) or percent (0..100).",
        options: &["degrees", "percent"],
    },
    param("MinPulse", "Int", "1000", "µs", "Pulse width at position 0."),
    param("MaxPulse", "Int", "2000", "µs", "Pulse width at the end of the range."),
];
const SERVO_INPUTS: &[TpoPin] = &[
    pin("Move", "Bool", "TRUE: move to Position. FALSE: hold the current position."),
    pin("Position", "Real", "Position setpoint, in degrees or percent (see Unit)."),
];
const SERVO_OUTPUTS: &[TpoPin] = &[
    pin("Pulse", "Int", "Pulse width in µs: connect it to a Servo output from the device configuration."),
    pin("InPos", "Bool", "TRUE when the servo has reached Position."),
    pin("ActPos", "Real", "The position being commanded now, ramped."),
];

impl TpoType {
    pub const ALL: [TpoType; 2] = [TpoType::Rfg, TpoType::RcServo];

    /// The built-in FB that implements it, used as the instance DB's type.
    pub fn fb_name(self) -> &'static str {
        match self {
            TpoType::Rfg => "TPO_RFG",
            TpoType::RcServo => "TPO_RCServo",
        }
    }

    pub fn from_fb(name: &str) -> Option<TpoType> {
        TpoType::ALL.into_iter().find(|t| t.fb_name().eq_ignore_ascii_case(name))
    }

    pub fn label(self) -> &'static str {
        match self {
            TpoType::Rfg => "Ramp function generator (RFG)",
            TpoType::RcServo => "RC servo",
        }
    }

    /// Base for new object names, e.g. "RFG" gives RFG_1.
    pub fn short_name(self) -> &'static str {
        match self {
            TpoType::Rfg => "RFG",
            TpoType::RcServo => "RCServo",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TpoType::Rfg => {
                "Ramps SP_Out towards the setpoint SP: at AccRate while moving away from 0, at DecRate while moving towards 0. \
                 When Run is off, SP_Out ramps down to 0. Use it for smooth speed setpoints."
            }
            TpoType::RcServo => {
                "Moves a hobby servo to Position at a limited speed and outputs the pulse width for a Servo output \
                 (50 Hz, MinPulse..MaxPulse µs). When Move is off, the servo holds its position."
            }
        }
    }

    pub fn params(self) -> &'static [TpoParam] {
        match self {
            TpoType::Rfg => RFG_PARAMS,
            TpoType::RcServo => SERVO_PARAMS,
        }
    }

    pub fn param(self, name: &str) -> Option<&'static TpoParam> {
        self.params().iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn inputs(self) -> &'static [TpoPin] {
        match self {
            TpoType::Rfg => RFG_INPUTS,
            TpoType::RcServo => SERVO_INPUTS,
        }
    }

    pub fn outputs(self) -> &'static [TpoPin] {
        match self {
            TpoType::Rfg => RFG_OUTPUTS,
            TpoType::RcServo => SERVO_OUTPUTS,
        }
    }

    /// The input driven by ladder power flow.
    pub fn power_input(self) -> &'static str {
        match self {
            TpoType::Rfg => "Run",
            TpoType::RcServo => "Move",
        }
    }

    /// The output that continues ladder power flow.
    pub fn power_output(self) -> &'static str {
        match self {
            TpoType::Rfg => "At_SP",
            TpoType::RcServo => "InPos",
        }
    }

    /// An example call in ST.
    pub fn st_example(self, instance: &str) -> String {
        match self {
            TpoType::Rfg => format!(
                "\"{instance}\"(SP := \"Speed_SP\", Run := \"Motor\", Disable := FALSE,\n    SP_Out => \"Speed_Ramped\", At_SP => \"At_Speed\");"
            ),
            TpoType::RcServo => {
                format!("\"{instance}\"(Move := TRUE, Position := \"Angle_SP\",\n    Pulse => \"Servo_1\", InPos => \"Servo_InPos\");")
            }
        }
    }
}

/// TPOs planned in the spec but not built yet, shown greyed out in the IDE.
pub const PLANNED: &[&str] = &["Stepper motor", "Encoder, dial type", "Encoder, motor/machine position", "NeoPixel LED string"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for t in TpoType::ALL {
            assert_eq!(TpoType::from_fb(t.fb_name()), Some(t));
            assert_eq!(TpoType::from_fb(&t.fb_name().to_uppercase()), Some(t));
            assert!(t.inputs().iter().any(|p| p.name == t.power_input()));
            assert!(t.outputs().iter().any(|p| p.name == t.power_output()));
        }
        assert_eq!(TpoType::from_fb("TON"), None);
    }
}
