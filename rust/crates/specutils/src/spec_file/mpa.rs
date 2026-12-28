// Ported from: src/SpecFile_mpa.cpp

//! FAST ComTec MPANT ASCII (`.mpa`) spectrum file parser.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, TimePoint, is_special, time_from_string};
use crate::energy_calibration::{EnergyCalibration, SM_MAX_CHANNELS};
use crate::parse_utils::SafeLineReader;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    iequals_ascii, istarts_with, parse_double, parse_float, parse_int, to_lower_ascii_copy, trim,
    trim_copy,
};

const SM_MPA_MAX_SECTIONS: i32 = 64;
const SM_MPA_MAX_TOT_CHANNELS: usize = 4 * 131_072;
const SM_MPA_MAX_LINE_LEN: usize = 64 * 1024;
const SM_MPA_MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;
const SM_MPA_MIN_FILE_SIZE: u64 = 32;

/// Metadata parsed from a single `[ADCn]` section.
struct MpaAdcInfo {
    active: bool,
    caluse: bool,
    range: i32,
    realtime: f32,
    livetime: f32,
    totalsum: f64,
    caloff: f32,
    calfact: f32,
    calfact2: f32,
    calfact3: f32,
    calunit: String,
    cmline0: String,
    cmline1: String,
    start_time: TimePoint,
}

impl Default for MpaAdcInfo {
    fn default() -> Self {
        Self {
            active: false,
            caluse: false,
            range: 0,
            realtime: 0.0,
            livetime: 0.0,
            totalsum: -1.0,
            caloff: 0.0,
            calfact: 0.0,
            calfact2: 0.0,
            calfact3: 0.0,
            calunit: String::new(),
            cmline0: String::new(),
            cmline1: String::new(),
            start_time: TimePoint::ZERO,
        }
    }
}

/// A single `[DATA<index>,<N> ]` channel-count block.
struct MpaDataBlock {
    index: i32,
    counts: Vec<f32>,
    sum: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MpaSection {
    Global,
    Adc,
    Ignore,
    None,
}

impl SpecFile {
    /// Loads a FAST ComTec MPANT `.mpa` file from disk.
    // Ported from: src/SpecFile_mpa.cpp:SpecFile::load_mpa_file
    pub fn load_mpa_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(mut input) = File::open(filename) else {
            return false;
        };

        let success = self.load_from_mpa(&mut input);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads a FAST ComTec MPANT `.mpa` spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_mpa.cpp:SpecFile::load_from_mpa
    pub fn load_from_mpa<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        if self.load_from_mpa_inner(input, orig_pos).is_ok() {
            true
        } else {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            false
        }
    }

    fn load_from_mpa_inner<R: Read + Seek>(
        &mut self,
        input: &mut R,
        orig_pos: u64,
    ) -> std::result::Result<(), ()> {
        let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
        input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;

        if eof_pos < orig_pos {
            return Err(());
        }
        let filesize = eof_pos - orig_pos;
        if !(SM_MPA_MIN_FILE_SIZE..=SM_MPA_MAX_FILE_SIZE).contains(&filesize) {
            return Err(());
        }

        let mut reader = SafeLineReader::new(BufReader::new(input));
        let mut first_bytes = Vec::new();
        if !reader
            .next_line(&mut first_bytes, SM_MPA_MAX_LINE_LEN)
            .map_err(|_| ())?
        {
            return Err(());
        }

        // Strip optional leading UTF-8 BOM.
        let first_slice = if first_bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &first_bytes[3..]
        } else {
            first_bytes.as_slice()
        };
        let mut line = String::from_utf8_lossy(first_slice).into_owned();
        trim(&mut line);

        // First line must be "[MCAxx] ..." with a short (<32 char) hardware id.
        let rbrace = line.find(']').ok_or(())?;
        if line.len() < 5 || !line.starts_with('[') || rbrace > 40 {
            return Err(());
        }

        let model = line[1..rbrace].to_owned();
        if model.len() >= 32 || !istarts_with(&model, "MCA") {
            return Err(());
        }

        let hardware_firmware = trim_copy(&line[rbrace + 1..]);

        let mut adcs: BTreeMap<i32, MpaAdcInfo> = BTreeMap::new();
        let mut datablocks: Vec<MpaDataBlock> = Vec::new();
        let mut found_adc = false;
        let mut enb_ch: i32 = 0;
        let mut total_channels: usize = 0;

        let mut cursection = MpaSection::Global;
        let mut cur_adc: i32 = -1;

