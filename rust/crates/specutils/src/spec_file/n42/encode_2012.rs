// Ported from: src/SpecFile_n42.cpp (create_2012_N42_xml, write_2012_N42, and helpers)

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Arc;

use crate::date_time::{TimePoint, is_special, to_extended_iso_string};
use crate::energy_calibration::{
    EnergyCalType, EnergyCalibration, fullrangefraction_coef_to_polynomial,
};
use crate::location::{LocationState, StateType};
use crate::parse_utils::{
    compress_to_counted_zeros, convert_n42_instrument_type_from_2006_to_2012,
};
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{
    DetectorType, OccupancyStatus, QualityStatus, SourceType, derived_data_properties,
    detector_type_to_string, measurement_properties,
};
use crate::spec_file::measurement::Measurement;
use crate::spec_file::n42::analysis::add_analysis_results_to_2012_n42;
use crate::spec_file::n42::helpers::{
    S_ENERGY_CAL_NOT_AVAILABLE_REMARK, S_FRF_TO_POLY_REMARK, S_PARSER_WARN_PREFIX,
    S_UNNAMED_DET_PLACEHOLDER, SPEC_FILE_2012_N42_VERSION, add_multimedia_data_to_2012_n42,
    determine_gamma_detector_kind_code, format_g, is_written_as_rad_measurement,
    remark_value_for_pcf_tag,
};
use crate::string_algo::{icontains, iequals_ascii, ireplace_all, istarts_with, starts_with};
use crate::xml_dom::XmlNode;

type EnergyCalToIndexMap = BTreeMap<usize, usize>;

fn add_calibration_to_2012_n42_xml(
    energy_cal: &EnergyCalibration,
    num_gamma_channel: usize,
    rad_instrument_data: &mut XmlNode,
    cal_number: usize,
) {
    let mut remark = String::new();
    let mut valuestr = String::new();

    let coefname: Option<&str> = match energy_cal.cal_type() {
        EnergyCalType::InvalidEquationType => {
            valuestr.push_str("0 0 0");
            remark = S_ENERGY_CAL_NOT_AVAILABLE_REMARK.to_owned();
            Some("CoefficientValues")
        }
        EnergyCalType::FullRangeFraction => {
            remark = S_FRF_TO_POLY_REMARK.to_owned();
            let coefs =
                fullrangefraction_coef_to_polynomial(energy_cal.coefficients(), num_gamma_channel);
            let ncoef = 3usize.max(coefs.len());
            for j in 0..ncoef {
                if j > 0 {
                    valuestr.push(' ');
                }
                let v = coefs.get(j).copied().unwrap_or(0.0);
                valuestr.push_str(&format_g(f64::from(v), 9, false));
            }
            Some("CoefficientValues")
        }
        EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
            let coefs = energy_cal.coefficients();
            let ncoef = 3usize.max(coefs.len());
            for j in 0..ncoef {
                if j > 0 {
                    valuestr.push(' ');
                }
                let v = coefs.get(j).copied().unwrap_or(0.0);
                valuestr.push_str(&format_g(f64::from(v), 9, false));
            }
            Some("CoefficientValues")
        }
        EnergyCalType::LowerChannelEdge => {
            let b = energy_cal.coefficients();
            for (j, &v) in b.iter().enumerate() {
                if j > 0 {
                    valuestr.push(' ');
                }
                valuestr.push_str(&format!("{v}"));
            }
            if b.len() >= 2 && b.len() <= num_gamma_channel {
                let upper = 2.0 * b[b.len() - 1] - b[b.len() - 2];
                valuestr.push_str(&format!(" {upper}"));
            }
            Some("EnergyBoundaryValues")
        }
    };

    let mut cal_node: Option<XmlNode> = None;

    if let Some(cname) = coefname {
        let mut node = XmlNode::new("EnergyCalibration");
        node.add_attr("id", format!("EnergyCal{cal_number}"));
        if !remark.is_empty() {
            node.append_child(XmlNode::with_value("Remark", remark));
        }
        node.append_child(XmlNode::with_value(cname, valuestr));
        cal_node = Some(node);
    }

    let devpairs = energy_cal.deviation_pairs();
    if !devpairs.is_empty() {
        let mut energy_values = String::new();
        let mut energy_dev_values = String::new();
        for (j, &(e, d)) in devpairs.iter().enumerate() {
            if j > 0 {
                energy_values.push(' ');
                energy_dev_values.push(' ');
            }
            energy_values.push_str(&format_g(f64::from(e), 9, false));
            energy_dev_values.push_str(&format_g(f64::from(d), 9, false));
        }
        let node = cal_node.get_or_insert_with(|| XmlNode::new("EnergyCalibration"));
        node.append_child(XmlNode::with_value("EnergyValues", energy_values));
        node.append_child(XmlNode::with_value(
            "EnergyDeviationValues",
            energy_dev_values,
        ));
    }

    if let Some(node) = cal_node {
        rad_instrument_data.append_child(node);
    }
}

