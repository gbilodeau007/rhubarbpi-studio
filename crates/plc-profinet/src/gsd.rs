//! The GSDML file of the device: what the controller's engineering tool (TIA Portal and
//! others) reads to know its modules and data.
//!
//! It describes this one program: the module in slot 1 has the data to the controller,
//! the one in slot 2 the data from it, and both are there from the start.

use crate::{DAP_IDENT, DAP_SUBSLOTS, INSTANCE, MIN_DEVICE_INTERVAL, RECV_SLOT, SEND_SLOT};
use std::fmt::Write;

/// The version of the GSDML schema the file is written for.
const SCHEMA: &str = "V2.35";

/// A value of the data: its name, and its type in GSDML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub data_type: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub ident: u32,
    pub len: u32,
    /// The DB it is.
    pub name: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Gsd {
    pub vendor_id: u16,
    pub device_id: u16,
    pub vendor_name: String,
    pub product: String,
    /// The program it is for.
    pub program: String,
    /// Year, month, day.
    pub date: (i32, u32, u32),
    pub send: Option<Module>,
    pub recv: Option<Module>,
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if c.is_control() => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

/// A part of the file name: no spaces or signs that tools or file systems trip over.
fn part(s: &str, or: String) -> String {
    let t: String = s.trim().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let t = t.trim_matches('_');
    if t.is_empty() { or } else { t.to_string() }
}

/// Why there can't be a file yet.
pub fn ids_missing(vendor_id: u16, device_id: u16) -> Option<&'static str> {
    match (vendor_id, device_id) {
        (0, 0) => Some("the vendor ID and the device ID are not set"),
        (0, _) => Some("the vendor ID is not set"),
        (_, 0) => Some("the device ID is not set"),
        _ => None,
    }
}

impl Gsd {
    fn vendor(&self) -> String {
        match self.vendor_name.trim() {
            "" => format!("Vendor 0x{:04X}", self.vendor_id),
            v => v.to_string(),
        }
    }

    /// The name the file has to have: tools read the version and the date from it.
    pub fn file_name(&self) -> String {
        let (y, m, d) = self.date;
        format!("GSDML-{SCHEMA}-{}-{}-{y:04}{m:02}{d:02}.xml", part(&self.vendor(), "Vendor".into()), part(&self.product, "RhubarbPi".into()))
    }

    pub fn xml(&self) -> Result<String, &'static str> {
        if let Some(why) = ids_missing(self.vendor_id, self.device_id) {
            return Err(why);
        }
        let modules: Vec<(&str, u16, bool, &Module)> = [("SEND", SEND_SLOT, true, &self.send), ("RECV", RECV_SLOT, false, &self.recv)]
            .into_iter()
            .filter_map(|(id, slot, input, m)| m.as_ref().map(|m| (id, slot, input, m)))
            .collect();
        let mut texts: Vec<(String, String)> = Vec::new();
        let mut text = |id: String, v: String| texts.push((id, v));
        text("T_Info".into(), format!("RhubarbPi Studio PLC as an IO device: {}", self.program));
        text("T_Dap".into(), self.product.clone());
        text("T_DapInfo".into(), format!("Raspberry Pi with the program {}", self.program));
        text("T_Interface".into(), "PROFINET interface".into());
        text("T_Port".into(), "Port 1".into());