        while reader
            .next_line_str(&mut line, SM_MPA_MAX_LINE_LEN)
            .map_err(|_| ())?
        {
            trim(&mut line);
            if line.is_empty() {
                continue;
            }

            if line.starts_with('[') {
                let rb = line.find(']').ok_or(())?;
                let token = &line[1..rb];

                if istarts_with(token, "DATA") {
                    let comma = token.find(',').ok_or(())?;
                    let idxstr = trim_copy(&token[4..comma]);
                    let nstr = trim_copy(&token[comma + 1..]);
                    let idx = parse_int(&idxstr).ok_or(())?;
                    let nchannel = parse_int(&nstr).ok_or(())?;

                    if !(0..SM_MPA_MAX_SECTIONS).contains(&idx)
                        || nchannel < 1
                        || (nchannel as usize) > SM_MAX_CHANNELS
                    {
                        return Err(());
                    }

                    let nchannel_usize = nchannel as usize;
                    if datablocks.len() >= SM_MPA_MAX_SECTIONS as usize {
                        return Err(());
                    }
                    if total_channels + nchannel_usize > SM_MPA_MAX_TOT_CHANNELS {
                        return Err(());
                    }

                    let mut counts = Vec::with_capacity(nchannel_usize);
                    let mut sum = 0.0_f64;
                    let mut dline = String::new();

                    for _ in 0..nchannel_usize {
                        if !reader
                            .next_line_str(&mut dline, SM_MPA_MAX_LINE_LEN)
                            .map_err(|_| ())?
                        {
                            return Err(());
                        }
                        trim(&mut dline);
                        if dline.is_empty() || dline.starts_with('[') {
                            return Err(());
                        }

                        let val = parse_float(&dline).ok_or(())?;
                        if val.is_nan() || val.is_infinite() || val < 0.0 {
                            return Err(());
                        }

                        counts.push(val);
                        sum += f64::from(val);
                    }

                    total_channels += nchannel_usize;
                    datablocks.push(MpaDataBlock {
                        index: idx,
                        counts,
                        sum,
                    });
                    cursection = MpaSection::None;
                    cur_adc = -1;
                    continue;
                }

                if istarts_with(token, "MCA") {
                    cursection = MpaSection::Global;
                    cur_adc = -1;
                } else if istarts_with(token, "ADC") {
                    let numstr = trim_copy(&token[3..]);
                    if let Some(adcnum) = parse_int(&numstr)
                        && (1..=SM_MPA_MAX_SECTIONS).contains(&adcnum)
                    {
                        found_adc = true;
                        adcs.entry(adcnum).or_default();
                        cursection = MpaSection::Adc;
                        cur_adc = adcnum;
                    } else {
                        cursection = MpaSection::Ignore;
                        cur_adc = -1;
                    }
                } else {
                    cursection = MpaSection::Ignore;
                    cur_adc = -1;
                }

                continue;
            }

            let Some(eq) = line.find('=') else {
                continue;
            };
            let key = to_lower_ascii_copy(&trim_copy(&line[..eq]));
            let value = trim_copy(&line[eq + 1..]);

            if cursection == MpaSection::Global {
                if key == "enb_ch" {
                    enb_ch = parse_int(&value).unwrap_or(0);
                }
            } else if cursection == MpaSection::Adc && cur_adc >= 1 {
                let adc = adcs.entry(cur_adc).or_default();
                match key.as_str() {
                    "active" => {
                        adc.active = parse_int(&value).is_some_and(|v| v != 0);
                    }
                    "caluse" => {
                        adc.caluse = parse_int(&value).is_some_and(|v| v != 0);
                    }
                    "range" => {
                        adc.range = parse_int(&value).unwrap_or(0);
                    }
                    "realtime" => {
                        adc.realtime = parse_float(&value).unwrap_or(0.0);
                    }
                    "livetime" => {
                        adc.livetime = parse_float(&value).unwrap_or(0.0);
                    }
                    "totalsum" => {
                        if let Some(ts) = parse_double(&value) {
                            adc.totalsum = ts;
                        }
                    }
                    "caloff" => {
                        adc.caloff = parse_float(&value).unwrap_or(0.0);
                    }
                    "calfact" => {
                        adc.calfact = parse_float(&value).unwrap_or(0.0);
                    }
                    "calfact2" => {
                        adc.calfact2 = parse_float(&value).unwrap_or(0.0);
                    }
                    "calfact3" => {
                        adc.calfact3 = parse_float(&value).unwrap_or(0.0);
                    }
                    "calunit" => {
                        adc.calunit = value;
                    }
                    "cmline0" => {
                        adc.cmline0 = value;
                    }
                    "cmline1" => {
                        adc.cmline1 = value;
                    }
                    _ => {}
                }
            }
        }

