//! v8.0 Phase 4 — Parametric IPC-7351 SMD & Through-Hole PCB Footprint Library.

use crate::stackup::CopperLayer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadKind {
    Smd,
    ThroughHole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PadShape {
    Rect,
    Circle,
    Oval,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalPad {
    pub pin: String,
    pub kind: PadKind,
    pub shape: PadShape,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    /// Non-zero for `PadKind::ThroughHole`.
    pub drill_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SilkLine {
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FootprintPackage {
    Smd0603,
    Smd0805,
    Smd1206,
    Sot23,
    Soic8,
    Dip8,
    AxialTht,
    PinHeader1xN(usize),
    Tqfp32,
    UsbCReceptacle,
    Sot223,
    To220,
    Qfn24,
    Dip16,
    MountingHoleM3,
}

impl FootprintPackage {
    pub fn canonical_name(self) -> String {
        match self {
            Self::Smd0603 => "R_0603_1608Metric".into(),
            Self::Smd0805 => "R_0805_2012Metric".into(),
            Self::Smd1206 => "R_1206_3216Metric".into(),
            Self::Sot23 => "SOT-23".into(),
            Self::Soic8 => "SOIC-8_3.9x4.9mm_P1.27mm".into(),
            Self::Dip8 => "DIP-8_W7.62mm".into(),
            Self::AxialTht => "R_Axial_DIN0207_L6.3mm_P10.16mm".into(),
            Self::PinHeader1xN(n) => format!("PinHeader_1x{n:02}_P2.54mm_Vertical"),
            Self::Tqfp32 => "TQFP-32_7x7mm_P0.8mm".into(),
            Self::UsbCReceptacle => "USB_C_Receptacle_16P".into(),
            Self::Sot223 => "SOT-223-3_TabPin2".into(),
            Self::To220 => "TO-220-3_Vertical".into(),
            Self::Qfn24 => "QFN-24-1EP_4x4mm_P0.5mm".into(),
            Self::Dip16 => "DIP-16_W7.62mm".into(),
            Self::MountingHoleM3 => "MountingHole_3.2mm_M3_Pad".into(),
        }
    }

    pub fn is_through_hole(self) -> bool {
        matches!(
            self,
            Self::Dip8
                | Self::Dip16
                | Self::AxialTht
                | Self::PinHeader1xN(_)
                | Self::To220
                | Self::MountingHoleM3
        )
    }

    pub fn mount_type(self) -> &'static str {
        if self.is_through_hole() {
            "THT"
        } else {
            "SMD"
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacedFootprint {
    pub refdes: String,
    pub value: String,
    pub mpn: String,
    pub package: FootprintPackage,
    pub x_mm: f64,
    pub y_mm: f64,
    pub rotation_deg: f64,
    pub bottom_side: bool,
    pub courtyard_w_mm: f64,
    pub courtyard_h_mm: f64,
    pub local_pads: Vec<LocalPad>,
    pub local_silk: Vec<SilkLine>,
    /// Pin number -> net name binding.
    pub pin_nets: BTreeMap<String, String>,
}

/// Board-space transformed pad ready for DRC, copper pour relief, and Gerber emission.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbsolutePad {
    pub refdes: String,
    pub pin: String,
    pub net: String,
    pub kind: PadKind,
    pub shape: PadShape,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub drill_mm: f64,
    pub bottom_side: bool,
}

impl AbsolutePad {
    pub fn id(&self) -> String {
        format!("{}.{}", self.refdes, self.pin)
    }

    pub fn on_layer(&self, layer: CopperLayer) -> bool {
        match self.kind {
            PadKind::ThroughHole => true,
            PadKind::Smd => {
                (!self.bottom_side && layer == CopperLayer::FCu)
                    || (self.bottom_side && layer == CopperLayer::BCu)
            }
        }
    }

    pub fn on_mask_side(&self, bottom: bool) -> bool {
        match self.kind {
            PadKind::ThroughHole => true,
            PadKind::Smd => self.bottom_side == bottom,
        }
    }

    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        let hw = 0.5 * self.width_mm;
        let hh = 0.5 * self.height_mm;
        (
            self.x_mm - hw,
            self.y_mm - hh,
            self.x_mm + hw,
            self.y_mm + hh,
        )
    }
}

fn rect_silk(hw: f64, hh: f64) -> Vec<SilkLine> {
    vec![
        SilkLine {
            x1_mm: -hw,
            y1_mm: -hh,
            x2_mm: hw,
            y2_mm: -hh,
        },
        SilkLine {
            x1_mm: hw,
            y1_mm: -hh,
            x2_mm: hw,
            y2_mm: hh,
        },
        SilkLine {
            x1_mm: hw,
            y1_mm: hh,
            x2_mm: -hw,
            y2_mm: hh,
        },
        SilkLine {
            x1_mm: -hw,
            y1_mm: hh,
            x2_mm: -hw,
            y2_mm: -hh,
        },
    ]
}

fn build_package_geometry(pkg: FootprintPackage) -> (Vec<LocalPad>, Vec<SilkLine>, f64, f64) {
    match pkg {
        FootprintPackage::Smd0603 => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -0.775,
                    y_mm: 0.0,
                    width_mm: 0.80,
                    height_mm: 0.95,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 0.775,
                    y_mm: 0.0,
                    width_mm: 0.80,
                    height_mm: 0.95,
                    drill_mm: 0.0,
                },
            ],
            rect_silk(1.25, 0.65),
            2.96,
            1.46,
        ),
        FootprintPackage::Smd0805 => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -0.95,
                    y_mm: 0.0,
                    width_mm: 1.00,
                    height_mm: 1.30,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 0.95,
                    y_mm: 0.0,
                    width_mm: 1.00,
                    height_mm: 1.30,
                    drill_mm: 0.0,
                },
            ],
            rect_silk(1.55, 0.85),
            3.36,
            1.80,
        ),
        FootprintPackage::Smd1206 => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -1.475,
                    y_mm: 0.0,
                    width_mm: 1.15,
                    height_mm: 1.70,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 1.475,
                    y_mm: 0.0,
                    width_mm: 1.15,
                    height_mm: 1.70,
                    drill_mm: 0.0,
                },
            ],
            rect_silk(2.15, 1.05),
            4.56,
            2.20,
        ),
        FootprintPackage::Sot23 => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -0.95,
                    y_mm: -1.10,
                    width_mm: 0.60,
                    height_mm: 0.95,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 0.95,
                    y_mm: -1.10,
                    width_mm: 0.60,
                    height_mm: 0.95,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "3".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 0.0,
                    y_mm: 1.10,
                    width_mm: 0.60,
                    height_mm: 0.95,
                    drill_mm: 0.0,
                },
            ],
            rect_silk(1.55, 0.70),
            3.40,
            3.60,
        ),
        FootprintPackage::Soic8 => {
            let mut pads = Vec::with_capacity(8);
            for i in 0..4 {
                let y = 1.905 - (i as f64) * 1.27;
                pads.push(LocalPad {
                    pin: (i + 1).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -2.475,
                    y_mm: y,
                    width_mm: 1.55,
                    height_mm: 0.60,
                    drill_mm: 0.0,
                });
            }
            for i in 0..4 {
                let y = -1.905 + (i as f64) * 1.27;
                pads.push(LocalPad {
                    pin: (i + 5).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 2.475,
                    y_mm: y,
                    width_mm: 1.55,
                    height_mm: 0.60,
                    drill_mm: 0.0,
                });
            }
            (pads, rect_silk(1.95, 2.50), 7.00, 5.40)
        }
        FootprintPackage::Dip8 => {
            let mut pads = Vec::with_capacity(8);
            for i in 0..4 {
                let y = 3.81 - (i as f64) * 2.54;
                let shape = if i == 0 {
                    PadShape::Rect
                } else {
                    PadShape::Circle
                };
                pads.push(LocalPad {
                    pin: (i + 1).to_string(),
                    kind: PadKind::ThroughHole,
                    shape,
                    x_mm: -3.81,
                    y_mm: y,
                    width_mm: 1.60,
                    height_mm: 1.60,
                    drill_mm: 0.80,
                });
            }
            for i in 0..4 {
                let y = -3.81 + (i as f64) * 2.54;
                pads.push(LocalPad {
                    pin: (i + 5).to_string(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Circle,
                    x_mm: 3.81,
                    y_mm: y,
                    width_mm: 1.60,
                    height_mm: 1.60,
                    drill_mm: 0.80,
                });
            }
            (pads, rect_silk(3.00, 4.90), 9.72, 10.16)
        }
        FootprintPackage::AxialTht => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Circle,
                    x_mm: -5.08,
                    y_mm: 0.0,
                    width_mm: 1.60,
                    height_mm: 1.60,
                    drill_mm: 0.80,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Circle,
                    x_mm: 5.08,
                    y_mm: 0.0,
                    width_mm: 1.60,
                    height_mm: 1.60,
                    drill_mm: 0.80,
                },
            ],
            rect_silk(3.20, 1.25),
            12.26,
            2.90,
        ),
        FootprintPackage::PinHeader1xN(n_raw) => {
            let n = n_raw.max(1);
            let mut pads = Vec::with_capacity(n);
            let y0 = -0.5 * ((n - 1) as f64) * 2.54;
            for i in 0..n {
                let y = y0 + (i as f64) * 2.54;
                let shape = if i == 0 {
                    PadShape::Rect
                } else {
                    PadShape::Circle
                };
                pads.push(LocalPad {
                    pin: (i + 1).to_string(),
                    kind: PadKind::ThroughHole,
                    shape,
                    x_mm: 0.0,
                    y_mm: y,
                    width_mm: 1.70,
                    height_mm: 1.70,
                    drill_mm: 1.00,
                });
            }
            let hh = 0.5 * (n as f64) * 2.54;
            (pads, rect_silk(1.27, hh), 3.04, (n as f64) * 2.54 + 0.50)
        }
        FootprintPackage::Tqfp32 => {
            let mut pads = Vec::with_capacity(32);
            let pitch = 0.80;
            let span = 3.5 * pitch;
            let offset = 4.25;
            // Left (1..=8), Bottom (9..=16), Right (17..=24), Top (25..=32)
            for i in 0..8 {
                let y = span - (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 1).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -offset,
                    y_mm: y,
                    width_mm: 1.20,
                    height_mm: 0.45,
                    drill_mm: 0.0,
                });
            }
            for i in 0..8 {
                let x = -span + (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 9).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: x,
                    y_mm: -offset,
                    width_mm: 0.45,
                    height_mm: 1.20,
                    drill_mm: 0.0,
                });
            }
            for i in 0..8 {
                let y = -span + (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 17).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: offset,
                    y_mm: y,
                    width_mm: 1.20,
                    height_mm: 0.45,
                    drill_mm: 0.0,
                });
            }
            for i in 0..8 {
                let x = span - (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 25).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: x,
                    y_mm: offset,
                    width_mm: 0.45,
                    height_mm: 1.20,
                    drill_mm: 0.0,
                });
            }
            (pads, rect_silk(3.55, 3.55), 10.20, 10.20)
        }
        FootprintPackage::UsbCReceptacle => {
            let mut pads = Vec::with_capacity(16);
            // 12 signal/power SMD pins on 0.50 mm pitch + 4 THT shield tabs
            let signals = [
                "GND1", "VBUS1", "SBU2", "CC1", "DN2", "DP1", "DN1", "DP2", "CC2", "SBU1", "VBUS2",
                "GND2",
            ];
            for (i, pin) in signals.iter().enumerate() {
                let x = -2.75 + (i as f64) * 0.50;
                pads.push(LocalPad {
                    pin: (*pin).into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: x,
                    y_mm: 3.10,
                    width_mm: 0.30,
                    height_mm: 1.15,
                    drill_mm: 0.0,
                });
            }
            for (idx, (sx, sy)) in [(-4.32, 2.30), (4.32, 2.30), (-4.32, -1.50), (4.32, -1.50)]
                .into_iter()
                .enumerate()
            {
                pads.push(LocalPad {
                    pin: format!("SH{}", idx + 1),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Oval,
                    x_mm: sx,
                    y_mm: sy,
                    width_mm: 1.40,
                    height_mm: 2.10,
                    drill_mm: 0.85,
                });
            }
            (pads, rect_silk(4.50, 3.65), 9.60, 8.20)
        }
        FootprintPackage::Sot223 => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -2.30,
                    y_mm: -3.15,
                    width_mm: 1.10,
                    height_mm: 1.80,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 0.0,
                    y_mm: -3.15,
                    width_mm: 1.10,
                    height_mm: 1.80,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "3".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 2.30,
                    y_mm: -3.15,
                    width_mm: 1.10,
                    height_mm: 1.80,
                    drill_mm: 0.0,
                },
                LocalPad {
                    pin: "4".into(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: 0.0,
                    y_mm: 3.15,
                    width_mm: 3.40,
                    height_mm: 1.80,
                    drill_mm: 0.0,
                },
            ],
            rect_silk(3.35, 1.85),
            7.20,
            8.60,
        ),
        FootprintPackage::To220 => (
            vec![
                LocalPad {
                    pin: "1".into(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Rect,
                    x_mm: -2.54,
                    y_mm: 0.0,
                    width_mm: 1.80,
                    height_mm: 1.80,
                    drill_mm: 1.00,
                },
                LocalPad {
                    pin: "2".into(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Circle,
                    x_mm: 0.0,
                    y_mm: 0.0,
                    width_mm: 1.80,
                    height_mm: 1.80,
                    drill_mm: 1.00,
                },
                LocalPad {
                    pin: "3".into(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Circle,
                    x_mm: 2.54,
                    y_mm: 0.0,
                    width_mm: 1.80,
                    height_mm: 1.80,
                    drill_mm: 1.00,
                },
            ],
            rect_silk(5.10, 2.30),
            10.80,
            5.20,
        ),
        FootprintPackage::Qfn24 => {
            let mut pads = Vec::with_capacity(25);
            let pitch = 0.50;
            let span = 2.5 * pitch;
            let offset = 1.95;
            for i in 0..6 {
                let y = span - (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 1).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: -offset,
                    y_mm: y,
                    width_mm: 0.80,
                    height_mm: 0.28,
                    drill_mm: 0.0,
                });
            }
            for i in 0..6 {
                let x = -span + (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 7).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: x,
                    y_mm: -offset,
                    width_mm: 0.28,
                    height_mm: 0.80,
                    drill_mm: 0.0,
                });
            }
            for i in 0..6 {
                let y = -span + (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 13).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: offset,
                    y_mm: y,
                    width_mm: 0.80,
                    height_mm: 0.28,
                    drill_mm: 0.0,
                });
            }
            for i in 0..6 {
                let x = span - (i as f64) * pitch;
                pads.push(LocalPad {
                    pin: (i + 19).to_string(),
                    kind: PadKind::Smd,
                    shape: PadShape::Rect,
                    x_mm: x,
                    y_mm: offset,
                    width_mm: 0.28,
                    height_mm: 0.80,
                    drill_mm: 0.0,
                });
            }
            pads.push(LocalPad {
                pin: "EP".into(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 2.45,
                height_mm: 2.45,
                drill_mm: 0.0,
            });
            (pads, rect_silk(2.05, 2.05), 5.20, 5.20)
        }
        FootprintPackage::Dip16 => {
            let mut pads = Vec::with_capacity(16);
            for i in 0..8 {
                let y = 8.89 - (i as f64) * 2.54;
                let shape = if i == 0 {
                    PadShape::Rect
                } else {
                    PadShape::Circle
                };
                pads.push(LocalPad {
                    pin: (i + 1).to_string(),
                    kind: PadKind::ThroughHole,
                    shape,
                    x_mm: -3.81,
                    y_mm: y,
                    width_mm: 1.60,
                    height_mm: 1.60,
                    drill_mm: 0.80,
                });
            }
            for i in 0..8 {
                let y = -8.89 + (i as f64) * 2.54;
                pads.push(LocalPad {
                    pin: (i + 9).to_string(),
                    kind: PadKind::ThroughHole,
                    shape: PadShape::Circle,
                    x_mm: 3.81,
                    y_mm: y,
                    width_mm: 1.60,
                    height_mm: 1.60,
                    drill_mm: 0.80,
                });
            }
            (pads, rect_silk(3.00, 10.00), 9.72, 20.40)
        }
        FootprintPackage::MountingHoleM3 => (
            vec![LocalPad {
                pin: "1".into(),
                kind: PadKind::ThroughHole,
                shape: PadShape::Circle,
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 5.80,
                height_mm: 5.80,
                drill_mm: 3.20,
            }],
            rect_silk(3.10, 3.10),
            6.40,
            6.40,
        ),
    }
}