fn insert_n42_calibration_nodes(
    measurements: &[Arc<Measurement>],
    rad_instrument_data: &mut XmlNode,
    cal_to_spec_map: &mut EnergyCalToIndexMap,
) {
    cal_to_spec_map.clear();
    for (i, meas) in measurements.iter().enumerate() {
        let nchan = meas.num_gamma_channels();
        if nchan == 0 {
            continue;
        }
        let key = Arc::as_ptr(&meas.energy_calibration) as usize;
        if let std::collections::btree_map::Entry::Vacant(e) = cal_to_spec_map.entry(key) {
            e.insert(i);
            add_calibration_to_2012_n42_xml(
                &meas.energy_calibration,
                nchan,
                rad_instrument_data,
                i,
            );
        }
    }
}

fn add_spectra_to_measurement_node_in_2012_n42_xml(
    rad_measurement: &mut XmlNode,
    measurements: &[&Arc<Measurement>],
    calibids: &[usize],
    positional_meas_id: bool,
) {
    if measurements.is_empty() || measurements.len() != calibids.len() {
        return;
    }

    let rad_meas_id = rad_measurement.first_attr("id").unwrap_or("").to_owned();

    let mut starttime = measurements[0].start_time();
    let mut occupancy = measurements[0].occupied;
    let mut source_type = measurements[0].source_type;
    let mut realtime_used = measurements[0].real_time;

    let mut rad_det_states: BTreeMap<String, Arc<LocationState>> = BTreeMap::new();
    let mut instrument_state: Option<Arc<LocationState>> = None;
    let mut item_states: BTreeMap<usize, Arc<LocationState>> = BTreeMap::new();

    for m in measurements {
        realtime_used = realtime_used.max(m.real_time);
        let tst = m.start_time();
        if !is_special(tst) && !(starttime < tst) {
            starttime = tst;
        }

        if m.occupied == OccupancyStatus::Occupied || occupancy == OccupancyStatus::Unknown {
            occupancy = m.occupied;
        }

        if m.source_type != SourceType::Unknown {
            source_type = source_type.max(m.source_type);
        }
    }

    let realtime = format!("PT{realtime_used:.6}S");
    let startstr = format!("{}Z", to_extended_iso_string(starttime));

    let classcode = match source_type {
        SourceType::Background => "Background",
        SourceType::Calibration => "Calibration",
        SourceType::Foreground => "Foreground",
        SourceType::IntrinsicActivity => "IntrinsicActivity",
        SourceType::Unknown => "NotSpecified",
    };

    let occupied: Option<&str> = match occupancy {
        OccupancyStatus::NotOccupied => Some("false"),
        OccupancyStatus::Occupied => Some("true"),
        OccupancyStatus::Unknown => None,
    };

    rad_measurement.append_child(XmlNode::with_value("MeasurementClassCode", classcode));

    if !is_special(measurements[0].start_time()) {
        rad_measurement.append_child(XmlNode::with_value("StartDateTime", startstr));
    }

    if measurements[0].real_time > 0.0 {
        rad_measurement.append_child(XmlNode::with_value("RealTimeDuration", realtime));
    }

    let mut det_states: BTreeMap<String, XmlNode> = BTreeMap::new();
    let mut spectrum_nodes: Vec<XmlNode> = Vec::new();
    let mut gross_count_nodes: Vec<XmlNode> = Vec::new();
    let mut dose_rate_nodes: Vec<XmlNode> = Vec::new();
    let mut exposure_rate_nodes: Vec<XmlNode> = Vec::new();

    for (idx, m) in measurements.iter().enumerate() {
        let calibid = calibids[idx];

        let livetime = format!("PT{:.6}S", m.live_time);
        let calibstr = format!("EnergyCal{calibid}");

        let mut spec_idstr = if icontains(&rad_meas_id, "Det") {
            format!("{rad_meas_id}Spectrum")
        } else if !rad_meas_id.is_empty() && !positional_meas_id {
            format!("{rad_meas_id}Det{}Spectrum", m.detector_number)
        } else {
            format!("Sample{}Det{}Spectrum", m.sample_number, m.detector_number)
        };

        if m.derived_data_properties != 0 {
            let props = m.derived_data_properties;
            if (props & derived_data_properties::ITEM_OF_INTEREST_SUM) != 0 {
                spec_idstr.push_str("-MeasureSum");
            }
            if (props & derived_data_properties::USED_FOR_ANALYSIS) != 0 {
                spec_idstr.push_str("-Analysis");
            }
            if (props & derived_data_properties::PROCESSED_FURTHER) != 0 {
                spec_idstr.push_str("-Processed");
            }
            if (props & derived_data_properties::BACKGROUND_SUBTRACTED) != 0 {
                spec_idstr.push_str("-BGSub");
            }
            if (props & derived_data_properties::SUM_OF_OTHER_DETECTORS) != 0 {
                spec_idstr.push_str("-DetSum");
            }
        }

        let detnam = if m.detector_name.is_empty() {
            S_UNNAMED_DET_PLACEHOLDER.to_owned()
        } else {
            m.detector_name.clone()
        };

        let zerocompressed = true;
        let has_gamma = m.gamma_counts.as_ref().is_some_and(|c| !c.is_empty());

        let mut channeldata = String::new();
        if has_gamma && let Some(gc) = &m.gamma_counts {
            let compressed = compress_to_counted_zeros(gc);
            channeldata.reserve(compressed.len() * 4);
            for (j, &val) in compressed.iter().enumerate() {
                if j > 0 {
                    channeldata.push(' ');
                }
                channeldata.push_str(&format_g(f64::from(val), 8, true));
            }
        }

        let mut neutcounts = String::new();
        if m.neutron_counts.len() > 1 {
            for (j, &val) in m.neutron_counts.iter().enumerate() {
                if j > 0 {
                    neutcounts.push(' ');
                }
                neutcounts.push_str(&format_g(f64::from(val), 8, true));
            }
        } else {
            neutcounts.push_str(&format_g(m.neutron_counts_sum, 8, true));
        }

        if let Some(location_state) = &m.location {
            match location_state.state_type {
                StateType::Detector => {
                    rad_det_states.insert(detnam.clone(), Arc::clone(location_state));
                }
                StateType::Instrument => {
                    instrument_state = Some(Arc::clone(location_state));
                }
                StateType::Item => {
                    item_states.insert(
                        Arc::as_ptr(location_state) as usize,
                        Arc::clone(location_state),
                    );
                }
                StateType::Undefined => {
                    if instrument_state.is_none() {
                        instrument_state = Some(Arc::clone(location_state));
                    }
                }
            }
        }

        if has_gamma {
            let mut spectrum = XmlNode::new("Spectrum");
            if (f64::from(m.real_time) - f64::from(realtime_used)).abs() > 0.00001 {
                spectrum.append_child(XmlNode::with_value(
                    "Remark",
                    format!("RealTime: PT{:.6}S", m.real_time),
                ));
            }
            if !m.title.is_empty() {
                spectrum.append_child(XmlNode::with_value("Remark", format!("Title: {}", m.title)));
            }
            if m.pcf_tag != 0 {
                spectrum.append_child(XmlNode::with_value(
                    "Remark",
                    remark_value_for_pcf_tag(m.pcf_tag),
                ));
            }
            for rem in &m.remarks {
                if !rem.is_empty() {
                    spectrum.append_child(XmlNode::with_value("Remark", rem.clone()));
                }
            }
            for pw in &m.parse_warnings {
                if pw.is_empty() {
                    continue;
                }
                let valstr = if starts_with(pw, S_PARSER_WARN_PREFIX) {
                    pw.clone()
                } else {
                    format!("{S_PARSER_WARN_PREFIX}{pw}")
                };
                spectrum.append_child(XmlNode::with_value("Remark", valstr));
            }

            spectrum.add_attr("energyCalibrationReference", calibstr);
            spectrum.add_attr("radDetectorInformationReference", detnam.clone());
            spectrum.add_attr("id", spec_idstr);

            if m.live_time > 0.0 {
                spectrum.append_child(XmlNode::with_value("LiveTimeDuration", livetime));
            }

            if !channeldata.is_empty() {
                let mut ch_node = XmlNode::with_value("ChannelData", channeldata);
                if zerocompressed {
                    ch_node.add_attr("compressionCode", "CountedZeroes");
                }
                spectrum.append_child(ch_node);
            }

            spectrum_nodes.push(spectrum);
        }

        if m.contained_neutron {
            let mut gross = XmlNode::new("GrossCounts");

            if !has_gamma {
                if (f64::from(m.real_time) - f64::from(realtime_used)).abs() > 0.00001 {
                    gross.append_child(XmlNode::with_value(
                        "Remark",
                        format!("RealTime: PT{:.6}S", m.real_time),
                    ));
                }
                if !m.title.is_empty() {
                    gross
                        .append_child(XmlNode::with_value("Remark", format!("Title: {}", m.title)));
                }
                if m.pcf_tag != 0 {
                    gross.append_child(XmlNode::with_value(
                        "Remark",
                        remark_value_for_pcf_tag(m.pcf_tag),
                    ));
                }
                for rem in &m.remarks {
                    if !rem.is_empty() {
                        gross.append_child(XmlNode::with_value("Remark", rem.clone()));
                    }
                }
            }

            let neut_id = if rad_meas_id.is_empty() || positional_meas_id {
                format!("Sample{}Neutron{}", m.sample_number, m.detector_number)
            } else {
                format!("{rad_meas_id}Neutron{}", m.detector_number)
            };

            gross.add_attr("id", neut_id);
            gross.add_attr("radDetectorInformationReference", detnam.clone());

            gross.append_child(XmlNode::with_value(
                "LiveTimeDuration",
                format!("PT{:.6}S", m.neutron_live_time()),
            ));
            gross.append_child(XmlNode::with_value("CountData", neutcounts));
            gross_count_nodes.push(gross);
        }

        if m.dose_rate >= 0.0 {
            let mut dose = XmlNode::new("DoseRate");
            dose.add_attr("id", format!("dose-{}-{detnam}", m.sample_number));
            dose.add_attr("radDetectorInformationReference", detnam.clone());
            dose.append_child(XmlNode::with_value(
                "DoseRateValue",
                format_g(f64::from(m.dose_rate), 8, true),
            ));
            dose_rate_nodes.push(dose);
        }

        if m.exposure_rate >= 0.0 {
            let mut exp = XmlNode::new("ExposureRate");
            exp.add_attr("id", format!("exposure-{}-{detnam}", m.sample_number));
            exp.add_attr("radDetectorInformationReference", detnam.clone());
            exp.append_child(XmlNode::with_value(
                "ExposureRateValue",
                format_g(f64::from(m.exposure_rate), 8, true),
            ));
            exposure_rate_nodes.push(exp);
        }

        match m.quality_status {
            QualityStatus::Good => {}
            QualityStatus::Suspect | QualityStatus::Bad => {
                let mut state = XmlNode::new("RadDetectorState");
                let fault = if m.quality_status == QualityStatus::Suspect {
                    "Warning"
                } else {
                    "Fatal"
                };
                state.append_child(XmlNode::with_value("Fault", fault));
                det_states.insert(detnam, state);
            }
            QualityStatus::Missing => {
                let mut state = XmlNode::new("RadDetectorState");
                state.append_child(XmlNode::with_value(
                    "Remark",
                    "InterSpec could not determine detector state.",
                ));
                det_states.insert(detnam, state);
            }
        }
    }

    for node in spectrum_nodes {
        rad_measurement.append_child(node);
    }
    for node in gross_count_nodes {
        rad_measurement.append_child(node);
    }
    for node in dose_rate_nodes {
        rad_measurement.append_child(node);
    }
    for node in exposure_rate_nodes {
        rad_measurement.append_child(node);
    }

    if let Some(inst_state) = instrument_state {
        let mut node = XmlNode::new("RadInstrumentState");
        node.add_attr("radInstrumentInformationReference", "InstInfo1");
        inst_state.add_to_n42_2012(&mut node);
        rad_measurement.append_child(node);
    }

    for (name, node) in &mut det_states {
        if let Some(loc) = rad_det_states.remove(name) {
            loc.add_to_n42_2012(node);
        }
    }
    for (name, loc) in rad_det_states {
        let mut node = XmlNode::new("RadDetectorState");
        loc.add_to_n42_2012(&mut node);
        det_states.insert(name, node);
    }
    for (name, mut node) in det_states {
        node.add_attr("radDetectorInformationReference", name);
        rad_measurement.append_child(node);
    }

    for loc in item_states.into_values() {
        let mut node = XmlNode::new("RadItemState");
        loc.add_to_n42_2012(&mut node);
        rad_measurement.append_child(node);
    }

    if let Some(occ) = occupied {
        rad_measurement.append_child(XmlNode::with_value("OccupancyIndicator", occ));
    }
}

