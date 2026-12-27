//! The project as it is stored on a device beside its program, to be read back into an IDE.
//!
//! Anyone who can reach the device can read it, so passwords are left out.

use crate::project::{BlockKind, DataBlock, Project};
use serde::{Deserialize, Serialize};

const FORMAT: u32 = 1;

/// Start value put in place of a web server's PIN. Not a number, so that the program can't
/// be compiled until one is typed again: with none, the page would be open to everyone.
const PIN_LEFT_OUT: &str = "?";

#[derive(Serialize, Deserialize)]
struct Stored {
    rhubarbpi_source: u32,
    /// What must be typed again, in words.
    left_out: Vec<String>,
    project: serde_json::Value,
}

/// `p` without its passwords and PINs, and what those were for.
pub fn without_passwords(p: &Project) -> (Project, Vec<String>) {
    let mut p = p.clone();
    let mut left_out = Vec::new();
    for b in &mut p.blocks {
        let name = &b.name;
        let BlockKind::Db(DataBlock::Instance { start, web, opcua, .. }) = &mut b.kind else { continue };
        if let Some(w) = web {
            if !w.password.is_empty() {
                w.password.clear();
                left_out.push(format!("the Wi-Fi password of \"{name}\""));
            }
            for s in start.iter_mut().filter(|s| s.name.eq_ignore_ascii_case("PinCode")) {
                if !matches!(s.value.trim(), "" | "0") {
                    s.value = PIN_LEFT_OUT.into();
                    left_out.push(format!("the PinCode of \"{name}\""));
                }
            }
        }
        if let Some(o) = opcua
            && !o.password.is_empty()
        {
            o.password.clear();
            left_out.push(format!("the OPC UA password of \"{name}\""));
        }
    }
    (p, left_out)
}

/// The project as bytes to store on a device, without its passwords.
pub fn pack(p: &Project) -> Result<Vec<u8>, String> {
    let (p, left_out) = without_passwords(p);
    let project = serde_json::to_value(&p).map_err(|e| e.to_string())?;
    serde_json::to_vec(&Stored { rhubarbpi_source: FORMAT, left_out, project }).map_err(|e| e.to_string())
}

/// The project stored by [`pack`], and what must be typed again.
pub fn unpack(data: &[u8]) -> Result<(Project, Vec<String>), String> {
    let s: Stored = serde_json::from_slice(data).map_err(|e| format!("this is not a stored project: {e}"))?;
    if s.rhubarbpi_source > FORMAT {
        return Err("it was stored by a newer version of RhubarbPi Studio".into());
    }
    // Read like a file, so that projects from older versions are brought up to date.
    let p = Project::from_json(&s.project.to_string()).map_err(|e| e.to_string())?;
    Ok((p, s.left_out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::StartValue;

    fn project() -> Project {
        let mut p = crate::example::example_project();
        p.device = crate::io::Device::RaspberryPi5;
        for (i, fb) in ["TPO_WebServer", "TPO_OPCUA"].into_iter().enumerate() {
            p.add_block(["Web", "Ua"][i], 70 + i as u16, BlockKind::Db(DataBlock::instance(fb)));
        }
        for b in &mut p.blocks {
            let BlockKind::Db(DataBlock::Instance { start, web, opcua, .. }) = &mut b.kind else { continue };
            if let Some(w) = web {
                w.ssid = "Shop".into();
                w.password = "wifi-secret".into();
                start.retain(|s| s.name != "PinCode");
                start.push(StartValue { name: "PinCode".into(), value: "48151623".into() });
            }
            if let Some(o) = opcua {
                (o.user, o.password) = ("operator".into(), "ua-secret".into());
            }
        }
        p
    }

    #[test]
    fn passwords_are_not_stored() {
        let data = pack(&project()).unwrap();
        let text = String::from_utf8(data.clone()).unwrap();
        for secret in ["wifi-secret", "48151623", "ua-secret"] {
            assert!(!text.contains(secret), "{secret}");
        }
        assert!(text.contains("operator") && text.contains("Shop"));
        let (p, left_out) = unpack(&data).unwrap();
        assert_eq!(left_out.len(), 3, "{left_out:?}");
        // The program can't go back to a device unprotected.
        let errors: Vec<String> = crate::validate::check(&p).into_iter().filter(|d| d.severity == crate::validate::Severity::Error).map(|d| d.detail).collect();
        assert!(errors.contains(&"PinCode".to_string()) && errors.contains(&"Login".to_string()), "{errors:?}");
    }

    #[test]
    fn everything_else_comes_back() {
        let p = crate::example::example_project();
        assert_eq!(unpack(&pack(&p).unwrap()).unwrap(), (p, Vec::new()));
        assert!(unpack(b"{}").is_err());
        assert!(unpack(br#"{"rhubarbpi_source":99,"left_out":[],"project":{}}"#).unwrap_err().contains("newer"));
    }
}
