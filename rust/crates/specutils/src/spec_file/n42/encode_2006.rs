// Ported from: src/SpecFile_n42.cpp (Measurement::write_2006_N42_xml, SpecFile::write_2006_N42)

use std::io::Write;

use crate::date_time::{is_special, to_extended_iso_string};
use crate::energy_calibration::EnergyCalType;
use crate::parse_utils::compress_to_counted_zeros;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, QualityStatus, SourceType};
use crate::spec_file::measurement::Measurement;
use crate::spec_file::n42::helpers::{
    S_UNNAMED_DET_PLACEHOLDER, remark_value_for_pcf_tag, xml_escape,
};
use crate::string_algo::trim;

const ENDLINE: &str = "\r\n";

impl Measurement {
    /// Writes this measurement as N42-2006 `<CountDoseData>` and `<Spectrum>` XML fragments.
    // Ported from: src/SpecFile_n42.cpp:Measurement::write_2006_N42_xml
    pub fn write_2006_n42_xml<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_2006_n42_xml_inner(ostr).is_ok()
    }

    fn write_2006_n42_xml_inner<W: Write>(&self, ostr: &mut W) -> std::io::Result<()> {
        let detname = if self.detector_name.is_empty() {
            S_UNNAMED_DET_PLACEHOLDER
        } else {
            self.detector_name.as_str()
        };

        let has_gamma = self.gamma_counts.as_ref().is_some_and(|c| !c.is_empty());

        if self.contained_neutron {
            write!(
                ostr,
                "    <CountDoseData DetectorType=\"Neutron\">{ENDLINE}"
            )?;
            write!(
                ostr,
                "      <SampleRealTime>PT{}S</SampleRealTime>{ENDLINE}",
                self.neutron_live_time
            )?;
            if self.neutron_live_time > 0.0 {
                write!(
                    ostr,
                    "      <SampleLiveTime>PT{}S</SampleLiveTime>{ENDLINE}",
                    self.neutron_live_time
                )?;
            }
            write!(
                ostr,
                "      <Counts>{}</Counts>{ENDLINE}",
                self.neutron_counts_sum
            )?;
            if self.dose_rate >= 0.0 && !has_gamma {
                write!(
                    ostr,
                    "      <DoseRate Units=\"mrem\">{}</DoseRate>{ENDLINE}",
                    0.1 * f64::from(self.dose_rate)
                )?;
            }
            write!(ostr, "    </CountDoseData>{ENDLINE}")?;
        }

        if self.dose_rate >= 0.0 && has_gamma {
            write!(
                ostr,
                "    <CountDoseData DetectorType=\"Gamma\">{ENDLINE}\
                 \x20     <DoseRate Units=\"mrem\">{}</DoseRate>{ENDLINE}\
                 \x20   </CountDoseData>{ENDLINE}",
                0.1 * f64::from(self.dose_rate)
            )?;
        }

        write!(
            ostr,
            "    <Spectrum Type=\"PHA\" Detector=\"{}\"",
            xml_escape(detname)
        )?;
        if self.sample_number > 0 {
            write!(ostr, " SampleNumber=\"{}\"", self.sample_number)?;
        }

        match self.quality_status {
            QualityStatus::Good => write!(ostr, " Quality=\"Good\"")?,
            QualityStatus::Suspect => write!(ostr, " Quality=\"Suspect\"")?,
            QualityStatus::Bad => write!(ostr, " Quality=\"Bad\"")?,
            QualityStatus::Missing => {}
        }

        write!(ostr, ">{ENDLINE}")?;

        let mut remarks: Vec<String> = Vec::new();
        if !self.title.is_empty() {
            remarks.push(format!("Title: {}", self.title));
        }
        if self.pcf_tag != 0 {
            remarks.push(remark_value_for_pcf_tag(self.pcf_tag));
        }

        let mut wrote_survey = false;
        let mut wrote_name = false;
        let mut wrote_speed = false;

        for (i, remark) in self.remarks.iter().enumerate() {
            remarks.push(remark.clone());
            if i == 0 {
                wrote_survey = remark.contains("Survey");
                wrote_name = !self.detector_name.is_empty() && remark.contains(&self.detector_name);
                wrote_speed = remark.contains("Speed");
            }
        }

        let has_speed = self
            .location
            .as_ref()
            .is_some_and(|loc| !loc.speed.is_nan());
        if self.remarks.is_empty()
            && (self.sample_number >= 0 || !self.detector_name.is_empty() || has_speed)
        {
            let mut thisremark = String::new();
            if self.sample_number >= 0 && !wrote_survey {
                thisremark = format!("Survey {}", self.sample_number);
            }
            if !self.detector_name.is_empty() && !wrote_name {
                if !thisremark.is_empty() {
                    thisremark.push(' ');
                }
                thisremark.push_str(&self.detector_name);
            }
            if let Some(loc) = &self.location
                && !loc.speed.is_nan()
                && !wrote_speed
            {
                if !thisremark.is_empty() {
                    thisremark.push(' ');
                }
                thisremark.push_str(&format!("Speed {:.6} m/s", loc.speed));
            }
            trim(&mut thisremark);
            if !thisremark.is_empty() {
                remarks.push(thisremark);
            }
        }

        if !remarks.is_empty() {
            write!(ostr, "      <Remark>")?;
            for (i, rem) in remarks.iter().enumerate() {
                if i > 0 {
                    write!(ostr, "{ENDLINE}")?;
                }
                write!(ostr, "{}", xml_escape(rem))?;
            }
            write!(ostr, "</Remark>")?;
        }

        write!(
            ostr,
            "      <RealTime>PT{}S</RealTime>{ENDLINE}",
            self.real_time
        )?;
        write!(
            ostr,
            "      <LiveTime>PT{}S</LiveTime>{ENDLINE}",
            self.live_time
        )?;

        match self.source_type {
            SourceType::IntrinsicActivity => {
                write!(ostr, "      <SourceType>Other</SourceType>{ENDLINE}")?;
            }
            SourceType::Calibration => {
                write!(ostr, "      <SourceType>Calibration</SourceType>{ENDLINE}")?;
            }
            SourceType::Background => {
                write!(ostr, "      <SourceType>Background</SourceType>{ENDLINE}")?;
            }
            SourceType::Foreground => {
                write!(ostr, "      <SourceType>Item</SourceType>{ENDLINE}")?;
            }
            SourceType::Unknown => {}
        }

        if !self.detector_description.is_empty() {
            write!(
                ostr,
                "      <DetectorType>{}</DetectorType>{ENDLINE}",
                xml_escape(&self.detector_description)
            )?;
        }

        let model_str = match self.energy_calibration.cal_type() {
            EnergyCalType::Polynomial | EnergyCalType::UnspecifiedUsingDefaultPolynomial => {
                "Polynomial"
            }
            EnergyCalType::FullRangeFraction => "FullRangeFraction",
            EnergyCalType::LowerChannelEdge => "LowerChannelEdge",
            EnergyCalType::InvalidEquationType => "Unknown",
        };
        write!(
            ostr,
            "      <Calibration Type=\"Energy\" EnergyUnits=\"keV\">{ENDLINE}\
             \x20       <Equation Model=\"{model_str}\">{ENDLINE}\
             \x20         <Coefficients>"
        )?;
        for (i, &c) in self.energy_calibration.coefficients().iter().enumerate() {
            if i > 0 {
                write!(ostr, " ")?;
            }
            write!(ostr, "{c}")?;
        }
        write!(
            ostr,
            "</Coefficients>{ENDLINE}\
             \x20       </Equation>{ENDLINE}\
             \x20     </Calibration>{ENDLINE}"
        )?;

        write!(ostr, "      <ChannelData Compression=\"CountedZeroes\">")?;

        let raw_counts = self
            .gamma_counts
            .as_deref()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let compressed_counts = compress_to_counted_zeros(raw_counts);

        for (i, &val) in compressed_counts.iter().enumerate() {
            if i.is_multiple_of(12) {
                write!(ostr, "{ENDLINE}")?;
            } else {
                write!(ostr, " ")?;
            }
            if val == 0.0 {
                write!(ostr, "0")?;
            } else {
                write!(ostr, "{val}")?;
            }
        }

        write!(
            ostr,
            "      </ChannelData>{ENDLINE}    </Spectrum>{ENDLINE}"
        )?;

        Ok(())
    }
}

