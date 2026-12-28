// Ported from: src/SpecFile_multiact.cpp

//! MultiAct binary `.spm` spectrum file parser.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::spec_file::SpecFile;
use crate::spec_file::enums::cleanup_flags;
use crate::spec_file::measurement::Measurement;

#[inline]
fn read_le_u32(slice: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

impl SpecFile {
    /// Loads a MultiAct binary `.spm` file from disk.
    // Ported from: src/SpecFile_multiact.cpp:SpecFile::load_multiact_file
    pub fn load_multiact_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let success = self.load_from_multiact(&mut reader);
        if success {
            self.filename = filename.to_owned();
        }
        success
    }

    /// Loads a MultiAct binary `.spm` spectrum from a seekable reader stream.
    ///
    /// On failure, resets `self` and seeks `input` back to its original position.
    // Ported from: src/SpecFile_multiact.cpp:SpecFile::load_from_multiact
    pub fn load_from_multiact<R: Read + Seek>(&mut self, input: &mut R) -> bool {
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

            if !((128 + 24 + 48)..=512 * 1024).contains(&filesize) {
                return Err(());
            }

            let mut magic = [0u8; 8];
            input.read_exact(&mut magic).map_err(|_| ())?;
            if !magic.eq_ignore_ascii_case(b"MultiAct") {
                return Err(());
            }

            let mut data = vec![0u8; filesize - 8];
            input.read_exact(&mut data).map_err(|_| ())?;

            // Offsets relative to byte 8 of the file:
            // 103: potentially channel counts, 107: real time (s), 115: live time (s)
            let _numchannels = read_le_u32(&data, 103).ok_or(())?;
            let realtime = read_le_u32(&data, 107).ok_or(())?;
            let livetime = read_le_u32(&data, 115).ok_or(())?;

            if realtime < livetime || livetime > 3600 * 24 * 5 {
                return Err(());
            }

            let mut countssum = 0.0_f64;
            let mut channel_counts = Vec::new();
            let end_i = data.len() - 21;
            let mut i = 128usize;
            while i < end_i {
                let threebyte = u32::from(data[i])
                    | (u32::from(data[i + 1]) << 8)
                    | (u32::from(data[i + 2]) << 16);
                channel_counts.push(threebyte as f32);
                countssum += f64::from(threebyte);
                i += 3;
            }

            if channel_counts.len() < 16 {
                return Err(());
            }

            let mut meas = Measurement::new();
            meas.real_time = realtime as f32;
            meas.live_time = livetime as f32;
            meas.gamma_count_sum = countssum;
            meas.gamma_counts = Some(Arc::new(channel_counts));

            self.reset();
            self.measurements.push(Arc::new(meas));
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

    #[test]
    fn load_valid_multiact_and_reject_invalid() -> crate::Result<()> {
        let nchan = 32usize;
        let data_len = 128 + nchan * 3 + 21;
        let mut buf = vec![0u8; 8 + data_len];
        buf[0..8].copy_from_slice(b"MultiAct");
        buf[8 + 103..8 + 107].copy_from_slice(&(nchan as u32).to_le_bytes());
        buf[8 + 107..8 + 111].copy_from_slice(&120u32.to_le_bytes());
        buf[8 + 115..8 + 119].copy_from_slice(&110u32.to_le_bytes());

        let mut expected_sum = 0.0_f64;
        for ch in 0..nchan {
            let val = ((ch + 1) * 1000) as u32;
            expected_sum += f64::from(val);
            let off = 8 + 128 + 3 * ch;
            buf[off] = (val & 0xFF) as u8;
            buf[off + 1] = ((val >> 8) & 0xFF) as u8;
            buf[off + 2] = ((val >> 16) & 0xFF) as u8;
        }

        let mut sf = SpecFile::new();
        let mut cur = Cursor::new(buf.as_slice());
        assert!(sf.load_from_multiact(&mut cur));
        assert_eq!(sf.num_measurements(), 1);
        let m = sf.measurement_at_index(0)?;
        assert_eq!(m.real_time(), 120.0);
        assert_eq!(m.live_time(), 110.0);
        assert_eq!(m.num_gamma_channels(), nchan);
        assert_eq!(m.gamma_count_sum(), expected_sum);
        assert_eq!(m.gamma_channel_content(0), 1000.0);

        // Invalid live > real resets and rewinds
        buf[8 + 115..8 + 119].copy_from_slice(&130u32.to_le_bytes());
        let mut prefixed = vec![0u8; 5];
        prefixed.extend_from_slice(&buf);
        let mut cur2 = Cursor::new(prefixed.as_slice());
        assert!(cur2.seek(SeekFrom::Start(5)).is_ok());
        assert!(!sf.load_from_multiact(&mut cur2));
        assert_eq!(cur2.stream_position().ok(), Some(5));
        assert_eq!(sf.num_measurements(), 0);
        Ok(())
    }
}
