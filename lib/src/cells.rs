//! Sigil-Hvnt3r: LTE cell sightings for wardriving.
//!
//! The modem already tells us everything a cell wardriver wants: the RRC log (0xb0c0) carries each
//! broadcast message with the cell's EARFCN and PCI, and SIB1 among them names the operator (MCC/MNC),
//! the tracking area and the 28-bit cell identity. The ML1 logs (0xb17f serving, 0xb180 neighbours)
//! carry RSRP/RSRQ/RSSI in dBm. [`CellTracker`] joins the two by (EARFCN, PCI) and produces
//! [`CellSighting`]s, at most one per cell per [`CellTracker::min_interval_s`] unless the signal moved
//! by [`CellTracker::min_delta_db`] or the cell's identity was just learned.
//!
//! Neighbour cells are only measured (the UE never reads their SIB1 while idle), so they come
//! without an identity unless the modem camped on them earlier.

use std::collections::HashMap;

use deku::bitvec::*;
use serde::Serialize;
use telcom_parser::lte_rrc::{BCCH_DL_SCH_MessageType, BCCH_DL_SCH_MessageType_c1};

use crate::analysis::information_element::{InformationElement, LteInformationElement};
use crate::diag::Message;
use crate::diag::diaglog::LogBody;
use crate::gsmtap::parser as gsmtap_parser;

/// A cell's identity from its SIB1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CellIdentity {
    pub mcc: u16,
    pub mnc: u16,
    /// Number of MNC digits (2 or 3): "310-260" vs "311-480" style, and "05" vs "005".
    pub mncd: u8,
    pub tac: u32,
    /// The 28-bit E-UTRAN cell identity (eNB id << 8 | sector).
    pub ci: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CellSighting {
    /// Unix seconds (drift-corrected system time, not the modem clock).
    pub at: i64,
    pub earfcn: u32,
    pub pci: u16,
    /// LTE band from the EARFCN, 0 if unknown.
    pub band: u16,
    /// Downlink centre frequency in MHz, 0 if unknown.
    pub mhz: f64,
    /// "FDD", "TDD" or "" when unknown.
    pub duplex: &'static str,
    /// The cell the modem is camped on (as opposed to a measured neighbour).
    pub serving: bool,
    pub rsrp: Option<f32>,
    pub rsrq: Option<f32>,
    pub rssi: Option<f32>,
    pub id: Option<CellIdentity>,
}

type Key = (u32, u16);

#[derive(Default)]
struct Seen {
    at: i64,
    rsrp: Option<f32>,
    had_id: bool,
}

pub struct CellTracker {
    ids: HashMap<Key, CellIdentity>,
    last: HashMap<Key, Seen>,
    serving: Option<Key>,
    pub min_interval_s: i64,
    pub min_delta_db: f32,
}

impl Default for CellTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CellTracker {
    pub fn new() -> Self {
        Self {
            ids: HashMap::new(),
            last: HashMap::new(),
            serving: None,
            min_interval_s: 10,
            min_delta_db: 5.0,
        }
    }

    pub fn known_cells(&self) -> usize {
        self.ids.len()
    }

    pub fn serving(&self) -> Option<(u32, u16, Option<CellIdentity>)> {
        self.serving.map(|k| (k.0, k.1, self.ids.get(&k).copied()))
    }