        // States: one byte per submodule each way.
        let len = |m: &Option<Module>| m.as_ref().map_or(0, |m| m.len + 1);
        let states = DAP_SUBSLOTS.len() as u32;
        let (input, output) = (len(&self.send) + states + self.recv.is_some() as u32, len(&self.recv) + states + self.send.is_some() as u32);
        let mut list = String::new();
        let mut refs = String::new();
        for (id, slot, is_input, m) in &modules {
            let (tag, what) = if *is_input { ("Input", "to the controller") } else { ("Output", "from the controller") };
            text(format!("T_{id}"), format!("{} ({} bytes {what})", m.name, m.len));
            text(format!("T_{id}_Info"), format!("Data {what}: {}", m.name));
            let _ = writeln!(refs, r#"            <ModuleItemRef ModuleItemTarget="IDM_{id}" FixedInSlots="{slot}"/>"#);
            let mut items = String::new();
            for (n, i) in m.items.iter().enumerate() {
                let _ = writeln!(items, r#"                  <DataItem DataType="{}" TextId="T_{id}_{n}"/>"#, i.data_type);
                text(format!("T_{id}_{n}"), i.name.clone());
            }
            let _ = write!(
                list,
                r#"        <ModuleItem ID="IDM_{id}" ModuleIdentNumber="0x{ident:08X}">
          <ModuleInfo>
            <Name TextId="T_{id}"/>
            <InfoText TextId="T_{id}_Info"/>
          </ModuleInfo>
          <VirtualSubmoduleList>
            <VirtualSubmoduleItem ID="IDS_{id}" SubmoduleIdentNumber="0x{ident:08X}" MayIssueProcessAlarm="false">
              <IOData>
                <{tag} Consistency="All items consistency">
{items}                </{tag}>
              </IOData>
              <ModuleInfo>
                <Name TextId="T_{id}"/>
                <InfoText TextId="T_{id}_Info"/>
              </ModuleInfo>
            </VirtualSubmoduleItem>
          </VirtualSubmoduleList>
        </ModuleItem>
"#,
                ident = m.ident
            );
        }
        let all_texts: String = texts.iter().fold(String::new(), |mut o, (id, v)| {
            let _ = writeln!(o, r#"          <Text TextId="{id}" Value="{}"/>"#, esc(v));
            o
        });
        let [dap, interface, port] = DAP_SUBSLOTS;
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Written by RhubarbPi Studio for the program "{program}". Export it again when SendDB or RecvDB changes. -->
<ISO15745Profile xmlns="http://www.profibus.com/GSDML/2003/11/DeviceProfile" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://www.profibus.com/GSDML/2003/11/DeviceProfile ..\xsd\GSDML-DeviceProfile-{SCHEMA}.xsd">
  <ProfileHeader>
    <ProfileIdentification>PROFINET Device Profile</ProfileIdentification>
    <ProfileRevision>1.00</ProfileRevision>
    <ProfileName>Device Profile for PROFINET Devices</ProfileName>
    <ProfileSource>PROFIBUS Nutzerorganisation e. V. (PNO)</ProfileSource>
    <ProfileClassID>Device</ProfileClassID>
    <ISO15745Reference>
      <ISO15745Part>4</ISO15745Part>
      <ISO15745Edition>1</ISO15745Edition>
      <ProfileTechnology>GSDML</ProfileTechnology>
    </ISO15745Reference>
  </ProfileHeader>
  <ProfileBody>
    <DeviceIdentity VendorID="0x{vendor:04X}" DeviceID="0x{device:04X}">
      <InfoText TextId="T_Info"/>
      <VendorName Value="{vendor_name}"/>
    </DeviceIdentity>
    <DeviceFunction>
      <Family MainFamily="I/O" ProductFamily="{product}"/>
    </DeviceFunction>
    <ApplicationProcess>
      <DeviceAccessPointList>
        <DeviceAccessPointItem ID="IDD_1" PNIO_Version="{SCHEMA}" PhysicalSlots="0..{RECV_SLOT}" ModuleIdentNumber="0x{DAP_IDENT:08X}" MinDeviceInterval="{MIN_DEVICE_INTERVAL}" DNS_CompatibleName="{dns}" FixedInSlots="0" ObjectUUID_LocalIndex="{INSTANCE}" MultipleWriteSupported="true" CheckDeviceID_Allowed="true" NameOfStationNotTransferable="true">
          <ModuleInfo>
            <Name TextId="T_Dap"/>
            <InfoText TextId="T_DapInfo"/>
            <VendorName Value="{vendor_name}"/>
            <OrderNumber Value="{product}"/>
          </ModuleInfo>
          <CertificationInfo ConformanceClass="A" ApplicationClass="" NetloadClass="I"/>
          <SubslotList>
            <SubslotItem SubslotNumber="{if_slot}" TextId="T_Interface"/>
            <SubslotItem SubslotNumber="{port_slot}" TextId="T_Port"/>
          </SubslotList>
          <IOConfigData MaxInputLength="{input}" MaxOutputLength="{output}" MaxDataLength="{total}"/>
          <UseableModules>
{refs}          </UseableModules>
          <VirtualSubmoduleList>
            <VirtualSubmoduleItem ID="IDS_DAP" SubmoduleIdentNumber="0x{dap_ident:08X}" MayIssueProcessAlarm="false">
              <IOData/>
              <ModuleInfo>
                <Name TextId="T_Dap"/>
                <InfoText TextId="T_DapInfo"/>
              </ModuleInfo>
            </VirtualSubmoduleItem>
          </VirtualSubmoduleList>
          <SystemDefinedSubmoduleList>
            <InterfaceSubmoduleItem ID="IDS_IF" SubmoduleIdentNumber="0x{if_ident:08X}" SubslotNumber="{if_slot}" TextId="T_Interface" SupportedRT_Classes="RT_CLASS_1">
              <ApplicationRelations StartupMode="Legacy">
                <TimingProperties SendClock="32" ReductionRatio="2 4 8 16 32 64 128 256 512"/>
              </ApplicationRelations>
            </InterfaceSubmoduleItem>
            <PortSubmoduleItem ID="IDS_P1" SubmoduleIdentNumber="0x{port_ident:08X}" SubslotNumber="{port_slot}" TextId="T_Port" MAUTypes="16"/>
          </SystemDefinedSubmoduleList>
        </DeviceAccessPointItem>
      </DeviceAccessPointList>
      <ModuleList>
{list}      </ModuleList>
      <ExternalTextList>
        <PrimaryLanguage>
{all_texts}        </PrimaryLanguage>
      </ExternalTextList>
    </ApplicationProcess>
  </ProfileBody>
</ISO15745Profile>
"#,
            // Two hyphens would end the comment.
            program = esc(&self.program).replace('-', "_"),
            vendor = self.vendor_id,
            device = self.device_id,
            vendor_name = esc(&self.vendor()),
            product = esc(&self.product),
            dns = esc(&part(&self.product, "rhubarbpi".into()).to_ascii_lowercase().replace('_', "-")),
            if_slot = interface.0,
            port_slot = port.0,
            total = input + output,
            dap_ident = dap.1,
            if_ident = interface.1,
            port_ident = port.1,
        ))
    }
}