impl SpecFile {
    /// Builds an in-memory N42-2012 `<RadInstrumentData>` XML tree representing this [`SpecFile`].
    // Ported from: src/SpecFile_n42.cpp:SpecFile::create_2012_N42_xml
    pub fn create_2012_n42_xml(&self) -> Option<XmlNode> {
        let mut rad_instrument_data = XmlNode::new("RadInstrumentData");
        rad_instrument_data.add_attr("n42DocUUID", self.uuid.clone());
        rad_instrument_data.add_attr("xmlns", "http://physics.nist.gov/N42/2011/N42");
        rad_instrument_data.add_attr("xmlns:InterSpec", "https://github.com/sandialabs/InterSpec");

        let now = TimePoint::now();
        rad_instrument_data.add_attr(
            "n42DocDateTime",
            format!("{}Z", to_extended_iso_string(now)),
        );

        let mut original_creator = String::new();
        for rem in &self.remarks {
            if rem.is_empty() {
                continue;
            }
            if starts_with(rem, "N42 file created by: ") {
                original_creator = rem[21..].to_owned();
                continue;
            }
            rad_instrument_data.append_child(XmlNode::with_value("Remark", rem.clone()));
        }

        for pw in &self.parse_warnings {
            let valstr = if starts_with(pw, S_PARSER_WARN_PREFIX) {
                pw.clone()
            } else {
                format!("{S_PARSER_WARN_PREFIX}{pw}")
            };
            rad_instrument_data.append_child(XmlNode::with_value("Remark", valstr));
        }

        if original_creator.is_empty() || original_creator == "InterSpec" {
            rad_instrument_data.append_child(XmlNode::with_value(
                "RadInstrumentDataCreatorName",
                "InterSpec",
            ));
        } else {
            ireplace_all(&mut original_creator, "InterSpec", "");
            ireplace_all(&mut original_creator, "  ", "");
            let creator = format!("InterSpec. Original file by {original_creator}");
            rad_instrument_data
                .append_child(XmlNode::with_value("RadInstrumentDataCreatorName", creator));
        }

        let mut classcode = convert_n42_instrument_type_from_2006_to_2012(&self.instrument_type);
        if classcode.is_empty() {
            classcode = "Other";
        }

        let mut descrip = String::new();
        if self.lane_number >= 0 {
            descrip.push_str(&format!("Lane {}", self.lane_number));
        }
        if !self.measurement_location_name.is_empty() {
            if !descrip.is_empty() {
                descrip.push(' ');
            }
            descrip.push_str("Location ");
            descrip.push_str(&self.measurement_location_name);
        }
        if !self.inspection.is_empty() {
            if !descrip.is_empty() {
                descrip.push(' ');
            }
            descrip.push_str("Inspection: ");
            descrip.push_str(&self.inspection);
        }

        let mut rad_inst_info = XmlNode::new("RadInstrumentInformation");
        rad_inst_info.add_attr("id", "InstInfo1");

        if !self.manufacturer.is_empty() {
            rad_inst_info.append_child(XmlNode::with_value(
                "RadInstrumentManufacturerName",
                self.manufacturer.clone(),
            ));
        } else {
            rad_inst_info.append_child(XmlNode::with_value(
                "RadInstrumentManufacturerName",
                "unknown",
            ));
        }

        if !self.instrument_id.is_empty() {
            rad_inst_info.append_child(XmlNode::with_value(
                "RadInstrumentIdentifier",
                self.instrument_id.clone(),
            ));
        }

        if !self.instrument_model.is_empty() {
            rad_inst_info.append_child(XmlNode::with_value(
                "RadInstrumentModelName",
                self.instrument_model.clone(),
            ));
        } else {
            rad_inst_info.append_child(XmlNode::with_value("RadInstrumentModelName", "unknown"));
        }

        if !descrip.is_empty() {
            rad_inst_info.append_child(XmlNode::with_value("RadInstrumentDescription", descrip));
        }

        rad_inst_info.append_child(XmlNode::with_value("RadInstrumentClassCode", classcode));

        for (name, version) in &self.component_versions {
            if istarts_with(name, "Software") && version == "Unknown" {
                continue;
            }
            let mut version_node = XmlNode::new("RadInstrumentVersion");
            let comp_name = if iequals_ascii(name, "Software") {
                format!("Original {name}")
            } else {
                name.clone()
            };
            version_node.append_child(XmlNode::with_value("RadInstrumentComponentName", comp_name));
            version_node.append_child(XmlNode::with_value(
                "RadInstrumentComponentVersion",
                version.clone(),
            ));
            rad_inst_info.append_child(version_node);
        }

        {
            let mut instvrsn = XmlNode::new("RadInstrumentVersion");
            instvrsn.append_child(XmlNode::with_value(
                "RadInstrumentComponentName",
                "Software",
            ));
            instvrsn.append_child(XmlNode::with_value(
                "RadInstrumentComponentVersion",
                "InterSpec",
            ));
            rad_inst_info.append_child(instvrsn);

            let mut ser_vrsn = XmlNode::new("RadInstrumentVersion");
            ser_vrsn.append_child(XmlNode::with_value(
                "RadInstrumentComponentName",
                "InterSpecN42Serialization",
            ));
            ser_vrsn.append_child(XmlNode::with_value(
                "RadInstrumentComponentVersion",
                SPEC_FILE_2012_N42_VERSION.to_string(),
            ));
            rad_inst_info.append_child(ser_vrsn);
        }

        if !self.measurement_operator.is_empty() {
            let mut chars_node = XmlNode::new("RadInstrumentCharacteristics");
            let mut group_node = XmlNode::new("CharacteristicGroup");
            let mut char_node = XmlNode::new("Characteristic");
            char_node.append_child(XmlNode::with_value("CharacteristicName", "Operator Name"));
            char_node.append_child(XmlNode::with_value(
                "CharacteristicValue",
                self.measurement_operator.clone(),
            ));
            group_node.append_child(char_node);
            chars_node.append_child(group_node);
            rad_inst_info.append_child(chars_node);
        }

        if self.detector_type != DetectorType::Unknown {
            let mut ext = XmlNode::new("RadInstrumentInformationExtension");
            ext.append_child(XmlNode::with_value(
                "InterSpec:DetectorType",
                detector_type_to_string(self.detector_type),
            ));
            rad_inst_info.append_child(ext);
        }

        rad_instrument_data.append_child(rad_inst_info);

        for (i, det_name) in self.detector_names.iter().enumerate() {
            let mut det_info = XmlNode::new("RadDetectorInformation");
            let id_val = if det_name.is_empty() {
                S_UNNAMED_DET_PLACEHOLDER
            } else {
                det_name.as_str()
            };
            det_info.add_attr("id", id_val);

            if !det_name.is_empty() {
                det_info.append_child(XmlNode::with_value("RadDetectorName", det_name.clone()));
            }

            let mut rad_det_desc = String::new();
            for m in &self.measurements {
                if &m.detector_name == det_name {
                    rad_det_desc = m.detector_description.clone();
                    break;
                }
            }

            if self.neutron_detector_names.contains(det_name) {
                let det_num = self.detector_numbers.get(i).copied().unwrap_or(-1);
                let mut hasgamma = false;
                for &sample in &self.sample_numbers {
                    if let Some(m) = self.measurement_by_det_num(sample, det_num)
                        && m.num_gamma_channels() > 0
                    {
                        hasgamma = true;
                        break;
                    }
                }
                if hasgamma {
                    det_info.append_child(XmlNode::with_value("RadDetectorCategoryCode", "Gamma"));
                    if !rad_det_desc.is_empty() {
                        rad_det_desc.push_str(", ");
                    }
                    rad_det_desc.push_str("Gamma and Neutron");
                } else {
                    det_info
                        .append_child(XmlNode::with_value("RadDetectorCategoryCode", "Neutron"));
                }
            } else {
                det_info.append_child(XmlNode::with_value("RadDetectorCategoryCode", "Gamma"));
            }

            let det_kind = determine_gamma_detector_kind_code(self);
            det_info.append_child(XmlNode::with_value("RadDetectorKindCode", det_kind));

            if !rad_det_desc.is_empty() {
                det_info.append_child(XmlNode::with_value("RadDetectorDescription", rad_det_desc));
            }

            rad_instrument_data.append_child(det_info);
        }

        let mut cal_to_spec_map = EnergyCalToIndexMap::new();
        insert_n42_calibration_nodes(
            &self.measurements,
            &mut rad_instrument_data,
            &mut cal_to_spec_map,
        );

        let mut first_sample_was_back = false;
        let sample_nums_vec: Vec<i32> = self.sample_numbers.iter().copied().collect();
        let first_sample_num = sample_nums_vec.first().copied();

        let mut well_behaving_samples = true;
        let is_passthrough =
            (self.properties_flags & measurement_properties::PASSTHROUGH_OR_SEARCH_MODE) != 0;
        let not_unique_samples = (self.properties_flags
            & measurement_properties::NOT_UNIQUE_SAMPLE_DETECTOR_NUMBERS)
            != 0;
        let not_sample_sorted =
            (self.properties_flags & measurement_properties::NOT_SAMPLE_DETECTOR_TIME_SORTED) != 0;
        let not_time_sorted =
            (self.properties_flags & measurement_properties::NOT_TIME_SORTED_ORDER) != 0;

        if self.detector_names.len() > 1
            && self.sample_numbers.len() > 7
            && is_passthrough
            && (not_unique_samples || not_sample_sorted || not_time_sorted)
        {
            'outer: for &sample in &sample_nums_vec {
                let sample_meas: Vec<&Arc<Measurement>> = self
                    .sample_measurements(sample)
                    .into_iter()
                    .filter(|m| is_written_as_rad_measurement(m))
                    .collect();
                if sample_meas.is_empty() {
                    continue;
                }
                let first_meas = sample_meas[0];
                let first_rt = first_meas.real_time;
                let first_time = first_meas.start_time();
                for (idx, m) in sample_meas.iter().enumerate().skip(1) {
                    well_behaving_samples =
                        (f64::from(first_rt) - f64::from(m.real_time)).abs() < 0.00001;
                    if m.source_type != SourceType::Background || idx != 0 {
                        well_behaving_samples =
                            well_behaving_samples && (first_time == m.start_time());
                    }
                    well_behaving_samples =
                        well_behaving_samples && (m.source_type == first_meas.source_type);
                    if !well_behaving_samples {
                        break 'outer;
                    }
                }
            }
        }

