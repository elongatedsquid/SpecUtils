// Ported from: src/SpecFile_mps.cpp

//! Tracs MPS binary spectrum file parser.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::energy_calibration::EnergyCalibration;
use crate::location::{GeographicPoint, LocationState, StateType};
use crate::parse_utils::{valid_latitude, valid_longitude};
use crate::spec_file::SpecFile;
use crate::spec_file::enums::{OccupancyStatus, QualityStatus, SourceType, cleanup_flags};
use crate::spec_file::measurement::Measurement;

const MPS_SAMPLE_SIZE: usize = 10_597;
const MPS_MAX_FILE_SIZE: usize = 10 * 1024 * 1024;

#[inline]
fn read_le_u16(slice: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = slice.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

#[inline]
fn read_le_u32(slice: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[inline]
fn read_le_f64(slice: &[u8], off: usize) -> Option<f64> {
    let bytes: [u8; 8] = slice.get(off..off + 8)?.try_into().ok()?;
    Some(f64::from_le_bytes(bytes))
}

struct PodDetLayout {
    det_status: usize,
    data_start: usize,
    gamma_gc: usize,
    neutron_gc: usize,
    title: &'static str,
}

const POD_DET_LAYOUTS: [PodDetLayout; 4] = [
    PodDetLayout {
        det_status: 60,
        data_start: 2184,
        gamma_gc: 2152,
        neutron_gc: 2144,
        title: "Pod 1, Det 1",
    },
    PodDetLayout {
        det_status: 64,
        data_start: 4238,
        gamma_gc: 2156,
        neutron_gc: 2148,
        title: "Pod 1, Det 2",
    },
    PodDetLayout {
        det_status: 68,
        data_start: 6340,
        gamma_gc: 6308,
        neutron_gc: 6300,
        title: "Pod 2, Det 1",
    },
    PodDetLayout {
        det_status: 72,
        data_start: 8394,
        gamma_gc: 6312,
        neutron_gc: 6304,
        title: "Pod 2, Det 2",
    },
];

impl SpecFile {
    /// Loads a Tracs MPS binary `.mps` file from disk.
    // Ported from: src/SpecFile_mps.cpp:SpecFile::load_tracs_mps_file
    pub fn load_tracs_mps_file(&mut self, filename: &str) -> bool {
        self.reset();

        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let loaded = self.load_from_tracs_mps(&mut reader);
        if loaded {
            self.filename = filename.to_owned();
        }
        loaded
    }

    /// Loads a Tracs MPS binary stream from a seekable reader.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_mps.cpp:SpecFile::load_from_tracs_mps
    pub fn load_from_tracs_mps<R: Read + Seek>(&mut self, input: &mut R) -> bool {
        self.reset();

        let Ok(orig_pos) = input.stream_position() else {
            return false;
        };

        let result: std::result::Result<(), ()> = (|| {
            let eof_pos = input.seek(SeekFrom::End(0)).map_err(|_| ())?;
            input.seek(SeekFrom::Start(orig_pos)).map_err(|_| ())?;
            if eof_pos < orig_pos {
                return Err(());
            }
            let filesize = usize::try_from(eof_pos - orig_pos).map_err(|_| ())?;

            if filesize > MPS_MAX_FILE_SIZE || !filesize.is_multiple_of(MPS_SAMPLE_SIZE) {
                return Err(());
            }

            let numsamples = filesize / MPS_SAMPLE_SIZE;
            let mut sample_buf = vec![0u8; MPS_SAMPLE_SIZE];

            for sample in 0..numsamples {
                input.read_exact(&mut sample_buf).map_err(|_| ())?;

                let lat = read_le_f64(&sample_buf, 32).ok_or(())?;
                let lon = read_le_f64(&sample_buf, 40).ok_or(())?;
                let has_gps = valid_longitude(lon) && valid_latitude(lat);

                for (i, layout) in POD_DET_LAYOUTS.iter().enumerate() {
                    let status = read_le_u32(&sample_buf, layout.det_status).ok_or(())?;
                    // At gamma_gc: gammaGC (+0), dummy (+4), detDAC (+8), dummy (+12),
                    // calPeak (+16), dummy (+20), calPeakFound (+24), dummy (+28).
                    let cal_peak_found = read_le_u32(&sample_buf, layout.gamma_gc + 24).ok_or(())?;

                    let realtime = read_le_u16(&sample_buf, layout.data_start + 2048).ok_or(())?;
                    // deadtime at +2050 (ignored in C++ after read)
                    let livetime = read_le_u16(&sample_buf, layout.data_start + 2052).ok_or(())?;
                    let neutroncount = read_le_u32(&sample_buf, layout.neutron_gc).ok_or(())?;

                    let mut m = Measurement::new();
                    m.live_time = f32::from(livetime) / 6250.0;
                    m.real_time = f32::from(realtime) / 6250.0;
                    m.contained_neutron = ((i % 2) != 1) || (neutroncount != 0);
                    m.sample_number = (sample + 1) as i32;
                    m.occupied = OccupancyStatus::Unknown;
                    m.gamma_count_sum = 0.0;
                    // Cast neutron counts to f32 first to match C++ precision consistency with neutron_counts.
                    let neut_f = neutroncount as f32;
                    m.neutron_counts_sum = f64::from(neut_f);
                    m.detector_name = layout.title.to_owned();
                    m.detector_number = i as i32;
                    m.quality_status = if status == 0 {
                        QualityStatus::Good
                    } else {
                        QualityStatus::Suspect
                    };
                    m.source_type = SourceType::Unknown;

                    if cal_peak_found != 0 {
                        let mut newcal = EnergyCalibration::new();
                        if newcal
                            .set_polynomial(
                                1024,
                                &[0.0_f32, 1460.0_f32 / (cal_peak_found as f32)],
                                &[],
                            )
                            .is_ok()
                        {
                            m.energy_calibration = Arc::new(newcal);
                        }
                    }

                    let mut gammacounts = Vec::with_capacity(1024);
                    for ch in 0..1024usize {
                        let cnt = read_le_u16(&sample_buf, layout.data_start + 2 * ch).ok_or(())?;
                        let val = f32::from(cnt);
                        m.gamma_count_sum += f64::from(val);
                        gammacounts.push(val);
                    }
                    m.gamma_counts = Some(Arc::new(gammacounts));

                    if m.contained_neutron {
                        m.neutron_counts = vec![neut_f];
                    }

                    if has_gps {
                        let geo = GeographicPoint {
                            latitude: lat,
                            longitude: lon,
                            ..GeographicPoint::default()
                        };
                        let loc = LocationState {
                            state_type: StateType::Instrument,
                            geo_location: Some(Arc::new(geo)),
                            ..LocationState::default()
                        };
                        m.location = Some(Arc::new(loc));
                    }

                    m.title = layout.title.to_owned();
                    self.measurements.push(Arc::new(m));
                }
            }

            self.cleanup_after_load(cleanup_flags::STANDARD_CLEANUP)
                .map_err(|_| ())?;

            if self.measurements.is_empty() {
                return Err(());
            }
            Ok(())
        })();

        if result.is_err() {
            let _ = input.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Seek, SeekFrom};

    use crate::spec_file::SpecFile;
    use crate::spec_file::enums::QualityStatus;

    #[test]
    fn load_valid_mps_and_reject_bad_size() -> crate::Result<()> {
        let mut buf = vec![0u8; 10_597];
        // Latitude / longitude
        buf[32..40].copy_from_slice(&35.125_f64.to_le_bytes());
        buf[40..48].copy_from_slice(&(-106.5_f64).to_le_bytes());
        // Det 0 good (status=0), Det 1 suspect (status=1)
        buf[64..68].copy_from_slice(&1u32.to_le_bytes());
        // Det 0 calPeakFound at 2152 + 24 = 2176
        buf[2176..2180].copy_from_slice(&487u32.to_le_bytes());
        // Det 0 neutron count at 2144
        buf[2144..2148].copy_from_slice(&15u32.to_le_bytes());
        // Det 0 channel 10 = 250 counts, realtime = 6250 (1.0s), livetime = 6000
        buf[2184 + 20..2184 + 22].copy_from_slice(&250u16.to_le_bytes());
        buf[2184 + 2048..2184 + 2050].copy_from_slice(&6250u16.to_le_bytes());
        buf[2184 + 2052..2184 + 2054].copy_from_slice(&6000u16.to_le_bytes());

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(sf.load_from_tracs_mps(&mut cur));
        assert_eq!(sf.num_measurements(), 4);
        assert!(sf.has_gps_info());
        assert!((sf.mean_latitude() - 35.125).abs() < 1.0e-6);
        assert!((sf.mean_longitude() - (-106.5)).abs() < 1.0e-6);

        let m0 = sf.measurement_at_index(0)?;
        assert_eq!(m0.detector_name(), "Pod 1, Det 1");
        assert_eq!(m0.quality_status(), QualityStatus::Good);
        assert_eq!(m0.real_time(), 1.0);
        assert!((m0.live_time() - 6000.0 / 6250.0).abs() < 1.0e-5);
        assert_eq!(m0.gamma_count_sum(), 250.0);
        assert!(m0.contained_neutron());
        assert_eq!(m0.neutron_counts_sum(), 15.0);

        let m1 = sf.measurement_at_index(1)?;
        assert_eq!(m1.quality_status(), QualityStatus::Suspect);
        assert!(!m1.contained_neutron());

        // Non-multiple size fails, resets, and rewinds
        let bad = vec![0u8; 100];
        let mut cur2 = Cursor::new(bad.as_slice());
        assert!(cur2.seek(SeekFrom::Start(9)).is_ok());
        assert!(!sf.load_from_tracs_mps(&mut cur2));
        assert_eq!(cur2.stream_position().ok(), Some(9));
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }
}