        if !found_adc || datablocks.is_empty() {
            return Err(());
        }

        // Parse start time out of each ADC's cmline0 (the portion before " - ").
        for adc in adcs.values_mut() {
            if adc.cmline0.is_empty() {
                continue;
            }
            let mut startstr = match adc.cmline0.find(" - ") {
                Some(dash) => adc.cmline0[..dash].to_owned(),
                None => adc.cmline0.clone(),
            };
            trim(&mut startstr);

            let t = time_from_string(startstr, DateParseEndianType::MiddleEndianFirst);
            if !is_special(t) {
                adc.start_time = t;
            }
        }

        // Sort by DATA index for deterministic detector ordering.
        datablocks.sort_by_key(|db| db.index);

        for (sample_num, db) in (1_i32..).zip(datablocks.iter()) {
            let adc_num = db.index + 1;
            let nchan = db.counts.len();

            let mut meas = Measurement::new();
            meas.gamma_counts = Some(Arc::new(db.counts.clone()));
            meas.gamma_count_sum = db.sum;
            meas.sample_number = sample_num;
            meas.detector_name = format!("Adc{adc_num}");
            meas.detector_number = db.index;

            if let Some(adc) = adcs.get(&adc_num) {
                meas.real_time = adc.realtime;
                meas.live_time = adc.livetime;
                meas.start_time = adc.start_time;
                if !adc.cmline1.is_empty() {
                    meas.title = adc.cmline1.clone();
                }

                if adc.range > 0 && (adc.range as usize) != nchan {
                    meas.parse_warnings.push(format!(
                        "Declared channel count ({}) does not match number of data values ({nchan})",
                        adc.range
                    ));
                }

                if adc.totalsum >= 0.0 && (adc.totalsum.round() as i64) != (db.sum.round() as i64) {
                    meas.parse_warnings.push(format!(
                        "TOTALSUM ({}) does not match summed channel counts ({})",
                        adc.totalsum.round() as i64,
                        db.sum.round() as i64
                    ));
                }

                if !adc.active {
                    meas.parse_warnings
                        .push(format!("[ADC{adc_num}] was marked inactive"));
                }

                if adc.caluse {
                    if !adc.calunit.is_empty() && !iequals_ascii(&adc.calunit, "keV") {
                        meas.parse_warnings.push(format!(
                            "Energy calibration unit was '{}', not keV; calibration not applied",
                            adc.calunit
                        ));
                    } else {
                        let mut coeffs = vec![adc.caloff, adc.calfact, adc.calfact2, adc.calfact3];
                        while coeffs.last() == Some(&0.0) {
                            coeffs.pop();
                        }

                        if !coeffs.is_empty() {
                            let mut cal = EnergyCalibration::new();
                            match cal.set_polynomial(nchan, &coeffs, &[]) {
                                Ok(()) => meas.energy_calibration = Arc::new(cal),
                                Err(e) => meas
                                    .parse_warnings
                                    .push(format!("Energy calibration provided was invalid: {e}")),
                            }
                        }
                    }
                } else if adc.caloff != 0.0
                    || adc.calfact != 0.0
                    || adc.calfact2 != 0.0
                    || adc.calfact3 != 0.0
                {
                    meas.parse_warnings.push(
                        "Energy calibration present in file was not applied because caluse=0; spectrum left in channel space."
                            .to_owned(),
                    );
                }
            } else {
                meas.parse_warnings.push(format!(
                    "No [ADC{adc_num}] section found for data block {}",
                    db.index
                ));
            }

            self.measurements.push(Arc::new(meas));
        }

        if enb_ch > 0 {
            let nbits = (enb_ch as u32).count_ones() as usize;
            if nbits != datablocks.len() {
                self.remarks.push(
                    "MPANT enb_ch bitmask is inconsistent with the number of data blocks"
                        .to_owned(),
                );
            }
        }

        self.manufacturer = "FAST ComTec".to_owned();
        self.instrument_model = model;
        if !hardware_firmware.is_empty() {
            self.remarks
                .push(format!("MPANT hardware/firmware: {hardware_firmware}"));
        }

        if self.measurements.is_empty() {
            return Err(());
        }

