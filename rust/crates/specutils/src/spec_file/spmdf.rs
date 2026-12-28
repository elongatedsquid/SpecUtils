// Ported from: src/SpecFile_spmdf.cpp

//! Spectroscopic Portal Monitor Daily File (SPMDF) parser.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::{DateParseEndianType, TimePoint, time_from_string};
use crate::energy_calibration::EnergyCalibration;
use crate::location::{LocationState, StateType};
use crate::parse_utils::SafeLineReader;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;
use crate::string_algo::{
    iequals_ascii, parse_float, parse_int, split, split_to_floats, starts_with, trim,
};

#[inline]
fn f32_key_bits(v: f32) -> u32 {
    if v == 0.0 {
        0.0_f32.to_bits()
    } else {
        v.to_bits()
    }
}

type DevPairsMap = BTreeMap<String, Vec<(f32, f32)>>;
type EnergyCalKey = (usize, Vec<u32>, Vec<(u32, u32)>);

fn make_energy_cal_key(nchannel: usize, coeffs: &[f32], devpairs: &[(f32, f32)]) -> EnergyCalKey {
    (
        nchannel,
        coeffs.iter().map(|&c| f32_key_bits(c)).collect(),
        devpairs
            .iter()
            .map(|&(e, o)| (f32_key_bits(e), f32_key_bits(o)))
            .collect(),
    )
}

#[derive(Debug, Clone)]
struct S1Param {
    name: String,
    value: String,
    attname: String,
    attval: String,
}

#[derive(Debug, Clone)]
struct DailyFileS1Info {
    det_type_str: String,
    app_type_str: String,
    nchannels: i32,
    calibcoefs: Vec<f32>,
    is_default_coefs: bool,
    algorithm_version: String,
    parameters: Vec<S1Param>,
}

