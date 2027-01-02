//! Physical FR-4 PCB stackup & copper geometry primitives.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CopperLayer {
    FCu,
    In1Cu,
    In2Cu,
    BCu,
}

impl CopperLayer {
    pub fn kicad_name(self) -> &'static str {
        match self {
            CopperLayer::FCu => "F.Cu",
            CopperLayer::In1Cu => "In1.Cu",
            CopperLayer::In2Cu => "In2.Cu",
            CopperLayer::BCu => "B.Cu",
        }
    }

    pub fn from_kicad_name(s: &str) -> Option<Self> {
        match s {
            "F.Cu" => Some(CopperLayer::FCu),
            "In1.Cu" => Some(CopperLayer::In1Cu),
            "In2.Cu" => Some(CopperLayer::In2Cu),
            "B.Cu" => Some(CopperLayer::BCu),
            _ => None,
        }
    }

    pub fn is_external(self) -> bool {
        matches!(self, CopperLayer::FCu | CopperLayer::BCu)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PcbStackup {
    pub name: String,
    pub layer_count: u8,
    pub board_thickness_mm: f64,
    /// Height from outer signal layer to nearest reference plane (mm).
    pub outer_dielectric_h_mm: f64,
    /// Outer copper thickness (um): 1 oz = 35 um, 2 oz = 70 um.
    pub outer_copper_um: f64,
    /// Inner copper thickness (um): 0.5 oz = 17.5 um, 1 oz = 35 um.
    pub inner_copper_um: f64,
    /// Relative permittivity (FR-4 nominal = 4.4).
    pub er: f64,
    /// Dielectric loss tangent (FR-4 nominal = 0.02).
    pub tan_delta: f64,
    /// Via barrel copper plating thickness (um, IPC Class 2 >= 20 um).
    pub via_plating_um: f64,
    /// Glass transition temperature Tg (C, standard FR-4 = 130 C).
    pub tg_c: f64,
}

impl PcbStackup {
    pub fn fr4_2layer_1oz() -> Self {
        Self {
            name: "FR4-2L-1oz-1.6mm".to_string(),
            layer_count: 2,
            board_thickness_mm: 1.6,
            outer_dielectric_h_mm: 1.6,
            outer_copper_um: 35.0,
            inner_copper_um: 0.0,
            er: 4.4,
            tan_delta: 0.02,
            via_plating_um: 25.0,
            tg_c: 130.0,
        }
    }

    pub fn fr4_4layer_1oz() -> Self {
        Self {
            name: "FR4-4L-1oz-1.6mm".to_string(),
            layer_count: 4,
            board_thickness_mm: 1.6,
            outer_dielectric_h_mm: 0.20,
            outer_copper_um: 35.0,
            inner_copper_um: 17.5,
            er: 4.4,
            tan_delta: 0.02,
            via_plating_um: 25.0,
            tg_c: 130.0,
        }
    }

    pub fn copper_thickness_m(&self, layer: CopperLayer) -> f64 {
        let um = if layer.is_external() {
            self.outer_copper_um
        } else if self.inner_copper_um > 0.0 {
            self.inner_copper_um
        } else {
            self.outer_copper_um
        };
        um * 1e-6
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.er.is_finite() || self.er < 1.0 {
            return Err("stackup er must be >= 1.0".to_string());
        }
        if !self.outer_dielectric_h_mm.is_finite() || self.outer_dielectric_h_mm <= 0.0 {
            return Err("stackup outer_dielectric_h_mm must be > 0".to_string());
        }
        if !self.outer_copper_um.is_finite() || self.outer_copper_um <= 0.0 {
            return Err("stackup outer_copper_um must be > 0".to_string());
        }
        if !self.board_thickness_mm.is_finite() || self.board_thickness_mm <= 0.0 {
            return Err("stackup board_thickness_mm must be > 0".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceSegment {
    pub id: String,
    pub net: String,
    pub layer: CopperLayer,
    pub x1_mm: f64,
    pub y1_mm: f64,
    pub x2_mm: f64,
    pub y2_mm: f64,
    pub width_mm: f64,
    pub is_power_net: bool,
    pub max_voltage_v: f64,
}

impl TraceSegment {
    pub fn length_mm(&self) -> f64 {
        let dx: f64 = self.x2_mm - self.x1_mm;
        let dy: f64 = self.y2_mm - self.y1_mm;
        (dx * dx + dy * dy).sqrt()
    }

    pub fn length_m(&self) -> f64 {
        self.length_mm() * 1e-3
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Via {
    pub id: String,
    pub net: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub drill_mm: f64,
    pub pad_diameter_mm: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PcbBoard {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
    pub stackup: PcbStackup,
    pub segments: Vec<TraceSegment>,
    pub vias: Vec<Via>,
}