/// Construct a placed footprint with exact IPC-7351 geometry and pin-to-net bindings.
#[allow(clippy::too_many_arguments)]
pub fn place_footprint(
    refdes: impl Into<String>,
    value: impl Into<String>,
    mpn: impl Into<String>,
    package: FootprintPackage,
    x_mm: f64,
    y_mm: f64,
    rotation_deg: f64,
    bottom_side: bool,
    pin_nets: &[(&str, &str)],
) -> PlacedFootprint {
    let (local_pads, local_silk, courtyard_w_mm, courtyard_h_mm) = build_package_geometry(package);
    let mut map = BTreeMap::new();
    for &(pin, net) in pin_nets {
        map.insert(pin.to_string(), net.to_string());
    }
    PlacedFootprint {
        refdes: refdes.into(),
        value: value.into(),
        mpn: mpn.into(),
        package,
        x_mm,
        y_mm,
        rotation_deg,
        bottom_side,
        courtyard_w_mm,
        courtyard_h_mm,
        local_pads,
        local_silk,
        pin_nets: map,
    }
}

impl PlacedFootprint {
    fn transform_pt(&self, lx: f64, ly: f64) -> (f64, f64) {
        let sx = if self.bottom_side { -lx } else { lx };
        let rad = self.rotation_deg.to_radians();
        let (s, c) = rad.sin_cos();
        (self.x_mm + sx * c - ly * s, self.y_mm + sx * s + ly * c)
    }