#[derive(Debug, Clone)]
struct DailyFileEndRecord {
    alarm_color: String,
    occupancy_number: i32,
    last_start_time: TimePoint,
    icd1_file_name: String,
    entry_speed: f32,
    exit_speed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnalyzedBgType {
    Gamma,
    Neutrons,
}

#[derive(Debug, Clone)]
struct DailyFileAnalyzedBackground {
    bg_type: AnalyzedBgType,
    real_time: f32,
    spectrum: Arc<Vec<f32>>,
}

#[derive(Debug, Clone)]
struct DailyFileNeutronSignal {
    num_time_slices_aggregated: i32,
    time_chunk_number: i32,
    counts: Vec<f32>,
}

#[derive(Debug, Clone)]
struct DailyFileGammaSignal {
    detector_name: String,
    time_chunk_number: i32,
    spectrum: Arc<Vec<f32>>,
}

#[derive(Debug, Clone)]
struct DailyFileGammaBackground {
    detector_name: String,
    spectrum: Arc<Vec<f32>>,
}

#[derive(Debug, Clone)]
struct DailyFileNeutronBackground {
    real_time: f32,
    counts: Vec<f32>,
}

fn parse_s1_info(line: &str) -> Option<DailyFileS1Info> {
    let s1fields = split(line, ",");
    if s1fields.len() < 5 {
        return None;
    }

    let det_type_str = s1fields[1].clone();
    let app_type_str = s1fields[2].clone();
    let mut nchannels = parse_int(&s1fields[3]).unwrap_or(0);
    let algorithm_version = s1fields[4].clone();

    if !(1..=131_072).contains(&nchannels) {
        nchannels = 512;
    }

    let mut parameters = Vec::new();
    let mut i = 5usize;
    while i + 1 < s1fields.len() {
        let mut name = s1fields[i].clone();
        let value = s1fields[i + 1].clone();
        let mut attname = String::new();
        let mut attval = String::new();

        if let Some(spacepos) = name.find(' ')
            && let Some(rel_eq) = name[spacepos..].find('=')
        {
            let equalpos = spacepos + rel_eq;
            attval = name[equalpos + 1..].to_owned();
            attname = name[spacepos + 1..equalpos].to_owned();
            name.truncate(spacepos);
        }

        parameters.push(S1Param {
            name,
            value,
            attname,
            attval,
        });
        i += 2;
    }

    // Default energy calibration parameters so deviation pair information can be preserved.
    let calibcoefs = vec![0.0_f32, 3225.0_f32 / ((nchannels - 1).max(1) as f32)];

    Some(DailyFileS1Info {
        det_type_str,
        app_type_str,
        nchannels,
        calibcoefs,
        is_default_coefs: true,
        algorithm_version,
        parameters,
    })
}

fn parse_s2_info(line: &str) -> DevPairsMap {
    let mut answer: DevPairsMap = BTreeMap::new();
    let s2fields = split(line, ",");
    let mut detname = String::new();

    let mut i = 1usize;
    while i + 1 < s2fields.len() {
        let field = &s2fields[i];
        let nextfield = &s2fields[i + 1];

        if field.is_empty() || nextfield.is_empty() {
            i += 2;
            continue;
        }

        if field.as_bytes()[0].is_ascii_digit() {
            let energy = parse_float(field).unwrap_or(0.0);
            let offset = parse_float(nextfield).unwrap_or(0.0);
            answer
                .entry(detname.clone())
                .or_default()
                .push((energy, offset));
            i += 2;
        } else {
            detname = field.clone();
            i += 1;
        }
    }

    answer
}

fn parse_end_record(line: &str) -> Option<DailyFileEndRecord> {
    let fields = split(line, ",");
    if fields.len() < 5 {
        return None;
    }

    let alarm_color = fields[1].clone();
    let occupancy_number = parse_int(&fields[2])?;
    if !(0..=1_000_000).contains(&occupancy_number) {
        return None;
    }

    let last_start_time =
        time_from_string(fields[3].clone(), DateParseEndianType::MiddleEndianFirst);
    let icd1_file_name = fields[4].clone();

    let mut entry_speed = f32::NAN;
    let mut exit_speed = f32::NAN;
    if fields.len() > 5
        && let Some(v) = parse_float(&fields[5])
    {
        entry_speed = v;
    }
    if fields.len() > 6 {
        if let Some(v) = parse_float(&fields[6]) {
            exit_speed = v;
        }
    } else {
        exit_speed = entry_speed;
    }

    Some(DailyFileEndRecord {
        alarm_color,
        occupancy_number,
        last_start_time,
        icd1_file_name,
        entry_speed,
        exit_speed,
    })
}

fn parse_analyzed_background(line: &str) -> Option<DailyFileAnalyzedBackground> {
    let pos1 = line.find(',')?;
    let pos2 = pos1 + 1 + line[pos1 + 1..].find(',')?;

    let type_str = &line[pos1 + 1..pos2];
    let bg_type = if iequals_ascii(type_str, "Gamma") {
        AnalyzedBgType::Gamma
    } else if iequals_ascii(type_str, "Neutron") {
        AnalyzedBgType::Neutrons
    } else {
        return None;
    };

    let real_time = parse_float(&line[pos2 + 1..]).unwrap_or(0.0);
    let pos3 = pos2 + 1 + line[pos2 + 1..].find(',')?;

    let spectrum = if bg_type == AnalyzedBgType::Neutrons {
        let nneut = parse_float(&line[pos3 + 1..]).unwrap_or(0.0);
        vec![nneut]
    } else {
        if line.len() < pos3 + 3 {
            return None;
        }
        let mut spec = Vec::new();
        if !split_to_floats(&line[pos3 + 1..], &mut spec) {
            return None;
        }
        spec
    };

    Some(DailyFileAnalyzedBackground {
        bg_type,
        real_time,
        spectrum: Arc::new(spectrum),
    })
}

fn parse_neutron_signal(line: &str) -> Option<DailyFileNeutronSignal> {
    let pos = line.find(',')?;
    let mut vals = Vec::new();
    if !split_to_floats(&line[pos + 1..], &mut vals)
        || vals.len() < 2
        || !vals[0].is_finite()
        || !vals[1].is_finite()
    {
        return None;
    }

    if !(0.0_f32..=1.0e6_f32).contains(&vals[0]) || !(-999.0_f32..=999.0_f32).contains(&vals[1]) {
        return None;
    }

    Some(DailyFileNeutronSignal {
        num_time_slices_aggregated: vals[0] as i32,
        time_chunk_number: vals[1] as i32,
        counts: vals[2..].to_vec(),
    })
}

fn parse_gamma_signal(line: &str) -> Option<DailyFileGammaSignal> {
    let pos1 = line.find(',')?;
    let pos2 = pos1 + 1 + line[pos1 + 1..].find(',')?;
    let detector_name = line[pos1 + 1..pos2].to_owned();

    let pos3 = pos2 + 1 + line[pos2 + 1..].find(',')?;
    let time_chunk_number = parse_int(&line[pos2 + 1..])?;
    if !(-999..=999).contains(&time_chunk_number) {
        return None;
    }

    let mut spectrum = Vec::new();
    if !split_to_floats(&line[pos3 + 1..], &mut spectrum) || spectrum.len() < 2 {
        return None;
    }

    Some(DailyFileGammaSignal {
        detector_name,
        time_chunk_number,
        spectrum: Arc::new(spectrum),
    })
}

fn parse_gamma_background(line: &str) -> Option<DailyFileGammaBackground> {
    let pos1 = line.find(',')?;
    let pos2 = pos1 + 1 + line[pos1 + 1..].find(',')?;
    let detector_name = line[pos1 + 1..pos2].to_owned();

    let mut spectrum = Vec::new();
    if !split_to_floats(&line[pos2 + 1..], &mut spectrum) || spectrum.len() < 2 {
        return None;
    }

    Some(DailyFileGammaBackground {
        detector_name,
        spectrum: Arc::new(spectrum),
    })
}

fn parse_neutron_background(line: &str) -> Option<DailyFileNeutronBackground> {
    let pos1 = line.find(',')?;
    let pos2 = pos1 + 1 + line[pos1 + 1..].find(',')?;
    let real_time = parse_float(&line[pos1 + 1..]).unwrap_or(0.0);

    let mut counts = Vec::new();
    if !split_to_floats(&line[pos2 + 1..], &mut counts) || counts.len() < 2 {
        return None;
    }

    Some(DailyFileNeutronBackground { real_time, counts })
}

fn assign_cached_energy_cal(
    previous_cals: &mut BTreeMap<EnergyCalKey, Arc<EnergyCalibration>>,
    sinfo: &DailyFileS1Info,
    devpairs: Option<&DevPairsMap>,
    nchannel: usize,
    use_default_and_devpairs: bool,
    meas: &mut Measurement,
) {
    if sinfo.calibcoefs.is_empty() || nchannel <= 1 {
        return;
    }

    let thesedevpairs = devpairs
        .and_then(|m| m.get(&meas.detector_name))
        .cloned()
        .unwrap_or_default();

    let key = make_energy_cal_key(nchannel, &sinfo.calibcoefs, &thesedevpairs);
    if let Some(existing) = previous_cals.get(&key) {
        meas.energy_calibration = Arc::clone(existing);
        return;
    }

    let mut newcal = EnergyCalibration::new();
    let res = if use_default_and_devpairs {
        if sinfo.is_default_coefs {
            newcal.set_default_polynomial(nchannel, &sinfo.calibcoefs, &thesedevpairs)
        } else {
            newcal.set_polynomial(nchannel, &sinfo.calibcoefs, &thesedevpairs)
        }
    } else {
        // Matches C++ periodic-background path calling set_polynomial with empty devpairs.
        newcal.set_polynomial(nchannel, &sinfo.calibcoefs, &[])
    };

    match res {
        Ok(()) => {
            let arc = Arc::new(newcal);
            previous_cals.insert(key, Arc::clone(&arc));
            meas.energy_calibration = arc;
        }
        Err(e) => {
            meas.parse_warnings
                .push(format!("Invalid energy cal found: {e}"));
        }
    }
}

impl SpecFile {
    /// Loads a Spectroscopic Portal Monitor Daily File from disk.
    // Ported from: src/SpecFile_spmdf.cpp:SpecFile::load_spectroscopic_daily_file
    pub fn load_spectroscopic_daily_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);

