// Ported from: src/SpecFile_n42.cpp

//! ANSI N42.42-2006 and N42.42-2012 spectrum file parser and serializer.

pub mod analysis;
mod decode_2006;
mod decode_2012;
mod encode_2006;
mod encode_2012;
mod helpers;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::date_time::TimePoint;
use crate::filesystem::load_file_data;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::SourceType;
use crate::spec_file::measurement::Measurement;
use crate::spec_file::n42::helpers::trim_xml_ws;
use crate::string_algo::{icontains, icontains_bytes, iequals_ascii};
use crate::xml_dom::{XmlElem, XmlNode, parse_n42_xml_arena};

pub use analysis::{add_analysis_results_to_2012_n42, set_analysis_info_from_n42};

/// Fast heuristic checking whether `data` starts like an N42 XML document.
// Ported from: src/SpecFile_n42.cpp:is_candidate_n42_file
pub fn is_candidate_n42_file(data: &[u8]) -> bool {
    if data.len() < 512 {
        return false;
    }

    const MAGIC_STRS: &[&[u8]] = &[
        b"N42",
        b"RadInstrumentData",
        b"Measurement",
        b"N42InstrumentData",
        b"ICD1",
        b"HPRDS",
    ];

    let head = &data[..512];
    let nlength = head.iter().filter(|&&b| b != 0).count();
    if nlength + 8 < 512 {
        return false;
    }

    for &substr in MAGIC_STRS {
        if icontains_bytes(head, substr) {
            return true;
        }
    }

    false
}