        for &sample_num in &self.sample_numbers {
            let all_sample_meas = self.sample_measurements(sample_num);
            let mut sample_meas: Vec<&Arc<Measurement>> = Vec::new();
            let mut sample_derived_data: Vec<&Arc<Measurement>> = Vec::new();
            for m in all_sample_meas {
                if is_written_as_rad_measurement(m) {
                    sample_meas.push(m);
                } else {
                    sample_derived_data.push(m);
                }
            }

            let mut add_sample_specs = |smeas: &[&Arc<Measurement>], is_derived: bool| {
                if smeas.is_empty() {
                    return;
                }

                let mut calid: Vec<usize> = Vec::with_capacity(smeas.len());
                for m in smeas {
                    let key = Arc::as_ptr(&m.energy_calibration) as usize;
                    let id = cal_to_spec_map.get(&key).copied().unwrap_or(0);
                    calid.push(id);
                }

                let mut starttime = smeas[0].start_time();
                let mut min_rtime = smeas[0].real_time;
                let mut max_rtime = smeas[0].real_time;
                for m in smeas.iter().skip(1) {
                    let tst = m.start_time();
                    if !is_special(tst) && !(starttime < tst) {
                        starttime = tst;
                    }
                    min_rtime = min_rtime.min(m.real_time);
                    max_rtime = max_rtime.max(m.real_time);
                }

                let mut sample_same_times = well_behaving_samples
                    && (f64::from(max_rtime) - f64::from(min_rtime)).abs() < 0.00001;

                for m in smeas.iter().skip(1) {
                    if !sample_same_times {
                        break;
                    }
                    if m.source_type != SourceType::Background
                        || Some(sample_num) != first_sample_num
                    {
                        sample_same_times = starttime == m.start_time();
                    }
                    sample_same_times =
                        sample_same_times && (m.source_type == smeas[0].source_type);
                }

                let derived_id_extension = || -> String {
                    let mut id_ext = String::new();
                    if !is_derived {
                        return id_ext;
                    }
                    let mut common_bits: u32 = u32::MAX;
                    for m in smeas {
                        common_bits &= m.derived_data_properties;
                    }
                    if (common_bits & derived_data_properties::ITEM_OF_INTEREST_SUM) != 0 {
                        id_ext.push_str("-MeasureSum");
                    }
                    if (common_bits & derived_data_properties::USED_FOR_ANALYSIS) != 0 {
                        id_ext.push_str("-Analysis");
                    }
                    if (common_bits & derived_data_properties::PROCESSED_FURTHER) != 0 {
                        id_ext.push_str("-Processed");
                    }
                    if (common_bits & derived_data_properties::BACKGROUND_SUBTRACTED) != 0 {
                        id_ext.push_str("-BGSub");
                    }
                    if (common_bits & derived_data_properties::SUM_OF_OTHER_DETECTORS) != 0 {
                        id_ext.push_str("-DetSum");
                    }
                    id_ext
                };

                let elem_name = if is_derived {
                    "DerivedData"
                } else {
                    "RadMeasurement"
                };

                if sample_same_times {
                    let base_id = if self.passthrough() {
                        if Some(sample_num) == first_sample_num
                            && smeas[0].source_type == SourceType::Background
                            && smeas[0].live_time > 10.0
                        {
                            first_sample_was_back = true;
                            "Background".to_owned()
                        } else {
                            let sn = if first_sample_was_back {
                                sample_nums_vec.partition_point(|&s| s < sample_num) as i32
                            } else {
                                sample_num
                            };
                            format!("Survey{sn}")
                        }
                    } else {
                        format!("Sample{sample_num}")
                    };

                    let id_attrib_val = format!("{base_id}{}", derived_id_extension());
                    let mut node = XmlNode::new(elem_name);
                    node.add_attr("id", id_attrib_val);

                    add_spectra_to_measurement_node_in_2012_n42_xml(
                        &mut node,
                        smeas,
                        &calid,
                        first_sample_was_back,
                    );
                    rad_instrument_data.append_child(node);
                } else {
                    let ext = derived_id_extension();
                    for (i, m) in smeas.iter().enumerate() {
                        let id_attrib_val =
                            format!("Sample{sample_num}Det{}{ext}", m.detector_number);
                        let mut node = XmlNode::new(elem_name);
                        node.add_attr("id", id_attrib_val);

                        add_spectra_to_measurement_node_in_2012_n42_xml(
                            &mut node,
                            &[*m],
                            &[calid[i]],
                            false,
                        );
                        rad_instrument_data.append_child(node);
                    }
                }
            };

            if !sample_meas.is_empty() {
                add_sample_specs(&sample_meas, false);
            }
            if !sample_derived_data.is_empty() {
                add_sample_specs(&sample_derived_data, true);
            }
        }

        if let Some(ana) = &self.detectors_analysis {
            add_analysis_results_to_2012_n42(ana, &mut rad_instrument_data);
        }

        if !self.multimedia_data.is_empty() {
            add_multimedia_data_to_2012_n42(&self.multimedia_data, &mut rad_instrument_data);
        }

        Some(rad_instrument_data)
    }

    /// Writes this spectrum file in ANSI N42.42-2012 XML format.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::write_2012_N42
    pub fn write_2012_n42<W: Write>(&self, ostr: &mut W) -> bool {
        let Some(doc) = self.create_2012_n42_xml() else {
            return false;
        };
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        doc.write_xml(&mut xml, Some(2));
        ostr.write_all(xml.as_bytes()).is_ok()
    }
}