        // Mirrors C++ `char buffer[8]; input.get(buffer, sizeof(buffer)-1);` (up to 6 bytes before '\n').
        let mut prefix_bytes = Vec::with_capacity(6);
        for _ in 0..6 {
            let mut b = [0u8; 1];
            match reader.read(&mut b) {
                Ok(1) if b[0] != b'\n' => prefix_bytes.push(b[0]),
                _ => break,
            }
        }
        let bufferstr = String::from_utf8_lossy(&prefix_bytes);
        let is_sdf = bufferstr.len() > 3
            && bufferstr.as_bytes()[2] == b','
            && (starts_with(&bufferstr, "GB")
                || starts_with(&bufferstr, "NB")
                || starts_with(&bufferstr, "S1")
                || starts_with(&bufferstr, "S2")
                || starts_with(&bufferstr, "GS")
                || starts_with(&bufferstr, "NS")
                || starts_with(&bufferstr, "ID")
                || starts_with(&bufferstr, "AB"));
        if !is_sdf {
            return false;
        }

        if reader.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }

        if !self.load_from_spectroscopic_daily_file(&mut reader) {
            return false;
        }

        self.filename = filename.to_owned();

        let fields = split(filename, "_");
        if fields.len() > 3 {
            match fields[3].as_str() {
                "SPM-T" => {
                    self.manufacturer = "Thermo".to_owned();
                    self.instrument_model = "ASP".to_owned();
                }
                "SPM-C" => {
                    self.manufacturer = "Canberra".to_owned();
                    self.instrument_model = "ASP".to_owned();
                }
                "RDSC1" => {
                    self.inspection = "Primary".to_owned();
                    self.instrument_model = "Radiation Detector Straddle Carrier".to_owned();
                }
                "RDSC2" => {
                    self.inspection = "Secondary".to_owned();
                    self.instrument_model = "Radiation Detector Straddle Carrier".to_owned();
                }
                "MRDIS2" => {
                    self.inspection = "Secondary".to_owned();
                    self.instrument_model =
                        "Mobile Radiation Detection and Identification System".to_owned();
                }
                _ => {}
            }
        }

        true
    }

    /// Loads a Spectroscopic Portal Monitor Daily File from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_spmdf.cpp:SpecFile::load_from_spectroscopic_daily_file
    pub fn load_from_spectroscopic_daily_file<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            // Pre-check to reject non-SPMDF files starting with GB/NB with trailing `00-00-04.841` timestamps.
            {
                let mut line = String::new();
                let mut pre_reader = SafeLineReader::new(BufReader::new(&mut *input));
                let ok = pre_reader.next_line_str(&mut line, 2048).map_err(|_| ())?;
                if !ok {
                    return Err(());
                }
                let Some(pos) = line.rfind(',') else {
                    return Err(());
                };
                let ndash = line.as_bytes()[pos..]
                    .iter()
                    .filter(|&&b| b == b'-')
                    .count();
                if ndash > 1 {
                    return Err(());
                }
            }
            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;

            let mut occupancy_num: i32 = 0;
            let mut background_num: i32 = 0;
            let mut s1_num: i32 = 0;
            let mut s2_num: i32 = 0;

            let mut s1infos: Vec<DailyFileS1Info> = Vec::new();
            let mut detname_to_devpairs: Vec<DevPairsMap> = Vec::new();

            let mut background_to_s1_num: BTreeMap<i32, i32> = BTreeMap::new();
            let mut background_to_s2_num: BTreeMap<i32, i32> = BTreeMap::new();
            let mut occupancy_num_to_s1_num: BTreeMap<i32, i32> = BTreeMap::new();
            let mut occupancy_num_to_s2_num: BTreeMap<i32, i32> = BTreeMap::new();

            let mut gamma_backgrounds: BTreeMap<i32, Vec<DailyFileGammaBackground>> =
                BTreeMap::new();
            let mut neutron_backgrounds: BTreeMap<i32, DailyFileNeutronBackground> =
                BTreeMap::new();
            let mut end_background: BTreeMap<i32, TimePoint> = BTreeMap::new();

            let mut gamma_signal: BTreeMap<i32, Vec<DailyFileGammaSignal>> = BTreeMap::new();
            let mut neutron_signal: BTreeMap<i32, Vec<DailyFileNeutronSignal>> = BTreeMap::new();
            let mut end_occupancy: BTreeMap<i32, DailyFileEndRecord> = BTreeMap::new();

            let mut analyzed_gamma_backgrounds: BTreeMap<i32, DailyFileAnalyzedBackground> =
                BTreeMap::new();
            let mut analyzed_neutron_backgrounds: BTreeMap<i32, DailyFileAnalyzedBackground> =
                BTreeMap::new();

            let mut detector_names: BTreeSet<String> = BTreeSet::new();

            let mut n_unrecognized_lines = 0usize;
            let mut n_lines = 0usize;
            let mut n_gamma_lines = 0usize;

            {
                let mut reader = SafeLineReader::new(BufReader::new(&mut *input));
                let mut line = String::new();
                while reader.next_line_str(&mut line, 64 * 1024).map_err(|_| ())? {
                    n_lines += 1;
                    let bytes = line.as_bytes();
                    if bytes.len() < 4 {
                        continue;
                    }

                    // Expect 2-character tag followed by optional spaces/tabs and a comma.
                    let mut next_is_comma = false;
                    for &b in &bytes[2..] {
                        if b == b',' {
                            next_is_comma = true;
                            break;
                        }
                        if b != b' ' && b != b'\t' {
                            break;
                        }
                    }
                    if !next_is_comma {
                        continue;
                    }

                    match &bytes[0..2] {
                        b"S1" => {
                            let info = parse_s1_info(&line).ok_or(())?;
                            s1infos.push(info);
                            s1_num = (s1infos.len() - 1) as i32;
                        }
                        b"S2" => {
                            let devpairs = parse_s2_info(&line);
                            detname_to_devpairs.push(devpairs);
                            s2_num = (detname_to_devpairs.len() - 1) as i32;
                        }
                        b"GB" => {
                            if n_gamma_lines == 0 && line.len() < 50 && line.contains("00-00-") {
                                return Err(());
                            }
                            let info = parse_gamma_background(&line).ok_or(())?;
                            detector_names.insert(info.detector_name.clone());
                            n_gamma_lines += 1;
                            gamma_backgrounds
                                .entry(background_num)
                                .or_default()
                                .push(info);
                        }
                        b"NB" => {
                            let info = parse_neutron_background(&line).ok_or(())?;
                            neutron_backgrounds.insert(background_num, info);
                        }
                        b"BX" => {
                            let ts = time_from_string(
                                line[3..].to_owned(),
                                DateParseEndianType::MiddleEndianFirst,
                            );
                            end_background.insert(background_num, ts);
                            background_to_s1_num.insert(background_num, s1_num);
                            background_to_s2_num.insert(background_num, s2_num);
                            background_num += 1;
                        }
                        b"GS" => {
                            let info = parse_gamma_signal(&line).ok_or(())?;
                            detector_names.insert(info.detector_name.clone());
                            n_gamma_lines += 1;
                            gamma_signal.entry(occupancy_num).or_default().push(info);
                        }
                        b"NS" => {
                            let info = parse_neutron_signal(&line).ok_or(())?;
                            neutron_signal.entry(occupancy_num).or_default().push(info);
                        }
                        b"ID" => {
                            // Not implemented in upstream C++ either.
                        }
                        b"AB" => {
                            let info = parse_analyzed_background(&line).ok_or(())?;
                            match info.bg_type {
                                AnalyzedBgType::Gamma => {
                                    analyzed_gamma_backgrounds.insert(occupancy_num, info);
                                }
                                AnalyzedBgType::Neutrons => {
                                    analyzed_neutron_backgrounds.insert(occupancy_num, info);
                                }
                            }
                        }
                        b"GX" => {
                            let info = parse_end_record(&line).ok_or(())?;
                            end_occupancy.insert(occupancy_num, info);
                            occupancy_num_to_s1_num.insert(occupancy_num, s1_num);
                            occupancy_num_to_s2_num.insert(occupancy_num, s2_num);
                            occupancy_num += 1;
                        }
                        _ => {
                            let mut trimmed = line.clone();
                            trim(&mut trimmed);
                            if !trimmed.is_empty() {
                                n_unrecognized_lines += 1;
                                let frac_bad = (n_unrecognized_lines as f64) / (n_lines as f64);
                                if n_unrecognized_lines > 10 && frac_bad > 0.1 {
                                    return Err(());
                                }
                            }
                        }
                    }
                }
            }

            background_to_s1_num.insert(background_num, s1_num);
            background_to_s2_num.insert(background_num, s2_num);
            occupancy_num_to_s1_num.insert(occupancy_num, s1_num);
            occupancy_num_to_s2_num.insert(occupancy_num, s2_num);

            if s1infos.is_empty() {
                return Err(());
            }

            let mut det_name_to_num: BTreeMap<String, i32> = BTreeMap::new();
            for (detnum, name) in detector_names.iter().enumerate() {
                det_name_to_num.insert(name.clone(), detnum as i32);
            }

            let mut signal_measurements: Vec<Arc<Measurement>> = Vec::new();
            let mut background_measurements: Vec<Arc<Measurement>> = Vec::new();
            let mut max_occupancy_num: i32 = 0;
            let mut previous_cals: BTreeMap<EnergyCalKey, Arc<EnergyCalibration>> = BTreeMap::new();

            for occnum in 0..occupancy_num {
                let &s1_idx = occupancy_num_to_s1_num.get(&occnum).ok_or(())?;
                if s1_idx < 0 || (s1_idx as usize) >= s1infos.len() {
                    return Err(());
                }
                let sinfo = &s1infos[s1_idx as usize];
                let devpairs = occupancy_num_to_s2_num
                    .get(&occnum)
                    .and_then(|&idx| usize::try_from(idx).ok())
                    .and_then(|idx| detname_to_devpairs.get(idx));

                let gammas = gamma_signal.get(&occnum).ok_or(())?;
                let nutsignal = neutron_signal.get(&occnum);
                let endrecord = end_occupancy.get(&occnum).ok_or(())?;

                let gammaback = analyzed_gamma_backgrounds.get(&occnum);
                let neutback = analyzed_neutron_backgrounds.get(&occnum);

                if let Some(gb) = gammaback {
                    let mut meas = Measurement::new();
                    meas.detector_number = det_name_to_num.len() as i32;
                    meas.detector_name = "sum".to_owned();
                    meas.gamma_counts = Some(Arc::clone(&gb.spectrum));
                    meas.sample_number = 1000 * endrecord.occupancy_number;
                    meas.source_type = SourceType::Background;
                    meas.occupied = OccupancyStatus::NotOccupied;

                    let nchannel = gb.spectrum.len();
                    assign_cached_energy_cal(
                        &mut previous_cals,
                        sinfo,
                        devpairs,
                        nchannel,
                        true,
                        &mut meas,
                    );

                    meas.remarks
                        .push("Analyzed Background (sum over all detectors".to_owned());
                    let rt = 0.1_f32 * (det_name_to_num.len() as f32) * gb.real_time;
                    meas.real_time = rt;
                    meas.live_time = rt;

                    if let Some(nb) = neutback {
                        meas.neutron_counts = nb.spectrum.as_ref().clone();
                        meas.neutron_counts_sum =
                            meas.neutron_counts.iter().map(|&f| f64::from(f)).sum();
                        meas.neutron_live_time = nb.real_time;
                        meas.contained_neutron = true;
                    }

                    meas.gamma_count_sum = gb.spectrum.iter().map(|&f| f64::from(f)).sum();
                    signal_measurements.push(Arc::new(meas));
                }

                let total_chunks = gammas.last().map_or(0, |g| g.time_chunk_number);

                for gamma in gammas {
                    let neut = nutsignal.and_then(|ns| {
                        ns.iter()
                            .find(|n| n.time_chunk_number == gamma.time_chunk_number)
                    });

                    let mut meas = Measurement::new();
                    let det_num = det_name_to_num
                        .get(&gamma.detector_name)
                        .copied()
                        .unwrap_or(0);
                    meas.detector_number = det_num;
                    meas.detector_name = gamma.detector_name.clone();
                    meas.gamma_counts = Some(Arc::clone(&gamma.spectrum));
                    meas.sample_number =
                        1000 * endrecord.occupancy_number + gamma.time_chunk_number;
                    meas.source_type = SourceType::Foreground;
                    meas.occupied = OccupancyStatus::Occupied;

                    let nchannel = gamma.spectrum.len();
                    assign_cached_energy_cal(
                        &mut previous_cals,
                        sinfo,
                        devpairs,
                        nchannel,
                        true,
                        &mut meas,
                    );

                    let loc = LocationState {
                        state_type: StateType::Instrument,
                        speed: 0.5_f32 * (endrecord.entry_speed + endrecord.exit_speed),
                        ..LocationState::default()
                    };
                    meas.location = Some(Arc::new(loc));
                    meas.start_time = endrecord.last_start_time;
                    meas.remarks
                        .push(format!("ICD1 Filename: {}", endrecord.icd1_file_name));
                    meas.remarks
                        .push(format!("Alarm Color: {}", endrecord.alarm_color));
                    meas.remarks
                        .push(format!("Occupancy Number: {}", endrecord.occupancy_number));

                    max_occupancy_num = max_occupancy_num.max(endrecord.occupancy_number);
                    meas.gamma_count_sum = gamma.spectrum.iter().map(|&f| f64::from(f)).sum();

                    meas.contained_neutron = false;
                    meas.live_time = 1.0_f32;
                    meas.real_time = 1.0_f32;
                    if let Some(n) = neut {
                        let t = 0.1_f32 * (n.num_time_slices_aggregated as f32);
                        meas.live_time = t;
                        meas.real_time = t;
                        if det_num >= 0 && (det_num as usize) < n.counts.len() {
                            let nc = n.counts[det_num as usize];
                            meas.neutron_counts_sum = f64::from(nc);
                            meas.neutron_counts = vec![nc];
                            meas.contained_neutron = true;
                        } else {
                            meas.neutron_counts_sum = 0.0;
                        }
                    }

                    let dt_meas_start = meas.real_time * ((total_chunks - 1) as f32);
                    let timecor = dt_meas_start * ((total_chunks - gamma.time_chunk_number) as f32)
                        / (total_chunks as f32);
                    if timecor.is_finite() && timecor.abs() < 1.0e8_f32 {
                        let floored = timecor.floor();
                        let wholesec = floored as i64;
                        let fracsec = (1.0e6_f64 * f64::from(timecor - floored)) as i64;
                        meas.start_time = TimePoint::from_micros(
                            meas.start_time.as_micros() - wholesec * 1_000_000 - fracsec,
                        );
                    }

                    signal_measurements.push(Arc::new(meas));
                }
            }

            for backnum in 0..background_num {
                let &s1_idx = background_to_s1_num.get(&backnum).ok_or(())?;
                if s1_idx < 0 || (s1_idx as usize) >= s1infos.len() {
                    return Err(());
                }
                let sinfo = &s1infos[s1_idx as usize];
                let devpairs = background_to_s2_num
                    .get(&backnum)
                    .and_then(|&idx| usize::try_from(idx).ok())
                    .and_then(|idx| detname_to_devpairs.get(idx));

                let backgrounds = gamma_backgrounds.get(&backnum).ok_or(())?;
                let neutback = neutron_backgrounds.get(&backnum);
                let &timestamp = end_background.get(&backnum).ok_or(())?;

                for back in backgrounds {
                    let mut meas = Measurement::new();
                    let det_num = det_name_to_num
                        .get(&back.detector_name)
                        .copied()
                        .unwrap_or(0);

                    meas.source_type = SourceType::Background;
                    meas.detector_name = back.detector_name.clone();
                    meas.detector_number = det_num;
                    meas.gamma_counts = Some(Arc::clone(&back.spectrum));
                    meas.start_time = timestamp;
                    meas.occupied = OccupancyStatus::NotOccupied;
                    meas.sample_number = 1000 * (max_occupancy_num + 1) + backnum;

                    if (back.spectrum.len() as i32) != sinfo.nchannels {
                        meas.parse_warnings.push(format!(
                            "Warning, mismatch in spectrum size, got {} expected {}",
                            back.spectrum.len(),
                            sinfo.nchannels
                        ));
                    }

                    let nchannel = back.spectrum.len();
                    assign_cached_energy_cal(
                        &mut previous_cals,
                        sinfo,
                        devpairs,
                        nchannel,
                        false,
                        &mut meas,
                    );

                    meas.gamma_count_sum = back.spectrum.iter().map(|&f| f64::from(f)).sum();
                    meas.contained_neutron = false;

                    if let Some(nb) = neutback {
                        meas.live_time = nb.real_time;
                        meas.real_time = nb.real_time;
                        if det_num >= 0 && (det_num as usize) < nb.counts.len() {
                            let counts = nb.counts[det_num as usize];
                            meas.neutron_counts = vec![counts];
                            meas.neutron_counts_sum = f64::from(counts);
                            meas.contained_neutron = true;
                        }
                    }

                    background_measurements.push(Arc::new(meas));
                }
            }

            self.measurements.extend(signal_measurements);
            self.measurements.extend(background_measurements);

            for sinfo in &s1infos {
                self.remarks
                    .push(format!("Algorithm Version: {}", sinfo.algorithm_version));
                self.remarks
                    .push(format!("Portal Type: {}", sinfo.app_type_str));
                self.instrument_type = sinfo.det_type_str.clone();

                match sinfo.app_type_str.as_str() {
                    "SPM" => self.instrument_model = "ASP".to_owned(),
                    "RDSC" => {
                        self.instrument_model = "Radiation Detector Straddle Carrier".to_owned();
                    }
                    "MRDIS" => {
                        self.instrument_model =
                            "Mobile Radiation Detection and Identification System".to_owned();
                    }
                    _ => {}
                }

                for p in &sinfo.parameters {
                    let mut remark = format!("{} = {}", p.name, p.value);
                    if !p.attname.is_empty() && !p.attval.is_empty() {
                        remark.push_str(&format!(", {} = {}", p.attname, p.attval));
                    }
                    self.remarks.push(remark);
                }
            }

            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;
            Ok(())
        })();

        if result.is_err() {
            self.reset();
            let _ = input.seek(SeekFrom::Start(orig_pos));
            return false;
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Seek, SeekFrom};

    use crate::spec_file::SpecFile;
    use crate::spec_file::enums::{OccupancyStatus, SourceType};

    #[test]
    fn load_valid_spmdf_and_reject_weird_format() -> crate::Result<()> {
        let content = concat!(
            "S1,NaI,SPM,16,v1.2,NSigma,8,Width unit=ch,14\r\n",
            "S2,Aa1,81,-5,122,-6,Aa2,81,-4,122,-6\r\n",
            "GB,Aa1,10,20,30,40,50,60,70,80,10,20,30,40,50,60,70,80\r\n",
            "GB,Aa2,11,21,31,41,51,61,71,81,11,21,31,41,51,61,71,81\r\n",
            "NB,030,5,7\r\n",
            "BX,2020-05-01T12:00:00\r\n",
            "AB,Gamma,300,100,200,300,400,500,600,700,800,100,200,300,400,500,600,700,800\r\n",
            "AB,Neutron,300,25\r\n",
            "GS,Aa1,001,1,2,3,4,5,6,7,8,1,2,3,4,5,6,7,8\r\n",
            "GS,Aa2,001,2,3,4,5,6,7,8,9,2,3,4,5,6,7,8,9\r\n",
            "NS,010,001,3,4\r\n",
            "GX,Green,42,2020-05-01T12:05:00,occ42.n42,4.0,6.0\r\n",
        );

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(content.as_bytes());
        assert!(sf.load_from_spectroscopic_daily_file(&mut cur));

        // 1 analyzed background + 2 gamma signals + 2 periodic backgrounds = 5 measurements
        assert_eq!(sf.num_measurements(), 5);
        assert_eq!(sf.instrument_type(), "NaI");
        assert_eq!(sf.instrument_model(), "ASP");
        assert!(sf.remarks().iter().any(|r| r == "Algorithm Version: v1.2"));
        assert!(sf.remarks().iter().any(|r| r == "NSigma = 8"));
        assert!(sf.remarks().iter().any(|r| r == "Width = 14, unit = ch"));

        let mut saw_fg = false;
        let mut saw_sum_bg = false;
        let mut saw_periodic_bg = false;
        for m in sf.measurements() {
            if m.detector_name() == "sum" {
                saw_sum_bg = true;
                assert_eq!(m.source_type(), SourceType::Background);
                assert_eq!(m.neutron_counts_sum(), 25.0);
                assert_eq!(m.gamma_count_sum(), 7200.0);
            } else if m.source_type() == SourceType::Foreground {
                saw_fg = true;
                assert_eq!(m.occupied(), OccupancyStatus::Occupied);
                assert!((m.speed() - 5.0).abs() < 1.0e-5);
                assert_eq!(m.real_time(), 1.0);
                if m.detector_name() == "Aa1" {
                    assert_eq!(m.deviation_pairs(), &[(81.0, -5.0), (122.0, -6.0)]);
                } else {
                    assert_eq!(m.deviation_pairs(), &[(81.0, -4.0), (122.0, -6.0)]);
                }
            } else if m.source_type() == SourceType::Background {
                saw_periodic_bg = true;
                assert_eq!(m.real_time(), 30.0);
            }
        }
        assert!(saw_fg && saw_sum_bg && saw_periodic_bg);

        // Weird non-SPMDF format with trailing dashed timestamp fails and rewinds
        let weird = b"NB,000002,000002,000002,000002,00-00-04.841\n";
        let mut cur2 = Cursor::new(weird.as_slice());
        assert!(cur2.seek(SeekFrom::Start(0)).is_ok());
        assert!(!sf.load_from_spectroscopic_daily_file(&mut cur2));
        assert_eq!(cur2.stream_position().ok(), Some(0));
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }
}