    fn is_quarter_turn(&self) -> bool {
        let m = self.rotation_deg.rem_euclid(180.0);
        (m - 90.0).abs() < 45.0
    }

    /// Transform all pads into absolute board coordinates.
    pub fn absolute_pads(&self) -> Vec<AbsolutePad> {
        let swap = self.is_quarter_turn();
        self.local_pads
            .iter()
            .map(|p| {
                let (ax, ay) = self.transform_pt(p.x_mm, p.y_mm);
                let (w, h) = if swap {
                    (p.height_mm, p.width_mm)
                } else {
                    (p.width_mm, p.height_mm)
                };
                let net = self
                    .pin_nets
                    .get(&p.pin)
                    .cloned()
                    .unwrap_or_else(|| format!("UNCONNECTED_{}_{}", self.refdes, p.pin));
                AbsolutePad {
                    refdes: self.refdes.clone(),
                    pin: p.pin.clone(),
                    net,
                    kind: p.kind,
                    shape: p.shape,
                    x_mm: ax,
                    y_mm: ay,
                    width_mm: w,
                    height_mm: h,
                    drill_mm: p.drill_mm,
                    bottom_side: self.bottom_side,
                }
            })
            .collect()
    }

    /// Transform all silkscreen lines into absolute board coordinates.
    pub fn absolute_silk(&self) -> Vec<SilkLine> {
        self.local_silk
            .iter()
            .map(|l| {
                let (x1, y1) = self.transform_pt(l.x1_mm, l.y1_mm);
                let (x2, y2) = self.transform_pt(l.x2_mm, l.y2_mm);
                SilkLine {
                    x1_mm: x1,
                    y1_mm: y1,
                    x2_mm: x2,
                    y2_mm: y2,
                }
            })
            .collect()
    }

    /// Axis-aligned courtyard bounding box `(x0, y0, x1, y1)` in mm.
    pub fn courtyard_bbox(&self) -> (f64, f64, f64, f64) {
        let (w, h) = if self.is_quarter_turn() {
            (self.courtyard_h_mm, self.courtyard_w_mm)
        } else {
            (self.courtyard_w_mm, self.courtyard_h_mm)
        };
        (
            self.x_mm - 0.5 * w,
            self.y_mm - 0.5 * h,
            self.x_mm + 0.5 * w,
            self.y_mm + 0.5 * h,
        )
    }
}