        self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
            .map_err(|_| ())?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mpa_parse_two_adcs_and_warnings() {
        let content = concat!(
            "\u{FEFF}[MCA4A] 1504 FW 4.12\r\n",
            "enb_ch=3\r\n",
            "[ADC1]\r\n",
            "active=1\r\n",
            "realtime=100.5\r\n",
            "livetime=99.25\r\n",
            "TOTALSUM=136\r\n",
            "range=16\r\n",
            "caloff=0.5\r\n",
            "calfact=0.4\r\n",
            "calfact2=0\r\n",
            "calfact3=0\r\n",
            "calunit=keV\r\n",
            "caluse=1\r\n",
            "cmline0=05/14/2026 09:16:39.821 - 23:20:14.434\r\n",
            "cmline1=Det1 Label\r\n",
            "[ADC2]\r\n",
            "active=0\r\n",
            "realtime=50.0\r\n",
            "livetime=49.0\r\n",
            "TOTALSUM=999\r\n",
            "range=16\r\n",
            "caloff=1.0\r\n",
            "calfact=0.5\r\n",
            "calunit=keV\r\n",
            "caluse=0\r\n",
            "[MCS1]\r\n",
            "calunit=usec\r\n",
            "[DATA1,16 ]\r\n",
            "2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n2\r\n",
            "[DATA0,16 ]\r\n",
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10\r\n11\r\n12\r\n13\r\n14\r\n15\r\n16\r\n",
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_mpa(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.manufacturer(), "FAST ComTec");
        assert_eq!(sf.instrument_model(), "MCA4A");
        assert!(
            sf.remarks()
                .iter()
                .any(|r| r == "MPANT hardware/firmware: 1504 FW 4.12")
        );
        assert_eq!(sf.num_measurements(), 2);

        let Ok(m0) = sf.measurement_at_index(0) else {
            return;
        };
        assert_eq!(m0.detector_name(), "Adc1");
        assert_eq!(m0.sample_number(), 1);
        assert_eq!(m0.title(), "Det1 Label");
        assert!((m0.real_time() - 100.5).abs() < 1e-4);
        assert!((m0.live_time() - 99.25).abs() < 1e-4);
        assert!((m0.gamma_count_sum() - 136.0).abs() < 1e-6);
        assert!(!is_special(m0.start_time()));
        assert_eq!(m0.calibration_coeffs(), &[0.5_f32, 0.4_f32]);
        assert!(m0.parse_warnings().is_empty());

        let Ok(m1) = sf.measurement_at_index(1) else {
            return;
        };
        assert_eq!(m1.detector_name(), "Adc2");
        assert_eq!(m1.sample_number(), 2);
        assert!((m1.gamma_count_sum() - 32.0).abs() < 1e-6);
        assert!(m1.parse_warnings().iter().any(|w| w.contains("TOTALSUM")));
        assert!(m1.parse_warnings().iter().any(|w| w.contains("inactive")));
        assert!(m1.parse_warnings().iter().any(|w| w.contains("caluse=0")));
    }

    #[test]
    fn mpa_non_kev_unit_missing_adc_and_enb_ch_mismatch() {
        let content = concat!(
            "[MCA4A] 1504\n",
            "enb_ch=7\n",
            "[ADC1]\n",
            "active=1\n",
            "caluse=1\n",
            "calunit=MeV\n",
            "caloff=0\n",
            "calfact=0.5\n",
            "[DATA0,16 ]\n",
            "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15\n16\n",
            "[DATA1,16 ]\n",
            "5\n6\n7\n8\n5\n6\n7\n8\n5\n6\n7\n8\n5\n6\n7\n8\n",
        );

        let mut sf = SpecFile::new();
        assert!(sf.load_from_mpa(&mut Cursor::new(content.as_bytes())));
        assert_eq!(sf.num_measurements(), 2);
        assert!(sf.remarks().iter().any(|r| r.contains("enb_ch")));
        if let Ok(m0) = sf.measurement_at_index(0) {
            assert!(m0.parse_warnings().iter().any(|w| w.contains("not keV")));
        }
        if let Ok(m1) = sf.measurement_at_index(1) {
            assert!(
                m1.parse_warnings()
                    .iter()
                    .any(|w| w.contains("No [ADC2] section"))
            );
        }
    }

    #[test]
    fn mpa_failure_resets_and_rewinds() {
        let bad = b"xxx[MCA4A] 1504\n[ADC1]\nactive=1\n[DATA0,4 ]\n1\n2\n";
        let mut cursor = Cursor::new(&bad[..]);
        assert!(cursor.seek(SeekFrom::Start(3)).is_ok());

        let mut sf = SpecFile::new();
        sf.set_manufacturer("Previous");
        assert!(!sf.load_from_mpa(&mut cursor));
        assert!(sf.manufacturer().is_empty());
        assert_eq!(sf.num_measurements(), 0);
        assert_eq!(cursor.position(), 3);
    }
}