    /// Feed one parsed diag message; `now` is Unix seconds. Returns the sightings worth reporting.
    pub fn process(&mut self, msg: &Message, now: i64) -> Vec<CellSighting> {
        let Message::Log { body, .. } = msg else {
            return Vec::new();
        };
        match body {
            LogBody::LteRrcOtaMessage { packet, .. } => {
                let key = (packet.get_earfcn(), packet.get_pci());
                let Some(id) = sib1_identity(msg) else {
                    return Vec::new();
                };
                let learned = self.ids.insert(key, id) != Some(id);
                self.serving = Some(key);
                if learned {
                    // A new identity is worth a row right away, even before the next measurement.
                    let rsrp = self.last.get(&key).and_then(|s| s.rsrp);
                    return self.emit(key, true, rsrp, None, None, now, true);
                }
                Vec::new()
            }
            LogBody::LteMl1ServingCellMeasurementAndEvaluation { data } => {
                let key = (data.get_earfcn(), data.get_pci());
                self.serving = Some(key);
                self.emit(
                    key,
                    true,
                    finite(data.get_meas_rsrp()),
                    finite(data.get_meas_rsrq()),
                    finite(data.get_meas_rssi()),
                    now,
                    false,
                )
            }
            LogBody::LteMl1NeighborCellsMeasurements { data } => {
                let earfcn = data.get_earfcn();
                let mut out = Vec::new();
                for c in &data.cells {
                    let key = (earfcn, c.pci);
                    if Some(key) == self.serving {
                        continue;
                    }
                    out.extend(self.emit(
                        key,
                        false,
                        finite(c.get_meas_rsrp()),
                        finite(c.get_meas_rsrq()),
                        finite(c.get_meas_rssi()),
                        now,
                        false,
                    ));
                }
                out
            }
            _ => Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        key: Key,
        serving: bool,
        rsrp: Option<f32>,
        rsrq: Option<f32>,
        rssi: Option<f32>,
        now: i64,
        force: bool,
    ) -> Vec<CellSighting> {
        let id = self.ids.get(&key).copied();
        let prev = self.last.entry(key).or_default();
        let due = force
            || prev.at == 0
            || now - prev.at >= self.min_interval_s
            || (id.is_some() && !prev.had_id)
            || matches!((rsrp, prev.rsrp), (Some(a), Some(b)) if (a - b).abs() >= self.min_delta_db);
        if !due {
            return Vec::new();
        }
        *prev = Seen {
            at: now,
            rsrp: rsrp.or(prev.rsrp),
            had_id: id.is_some(),
        };
        let (band, mhz, duplex) = earfcn_info(key.0);
        vec![CellSighting {
            at: now,
            earfcn: key.0,
            pci: key.1,
            band,
            mhz,
            duplex,
            serving,
            rsrp,
            rsrq,
            rssi,
            id,
        }]
    }
}

fn finite(v: f32) -> Option<f32> {
    // ML1 reports all-zero fields (which decode to -180 dBm etc.) when it has no measurement.
    (v.is_finite() && v > -170.0).then_some((v * 10.0).round() / 10.0)
}

/// The identity in a SIB1, if this message is one.
fn sib1_identity(msg: &Message) -> Option<CellIdentity> {
    let (_, gsmtap) = gsmtap_parser::parse(msg.clone()).ok()??;
    let InformationElement::LTE(lte) = InformationElement::try_from(&gsmtap).ok()? else {
        return None;
    };
    let LteInformationElement::BcchDlSch(sch) = &*lte else {
        return None;
    };
    let BCCH_DL_SCH_MessageType::C1(BCCH_DL_SCH_MessageType_c1::SystemInformationBlockType1(sib1)) =
        &sch.message
    else {
        return None;
    };
    let info = &sib1.cell_access_related_info;
    let plmn = &info.plmn_identity_list.0.first()?.plmn_identity;
    let mcc = plmn.mcc.as_ref()?;
    let digits = |d: &[telcom_parser::lte_rrc::MCC_MNC_Digit]| {
        d.iter().fold(0u16, |acc, x| acc * 10 + x.0 as u16)
    };
    Some(CellIdentity {
        mcc: digits(&mcc.0),
        mnc: digits(&plmn.mnc.0),
        mncd: plmn.mnc.0.len() as u8,
        tac: info.tracking_area_code.0.as_bitslice().load_be::<u32>(),
        ci: info.cell_identity.0.as_bitslice().load_be::<u32>(),
    })
}

/// (band, downlink MHz, duplex) for an LTE downlink EARFCN (3GPP TS 36.101 table 5.7.3-1).
pub fn earfcn_info(earfcn: u32) -> (u16, f64, &'static str) {
    // band, F_DL_low (MHz), N_Offs-DL, last EARFCN of the band, duplex
    const BANDS: &[(u16, f64, u32, u32, &str)] = &[
        (1, 2110.0, 0, 599, "FDD"),
        (2, 1930.0, 600, 1199, "FDD"),
        (3, 1805.0, 1200, 1949, "FDD"),
        (4, 2110.0, 1950, 2399, "FDD"),
        (5, 869.0, 2400, 2649, "FDD"),
        (7, 2620.0, 2750, 3449, "FDD"),
        (8, 925.0, 3450, 3799, "FDD"),
        (11, 1475.9, 4750, 4949, "FDD"),
        (12, 729.0, 5010, 5179, "FDD"),
        (13, 746.0, 5180, 5279, "FDD"),
        (14, 758.0, 5280, 5379, "FDD"),
        (17, 734.0, 5730, 5849, "FDD"),
        (18, 860.0, 5850, 5999, "FDD"),
        (19, 875.0, 6000, 6149, "FDD"),
        (20, 791.0, 6150, 6449, "FDD"),
        (21, 1495.9, 6450, 6599, "FDD"),
        (25, 1930.0, 8040, 8689, "FDD"),
        (26, 859.0, 8690, 9039, "FDD"),
        (28, 758.0, 9210, 9659, "FDD"),
        (29, 717.0, 9660, 9769, "FDD"),
        (30, 2350.0, 9770, 9869, "FDD"),
        (32, 1452.0, 9920, 10359, "FDD"),
        (34, 2010.0, 36200, 36349, "TDD"),
        (38, 2570.0, 37750, 38249, "TDD"),
        (39, 1880.0, 38250, 38649, "TDD"),
        (40, 2300.0, 38650, 39649, "TDD"),
        (41, 2496.0, 39650, 41589, "TDD"),
        (42, 3400.0, 41590, 43589, "TDD"),
        (43, 3600.0, 43590, 45589, "TDD"),
        (46, 5150.0, 46790, 54539, "TDD"),
        (48, 3550.0, 55240, 56739, "TDD"),
        (66, 2110.0, 66436, 67335, "FDD"),
        (71, 617.0, 68586, 68935, "FDD"),
    ];
    for &(band, f_low, offs, last, duplex) in BANDS {
        if (offs..=last).contains(&earfcn) {
            let mhz = f_low + 0.1 * (earfcn - offs) as f64;
            return (band, (mhz * 10.0).round() / 10.0, duplex);
        }
    }
    (0, 0.0, "")
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn test_earfcn_info() {
        assert_eq!(earfcn_info(2300), (4, 2145.0, "FDD"));
        assert_eq!(earfcn_info(1025), (2, 1972.5, "FDD"));
        assert_eq!(earfcn_info(5230), (13, 751.0, "FDD"));
        assert_eq!(earfcn_info(66786), (66, 2145.0, "FDD"));
        assert_eq!(earfcn_info(40072), (41, 2538.2, "TDD"));
        assert_eq!(earfcn_info(99999), (0, 0.0, ""));
    }
}