impl SpecFile {
    /// Writes this spectrum file in ANSI N42.42-2006 XML format.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::write_2006_N42
    pub fn write_2006_n42<W: Write>(&self, ostr: &mut W) -> bool {
        self.write_2006_n42_inner(ostr).is_ok()
    }

    fn write_2006_n42_inner<W: Write>(&self, ostr: &mut W) -> std::io::Result<()> {
        write!(
            ostr,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>{ENDLINE}\
             <N42InstrumentData xmlns=\"http://physics.nist.gov/Divisions/Div846/Gp4/ANSIN4242/2005/ANSIN4242\"{ENDLINE}\
             xmlns:n42ns=\"http://physics.nist.gov/Divisions/Div846/Gp4/ANSIN4242/2005/ANSIN4242\"{ENDLINE}\
             xmlns:dndons=\"http://www.DNDO.gov/N42Schema/2006/DNDOSchema\"{ENDLINE}\
             xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"{ENDLINE}\
             xmlns:Cambio=\"Cambio\"{ENDLINE}\
             xmlns:DHS=\"DHS\"{ENDLINE}\
             xsi:schemaLocation=\"http://physics.nist.gov/Divisions/Div846/Gp4/ANSIN4242/2005/ANSIN4242{ENDLINE}\
             http://physics.nist.gov/Divisions/Div846/Gp4/ANSIN4242/2005/ANSIN4242.xsd\">{ENDLINE}"
        )?;

        write!(
            ostr,
            "<Measurement UUID=\"{}\">{ENDLINE}",
            xml_escape(&self.uuid)
        )?;
        write!(ostr, "  <InstrumentInformation>{ENDLINE}")?;

        if !self.instrument_type.is_empty() {
            match self.instrument_type.as_str() {
                "PortalMonitor"
                | "SpecPortal"
                | "RadionuclideIdentifier"
                | "PersonalRadiationDetector"
                | "SurveyMeter"
                | "Spectrometer"
                | "Other" => {
                    write!(
                        ostr,
                        "    <InstrumentType>{}</InstrumentType>{ENDLINE}",
                        xml_escape(&self.instrument_type)
                    )?;
                }
                "Portal Monitor" => {
                    write!(
                        ostr,
                        "    <InstrumentType>PortalMonitor</InstrumentType>{ENDLINE}"
                    )?;
                }
                "Radionuclide Identifier" => {
                    write!(
                        ostr,
                        "    <InstrumentType>RadionuclideIdentifier</InstrumentType>{ENDLINE}"
                    )?;
                }
                "Spectroscopic Portal Monitor" => {
                    write!(
                        ostr,
                        "    <InstrumentType>SpecPortal</InstrumentType>{ENDLINE}"
                    )?;
                }
                "Personal Radiation Detector" | "Spectroscopic Personal Radiation Detector" => {
                    write!(
                        ostr,
                        "    <InstrumentType>PersonalRadiationDetector</InstrumentType>{ENDLINE}"
                    )?;
                }
                "Transportable System" => {
                    write!(ostr, "    <InstrumentType>Other</InstrumentType>{ENDLINE}")?;
                }
                "Gamma Handheld" => {
                    write!(
                        ostr,
                        "    <InstrumentType>Spectrometer</InstrumentType>{ENDLINE}"
                    )?;
                }
                _ => {
                    write!(
                        ostr,
                        "<!-- <InstrumentType>{}</InstrumentType> -->{ENDLINE}",
                        xml_escape(&self.instrument_type)
                    )?;
                }
            }
        }

        if !self.manufacturer.is_empty() {
            write!(
                ostr,
                "    <Manufacturer>{}</Manufacturer>{ENDLINE}",
                xml_escape(&self.manufacturer)
            )?;
        }
        if !self.instrument_model.is_empty() {
            write!(
                ostr,
                "    <InstrumentModel>{}</InstrumentModel>{ENDLINE}",
                xml_escape(&self.instrument_model)
            )?;
        }
        if !self.instrument_id.is_empty() {
            write!(
                ostr,
                "    <InstrumentID>{}</InstrumentID>{ENDLINE}",
                xml_escape(&self.instrument_id)
            )?;
        }

        for detname in &self.detector_names {
            let dn = if detname.is_empty() {
                S_UNNAMED_DET_PLACEHOLDER
            } else {
                detname.as_str()
            };
            write!(
                ostr,
                "    <dndons:DetectorStatus Detector=\"{}\" Operational=\"true\"/>{ENDLINE}",
                xml_escape(dn)
            )?;
        }

        let mut unwritten_dets: Vec<String> = self.detector_names.clone();
        for meas in &self.measurements {
            if unwritten_dets.is_empty() {
                break;
            }
            let Some(pos) = unwritten_dets.iter().position(|n| n == &meas.detector_name) else {
                continue;
            };
            unwritten_dets.remove(pos);

            if meas.num_gamma_channels() == 0 {
                continue;
            }
            let name = if meas.detector_name.is_empty() {
                S_UNNAMED_DET_PLACEHOLDER
            } else {
                meas.detector_name.as_str()
            };

            let dev_pairs = meas.energy_calibration.deviation_pairs();
            if !dev_pairs.is_empty() {
                write!(
                    ostr,
                    "    <dndons:NonlinearityCorrection Detector=\"{}\">{ENDLINE}",
                    xml_escape(name)
                )?;
                for &(energy, offset) in dev_pairs {
                    write!(
                        ostr,
                        "      <dndons:Deviation>{energy} {offset}</dndons:Deviation>{ENDLINE}"
                    )?;
                }
                write!(ostr, "    </dndons:NonlinearityCorrection>{ENDLINE}")?;
            }
        }

        if !self.measurement_location_name.is_empty() || !self.measurement_operator.is_empty() {
            write!(ostr, "    <MeasuredItemInformation>{ENDLINE}")?;
            if !self.measurement_location_name.is_empty() {
                write!(
                    ostr,
                    "      <MeasurementLocationName>{}</MeasurementLocationName>{ENDLINE}",
                    xml_escape(&self.measurement_location_name)
                )?;
            }
            if !self.measurement_operator.is_empty() {
                write!(
                    ostr,
                    "      <MeasurementOperator>{}</MeasurementOperator>{ENDLINE}",
                    xml_escape(&self.measurement_operator)
                )?;
            }
            write!(ostr, "    </MeasuredItemInformation>{ENDLINE}")?;
        }

        write!(ostr, "  </InstrumentInformation>{ENDLINE}")?;

        if !self.inspection.is_empty() {
            write!(
                ostr,
                "  <dndons:Inspection>{}</dndons:Inspection>{ENDLINE}",
                xml_escape(&self.inspection)
            )?;
        }

        for &samplenum in &self.sample_numbers {
            let meass = self.sample_measurements(samplenum);
            if meass.is_empty() {
                continue;
            }

            let mut starttime = meass[0].start_time();
            let mut rtime = meass[0].real_time;
            let mut speed = meass[0].location.as_ref().map_or(f32::NAN, |loc| loc.speed);
            let mut occstatus = meass[0].occupied;

            for m in meass.iter().skip(1) {
                let tst = m.start_time();
                if !is_special(tst) && !(starttime < tst) {
                    starttime = tst;
                }
                rtime = rtime.max(m.real_time);
                if let Some(loc) = &m.location {
                    if speed.is_nan() {
                        speed = loc.speed;
                    } else if !loc.speed.is_nan() {
                        speed = speed.max(loc.speed);
                    }
                }
                if occstatus == OccupancyStatus::Unknown {
                    occstatus = m.occupied;
                } else if m.occupied != OccupancyStatus::Unknown {
                    occstatus = occstatus.max(m.occupied);
                }
            }

            write!(ostr, "  <DetectorData>{ENDLINE}")?;
            if !is_special(starttime) {
                write!(
                    ostr,
                    "    <StartTime>{}Z</StartTime>{ENDLINE}",
                    to_extended_iso_string(starttime)
                )?;
            }
            if rtime > 0.0 {
                write!(
                    ostr,
                    "    <SampleRealTime>PT{rtime}S</SampleRealTime>{ENDLINE}"
                )?;
            }
            if occstatus != OccupancyStatus::Unknown {
                let val = if occstatus == OccupancyStatus::NotOccupied {
                    "0"
                } else {
                    "1"
                };
                write!(ostr, "    <Occupied>{val}</Occupied>{ENDLINE}")?;
            }
            if !speed.is_nan() {
                write!(ostr, "    <Speed Units=\"m/s\">{speed}</Speed>{ENDLINE}")?;
            }

            let mut detsysname = self.measurement_location_name.clone();
            if self.lane_number >= 0 {
                detsysname.push_str(&format!("Lane{}", self.lane_number));
            }
            if !self.inspection.is_empty() {
                detsysname.push_str(&self.inspection);
            }
            if detsysname.is_empty() {
                detsysname = "detector".to_owned();
            }

            write!(
                ostr,
                "    <DetectorMeasurement Detector=\"{}\" DetectorType=\"Other\">{ENDLINE}\
                 \x20     <SpectrumMeasurement>{ENDLINE}\
                 \x20       <SpectrumAvailable>1</SpectrumAvailable>{ENDLINE}",
                xml_escape(&detsysname)
            )?;

            for meas in &meass {
                meas.write_2006_n42_xml_inner(ostr)?;
            }

            write!(
                ostr,
                "      </SpectrumMeasurement>{ENDLINE}\
                 \x20   </DetectorMeasurement>{ENDLINE}\
                 \x20 </DetectorData>{ENDLINE}"
            )?;
        }

        write!(ostr, "</Measurement>{ENDLINE}")?;
        write!(ostr, "</N42InstrumentData>{ENDLINE}")?;

        Ok(())
    }
}