/// Detects UTF-16-like alternating-NUL XML payloads and compacts them into ASCII/UTF-8 in place.
// Ported from: src/SpecFile_n42.cpp:convert_n42_utf16_xml_to_utf8
pub fn convert_n42_utf16_xml_to_utf8(data: &mut Vec<u8>) {
    if data.len() < 512 {
        return;
    }

    let mut num_zero_alternations = 0usize;
    for i in 1..64 {
        if (data[i - 1] == 0) != (data[i] == 0) {
            num_zero_alternations += 1;
        }
    }
    if num_zero_alternations < 32 {
        return;
    }

    for i in 64..512 {
        if (data[i - 1] == 0) != (data[i] == 0) {
            num_zero_alternations += 1;
        }
    }
    if num_zero_alternations < 480 {
        return;
    }

    let Some(start) = data[..128].iter().position(|&b| b == b'<') else {
        return;
    };

    let mut write_idx = 0usize;
    for read_idx in start..data.len() {
        let b = data[read_idx];
        if b != 0 {
            data[write_idx] = b;
            write_idx += 1;
        }
    }
    data.truncate(write_idx);
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Strips RSI portal `<MessageEnvelope>...<n42:RadInstrumentData>...</n42:RadInstrumentData></MessageEnvelope>`
/// wrappers in place so they can be parsed as standard N42-2012 XML.
// Ported from: src/SpecFile_n42.cpp:rsi_portal_xml_to_n42_hack
pub fn rsi_portal_xml_to_n42_hack(data: &mut Vec<u8>) -> bool {
    let orig_len = data.len();
    if orig_len < 1024 {
        return false;
    }

    const MESSAGE_ENVELOPE: &[u8] = b"<MessageEnvelope";
    const RAD_INSTRUMENT_DATA: &[u8] = b"<n42:RadInstrumentData>";
    const RAD_INSTRUMENT_DATA_START: &[u8] = b"<RadInstrumentData>";
    const RAD_INSTRUMENT_DATA_END: &[u8] = b"</RadInstrumentData>";
    const N42_OPEN: &[u8] = b"<n42:";
    const N42_CLOSE: &[u8] = b"</n42:";
    const REPLACEMENT_OPEN: &[u8] = b"    <";
    const REPLACEMENT_CLOSE: &[u8] = b"    </";

    let envelope_search_len = orig_len.min(512);
    if find_bytes(&data[..envelope_search_len], MESSAGE_ENVELOPE).is_none() {
        return false;
    }

    let rad_search_len = orig_len.min(8192);
    if find_bytes(&data[..rad_search_len], RAD_INSTRUMENT_DATA).is_none() {
        return false;
    }

    // Replace all "<n42:" with "    <"
    let mut pos = 0usize;
    while pos + N42_OPEN.len() <= data.len() {
        let Some(rel) = find_bytes(&data[pos..], N42_OPEN) else {
            break;
        };
        let abs = pos + rel;
        data[abs..abs + N42_OPEN.len()].copy_from_slice(REPLACEMENT_OPEN);
        pos = abs + N42_OPEN.len();
    }

    // Replace all "</n42:" with "    </"
    pos = 0;
    while pos + N42_CLOSE.len() <= data.len() {
        let Some(rel) = find_bytes(&data[pos..], N42_CLOSE) else {
            break;
        };
        let abs = pos + rel;
        data[abs..abs + N42_CLOSE.len()].copy_from_slice(REPLACEMENT_CLOSE);
        pos = abs + N42_CLOSE.len();
    }

    let Some(rad_start) = find_bytes(data, RAD_INSTRUMENT_DATA_START) else {
        return false;
    };
    let Some(rad_end_rel) = find_bytes(&data[rad_start..], RAD_INSTRUMENT_DATA_END) else {
        return false;
    };
    let rad_end = rad_start + rad_end_rel + RAD_INSTRUMENT_DATA_END.len();

    data.copy_within(rad_start..rad_end, 0);
    data.truncate(rad_end - rad_start);
    true
}

impl SpecFile {
    /// Loads an N42-2006 or N42-2012 file from disk.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::load_N42_file
    pub fn load_n42_file(&mut self, filename: &str) -> bool {
        let Ok(data) = load_file_data(filename) else {
            self.reset();
            return false;
        };
        if data.is_empty() || !self.load_n42_from_vec_with_cleanup(data, 0) {
            self.reset();
            return false;
        }
        self.filename = filename.to_owned();
        true
    }

    /// Loads an N42-2006 or N42-2012 document from a seekable reader, rewinding on failure.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::load_from_N42
    pub fn load_from_n42<R: Read + Seek>(&mut self, reader: &mut R) -> bool {
        self.load_from_n42_with_cleanup(reader, 0)
    }

    /// Loads an N42-2006 or N42-2012 document from a seekable reader with extra
    /// [`crate::spec_file::cleanup_flags`] bits OR'd into `cleanup_after_load`.
    pub fn load_from_n42_with_cleanup<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        extra_cleanup_flags: u32,
    ) -> bool {
        let Ok(orig_pos) = reader.stream_position() else {
            return false;
        };

        let mut buf = Vec::new();
        if reader.read_to_end(&mut buf).is_err()
            || !self.load_n42_from_vec_with_cleanup(buf, extra_cleanup_flags)
        {
            let _ = reader.seek(SeekFrom::Start(orig_pos));
            self.reset();
            return false;
        }
        true
    }

    /// Loads an N42-2006 or N42-2012 document from an in-memory byte slice.
    // Ported from: src/SpecFile_n42.cpp:SpecFile::load_N42_from_data
    pub fn load_n42_from_data(&mut self, data: &[u8]) -> bool {
        self.load_n42_from_data_with_cleanup(data, 0)
    }

    /// Loads an N42-2006 or N42-2012 document from an owned byte buffer without copying.
    fn load_n42_from_vec_with_cleanup(
        &mut self,
        mut buf: Vec<u8>,
        extra_cleanup_flags: u32,
    ) -> bool {
        self.reset();

        convert_n42_utf16_xml_to_utf8(&mut buf);
        rsi_portal_xml_to_n42_hack(&mut buf);

        while buf.len() > 2 && buf.last() == Some(&0) {
            buf.pop();
        }

        if !is_candidate_n42_file(&buf) {
            return false;
        }

        let Ok(arena) = parse_n42_xml_arena(&buf) else {
            self.reset();
            return false;
        };

        let root_refs = arena.root_refs();
        if !self.load_from_n42_documents(&root_refs, extra_cleanup_flags) {
            self.reset();
            return false;
        }

        true
    }

    /// Loads an N42-2006 or N42-2012 document from an in-memory byte slice with extra
    /// [`crate::spec_file::cleanup_flags`] bits OR'd into `cleanup_after_load`.
    pub fn load_n42_from_data_with_cleanup(
        &mut self,
        data: &[u8],
        extra_cleanup_flags: u32,
    ) -> bool {
        // Fast check: only allocate a mutable copy if UTF-16 or RSI portal rewriting is needed.
        let needs_utf16 = data.len() >= 512 && {
            let mut alts = 0usize;
            for i in 1..64 {
                if (data[i - 1] == 0) != (data[i] == 0) {
                    alts += 1;
                }
            }
            alts >= 32
        };
        let needs_rsi = data.len() >= 1024
            && find_bytes(&data[..data.len().min(512)], b"<MessageEnvelope").is_some();

        if needs_utf16 || needs_rsi {
            return self.load_n42_from_vec_with_cleanup(data.to_vec(), extra_cleanup_flags);
        }

        self.reset();
        let mut slice = data;
        while slice.len() > 2 && slice.last() == Some(&0) {
            slice = &slice[..slice.len() - 1];
        }

        if !is_candidate_n42_file(slice) {
            return false;
        }

        let Ok(arena) = parse_n42_xml_arena(slice) else {
            self.reset();
            return false;
        };

        let root_refs = arena.root_refs();
        if !self.load_from_n42_documents(&root_refs, extra_cleanup_flags) {
            self.reset();
            return false;
        }

        true
    }

    /// Loads an N42-2006 or N42-2012 document from an already-parsed root [`XmlNode`].
    // Ported from: src/SpecFile_n42.cpp:SpecFile::load_from_N42_document
    pub fn load_from_n42_document(&mut self, document_node: &XmlNode) -> bool {
        self.load_from_n42_documents(&[document_node], 0)
    }

    fn load_from_n42_documents<'a, N: XmlElem<'a>>(
        &mut self,
        root_nodes: &[N],
        extra_cleanup_flags: u32,
    ) -> bool {
        let Some(&document_node) = root_nodes.first() else {
            return false;
        };
        if document_node.name().is_empty() {
            return false;
        }

        let res = if document_node.name() == "RadInstrumentData" {
            self.load_2012_n42_from_docs(root_nodes, extra_cleanup_flags)
        } else if document_node.name() == "Event" {
            self.load_hprds_event_document(document_node, extra_cleanup_flags)
        } else {
            let (target_node, target_parent) = if let Some(child) = document_node.first_child()
                && child.first_node("Measurement").is_some()
            {
                (child, Some(document_node))
            } else {
                (document_node, None)
            };
            self.load_2006_n42_from_doc(
                target_node,
                target_parent,
                document_node,
                extra_cleanup_flags,
            )
        };

        res.is_ok()
    }

    fn load_hprds_event_document<'a, N: XmlElem<'a>>(
        &mut self,
        document_node: N,
        extra_cleanup_flags: u32,
    ) -> crate::Result<()> {
        let Some(child_node) = document_node.first_node("N42InstrumentData") else {
            return Err(crate::SpecUtilsError::SpecFile(
                "Unrecognized N42 file structure".to_owned(),
            ));
        };

        self.load_2006_n42_from_doc(
            child_node,
            Some(document_node),
            document_node,
            extra_cleanup_flags,
        )?;

        let hprds = document_node
            .first_node("ThisDataFormat")
            .is_some_and(|n| icontains(trim_xml_ws(n.value()), "HPRDS"));

        if !hprds {
            return Ok(());
        }

        for (tag, prefix) in [
            ("EventCategory", "Event Category "),
            ("EventType", "Event Type "),
            ("EventCode", "Event Code "),
            ("EventNumber", "Event Number "),
        ] {
            if let Some(node) = document_node.first_node(tag) {
                let v = trim_xml_ws(node.value());
                if !v.is_empty() {
                    self.remarks.push(format!("{prefix}{v}"));
                }
            }
        }

        if self.measurements.len() == 2 {
            let mut gamma_idx = None;
            let mut neutron_idx = None;
            for (i, m) in self.measurements.iter().enumerate() {
                if icontains(&m.detector_description, "Gamma") {
                    gamma_idx = Some(i);
                } else if icontains(&m.detector_description, "Neutron") {
                    neutron_idx = Some(i);
                }
            }

            if let (Some(gi), Some(ni)) = (gamma_idx, neutron_idx)
                && gi != ni
                && self.measurements[ni].num_gamma_channels() < 2
            {
                let neut = self.measurements.remove(ni);
                let adj_gi = if ni < gi { gi - 1 } else { gi };
                let gamma = Arc::make_mut(&mut self.measurements[adj_gi]);
                gamma.neutron_counts = neut.neutron_counts.clone();
                gamma.neutron_counts_sum = neut.neutron_counts_sum;
                gamma.neutron_live_time = neut.neutron_live_time;
                gamma.contained_neutron = neut.contained_neutron;

                self.neutron_detector_names.clear();
                self.cleanup_after_load(extra_cleanup_flags)?;
            }
        } else if self.measurements.len() > 10 {
            let mut keeper_samples = BTreeSet::new();
            let mut keepers: Vec<Arc<Measurement>> = Vec::new();

            for m in &self.measurements {
                let mut keep = m.source_type == SourceType::Background;
                for c in &m.remarks {
                    keep |= icontains(c, "count");
                }
                if keep {
                    keeper_samples.insert(m.sample_number);
                    keepers.push(Arc::clone(m));
                }
            }

            self.remarks
                .retain(|r| !icontains(r, "DNDORadiationMeasurement"));

            if keepers.len() > 1 {
                let mut time_to_meas: BTreeMap<TimePoint, Vec<usize>> = BTreeMap::new();
                for (i, m) in keepers.iter_mut().enumerate() {
                    // Matches C++ line 9358-9368 (`send = samples.begin()`, so sample_number = 1)
                    Arc::make_mut(m).sample_number = 1;
                    time_to_meas.entry(m.start_time).or_default().push(i);
                }

                let mut to_remove = vec![false; keepers.len()];
                for indices in time_to_meas.values() {
                    let mut ngamma = 0usize;
                    let mut nneut = 0usize;
                    let mut ngm = 0usize;
                    let mut gamma_i = None;
                    let mut neut_i = None;
                    let mut gm_i = None;

                    for &i in indices {
                        let dn = &keepers[i].detector_name;
                        if iequals_ascii(dn, "gamma") {
                            ngamma += 1;
                            gamma_i = Some(i);
                        } else if iequals_ascii(dn, "neutron") {
                            nneut += 1;
                            neut_i = Some(i);
                        } else if iequals_ascii(dn, "GMTube") {
                            ngm += 1;
                            gm_i = Some(i);
                        }
                    }

                    if ngamma == 1
                        && nneut == 1
                        && let (Some(gi), Some(ni)) = (gamma_i, neut_i)
                        && keepers[ni].gamma_count_sum < 1.0
                        && (!keepers[gi].contained_neutron || keepers[gi].neutron_counts_sum < 1.0)
                    {
                        let n_counts = keepers[ni].neutron_counts.clone();
                        let n_sum = keepers[ni].neutron_counts_sum;
                        let n_lt = keepers[ni].neutron_live_time;
                        let n_contained = keepers[ni].contained_neutron;

                        let g = Arc::make_mut(&mut keepers[gi]);
                        g.neutron_counts = n_counts;
                        g.neutron_counts_sum = n_sum;
                        g.neutron_live_time = n_lt;
                        g.contained_neutron = n_contained;

                        self.neutron_detector_names.clear();
                        to_remove[ni] = true;
                        if ngm == 1
                            && let Some(gmi) = gm_i
                        {
                            to_remove[gmi] = true;
                        }
                    }
                }

                let mut idx = 0usize;
                keepers.retain(|_| {
                    let keep = !to_remove[idx];
                    idx += 1;
                    keep
                });

                self.measurements = keepers;
                self.cleanup_after_load(extra_cleanup_flags)?;
            }
        }

        Ok(())
    }
}
