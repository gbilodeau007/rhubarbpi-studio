//! Colors shared by the editors, picked for the current light or dark theme.

use egui::{Color32, Ui};

pub struct Palette {
    pub keyword: Color32,
    pub type_name: Color32,
    pub builtin: Color32,
    pub local: Color32,
    pub global: Color32,
    pub literal: Color32,
    pub comment: Color32,
    pub error: Color32,
    pub warning: Color32,
    pub wire: Color32,
    pub selection: Color32,
    pub box_fill: Color32,
    pub muted: Color32,
    pub text: Color32,
    /// Online view: powered wires and TRUE values.
    pub live_on: Color32,
    /// Online view: unpowered wires.
    pub live_off: Color32,
}

pub fn palette(ui: &Ui) -> Palette {
    if ui.visuals().dark_mode {
        Palette {
            keyword: Color32::from_rgb(0x6c, 0xb6, 0xff),
            type_name: Color32::from_rgb(0x4e, 0xc9, 0xb0),
            builtin: Color32::from_rgb(0xdc, 0xdc, 0xaa),
            local: Color32::from_rgb(0x9c, 0xdc, 0xfe),
            global: Color32::from_rgb(0xce, 0x91, 0x78),
            literal: Color32::from_rgb(0xb5, 0xce, 0xa8),
            comment: Color32::from_rgb(0x6a, 0x99, 0x55),
            error: Color32::from_rgb(0xf4, 0x6c, 0x6c),
            warning: Color32::from_rgb(0xe5, 0xb8, 0x4b),
            wire: Color32::from_gray(0xd0),
            selection: Color32::from_rgba_unmultiplied(0x3d, 0x8b, 0xfd, 0x50),
            box_fill: Color32::from_gray(0x2a),
            muted: Color32::from_gray(0x90),
            text: Color32::from_gray(0xdc),
            live_on: Color32::from_rgb(0x3c, 0xd2, 0x5a),
            live_off: Color32::from_rgb(0x4a, 0x7f, 0xd4),
        }
    } else {
        Palette {
            keyword: Color32::from_rgb(0x00, 0x33, 0xb3),
            type_name: Color32::from_rgb(0x26, 0x7f, 0x99),
            builtin: Color32::from_rgb(0x79, 0x5e, 0x26),
            local: Color32::from_rgb(0x00, 0x10, 0x80),
            global: Color32::from_rgb(0xa3, 0x15, 0x15),
            literal: Color32::from_rgb(0x09, 0x86, 0x58),
            comment: Color32::from_rgb(0x00, 0x80, 0x00),
            error: Color32::from_rgb(0xd0, 0x1c, 0x1c),
            warning: Color32::from_rgb(0xb3, 0x6b, 0x00),
            wire: Color32::from_gray(0x30),
            selection: Color32::from_rgba_unmultiplied(0x3d, 0x8b, 0xfd, 0x40),
            box_fill: Color32::from_gray(0xf4),
            muted: Color32::from_gray(0x70),
            text: Color32::from_gray(0x20),
            live_on: Color32::from_rgb(0x10, 0xa0, 0x30),
            live_off: Color32::from_rgb(0x30, 0x60, 0xc0),
        }
    }
}
