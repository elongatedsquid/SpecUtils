// C-callable wrappers around the original C++ SpecUtils library for differential testing.
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <cstdlib>
#include <set>
#include <sstream>
#include <string>
#include <vector>

#include "SpecUtils_config.h"
#include "SpecUtils/CubicSpline.h"
#include "SpecUtils/DateTime.h"
#include "SpecUtils/EnergyCalibration.h"
#include "SpecUtils/Filesystem.h"
#include "SpecUtils/ParseUtils.h"
#include "SpecUtils/SerialToDetectorModel.h"
#include "SpecUtils/SpecFile.h"
#include "SpecUtils/SpecFile_location.h"
#include "SpecUtils/StringAlgo.h"
#if( SpecUtils_ENABLE_D3_CHART )
#include "SpecUtils/D3SpectrumExport.h"
#endif
#if( SpecUtils_ENABLE_URI_SPECTRA )
#include "SpecUtils/UriSpectrum.h"
#include "SpecUtils/UriLossySpectrum.h"
#endif

namespace {
char* copy_str(const std::string& s, size_t* out_len) {
  if (out_len) *out_len = s.size();
  char* buf = static_cast<char*>(std::malloc(s.size() + 1));
  if (!buf) return nullptr;
  if (!s.empty()) std::memcpy(buf, s.data(), s.size());
  buf[s.size()] = '\0';
  return buf;
}
} // namespace

extern "C" {

void oracle_free_buf(void* p) {
  std::free(p);
}

int specutils_oracle_ping(void) {
  std::string s = SpecUtils::trim_copy("  42  ");
  return s == "42" ? 42 : -1;
}

// ---- CubicSpline ----
struct OracleSplineNode {
  double x, y, a, b, c;
};

int oracle_create_cubic_spline(
    const float* xs, const float* ys, size_t n,
    int left_bc, double left_val, int right_bc, double right_val,
    OracleSplineNode** out_nodes, size_t* out_n) {
  try {
    std::vector<std::pair<float, float>> data(n);
    for (size_t i = 0; i < n; ++i) data[i] = {xs[i], ys[i]};
    auto nodes = SpecUtils::create_cubic_spline(
        data,
        static_cast<SpecUtils::DerivativeType>(left_bc), left_val,
        static_cast<SpecUtils::DerivativeType>(right_bc), right_val);
    *out_n = nodes.size();
    *out_nodes = static_cast<OracleSplineNode*>(std::malloc(sizeof(OracleSplineNode) * nodes.size()));
    for (size_t i = 0; i < nodes.size(); ++i) {
      (*out_nodes)[i] = {nodes[i].x, nodes[i].y, nodes[i].a, nodes[i].b, nodes[i].c};
    }
    return 0;
  } catch (...) {
    *out_nodes = nullptr;
    *out_n = 0;
    return 1;
  }
}

int oracle_create_dev_pair_spline(
    const float* xs, const float* ys, size_t n, int inverse,
    OracleSplineNode** out_nodes, size_t* out_n) {
  try {
    std::vector<std::pair<float, float>> data(n);
    for (size_t i = 0; i < n; ++i) data[i] = {xs[i], ys[i]};
    auto nodes = inverse
        ? SpecUtils::create_inverse_dev_pairs_cubic_spline(data)
        : SpecUtils::create_cubic_spline_for_dev_pairs(data);
    *out_n = nodes.size();
    *out_nodes = static_cast<OracleSplineNode*>(std::malloc(sizeof(OracleSplineNode) * nodes.size()));
    for (size_t i = 0; i < nodes.size(); ++i) {
      (*out_nodes)[i] = {nodes[i].x, nodes[i].y, nodes[i].a, nodes[i].b, nodes[i].c};
    }
    return 0;
  } catch (...) {
    *out_nodes = nullptr;
    *out_n = 0;
    return 1;
  }
}

double oracle_eval_cubic_spline(double x, const OracleSplineNode* in_nodes, size_t n) {
  std::vector<SpecUtils::CubicSplineNode> nodes(n);
  for (size_t i = 0; i < n; ++i) {
    nodes[i] = {in_nodes[i].x, in_nodes[i].y, in_nodes[i].a, in_nodes[i].b, in_nodes[i].c};
  }
  return SpecUtils::eval_cubic_spline(x, nodes);
}

// ---- StringAlgo ----
char* oracle_trim(const char* s, size_t len, size_t* out_len) {
  std::string str(s, len);
  SpecUtils::trim(str);
  return copy_str(str, out_len);
}

char* oracle_ireplace_all(const char* s, size_t len, const char* pat, const char* rep, size_t* out_len) {
  std::string str(s, len);
  SpecUtils::ireplace_all(str, pat, rep);
  return copy_str(str, out_len);
}

size_t oracle_utf8_str_len(const char* s, size_t len) {
  return SpecUtils::utf8_str_len(s, len);
}

size_t oracle_utf8_str_size_limit(const char* s, size_t len, size_t max_bytes) {
  return SpecUtils::utf8_str_size_limit(s, len + 1, max_bytes);
}

int oracle_valid_utf8(const char* s, size_t len) {
  return SpecUtils::valid_utf8(s, len) ? 1 : 0;
}

int oracle_parse_float(const char* s, size_t len, float* out) {
  return SpecUtils::parse_float(s, len, *out) ? 1 : 0;
}

int oracle_parse_double(const char* s, size_t len, double* out) {
  return SpecUtils::parse_double(s, len, *out) ? 1 : 0;
}

int oracle_parse_int(const char* s, size_t len, int* out) {
  return SpecUtils::parse_int(s, len, *out) ? 1 : 0;
}

int oracle_split_to_floats(const char* s, size_t len, size_t max_res, float** out_arr, size_t* out_n) {
  std::vector<float> res;
  bool ok = SpecUtils::split_to_floats(s, len, res, max_res);
  *out_n = res.size();
  *out_arr = static_cast<float*>(std::malloc(sizeof(float) * res.size()));
  if (!res.empty()) std::memcpy(*out_arr, res.data(), sizeof(float) * res.size());
  return ok ? 1 : 0;
}

int oracle_split_to_floats_delim(const char* s, const char* delims, int cambio_fix, size_t max_res, float** out_arr, size_t* out_n) {
  std::vector<float> res;
  bool ok = SpecUtils::split_to_floats(s, res, delims, cambio_fix != 0, max_res);
  *out_n = res.size();
  *out_arr = static_cast<float*>(std::malloc(sizeof(float) * res.size()));
  if (!res.empty()) std::memcpy(*out_arr, res.data(), sizeof(float) * res.size());
  return ok ? 1 : 0;
}

int oracle_split_to_ints(const char* s, size_t len, int** out_arr, size_t* out_n) {
  std::vector<int> res;
  bool ok = SpecUtils::split_to_ints(s, len, res);
  *out_n = res.size();
  *out_arr = static_cast<int*>(std::malloc(sizeof(int) * res.size()));
  if (!res.empty()) std::memcpy(*out_arr, res.data(), sizeof(int) * res.size());
  return ok ? 1 : 0;
}

char* oracle_print_compact(double val, size_t sig_figs, size_t* out_len) {
  return copy_str(SpecUtils::printCompact(val, sig_figs), out_len);
}

char* oracle_cp1251_to_utf8(const char* s, size_t len, size_t* out_len) {
  return copy_str(SpecUtils::cp1251_to_utf8(std::string(s, len)), out_len);
}

char* oracle_cp1252_to_utf8(const char* s, size_t len, size_t* out_len) {
  return copy_str(SpecUtils::cp1252_to_utf8(std::string(s, len)), out_len);
}

unsigned int oracle_levenshtein(const char* a, size_t alen, const char* b, size_t blen, size_t max_len) {
  return SpecUtils::levenshtein_distance(std::string(a, alen), std::string(b, blen), max_len);
}

char* oracle_sequences_to_brief(const int* vals, size_t n, size_t* out_len) {
  std::set<int> s(vals, vals + n);
  return copy_str(SpecUtils::sequencesToBriefString(s), out_len);
}

// ---- DateTime ----
int64_t oracle_time_from_string(const char* s, size_t len, int endian) {
  auto tp = SpecUtils::time_from_string(
      std::string(s, len),
      static_cast<SpecUtils::DateParseEndianType>(endian));
  return tp.time_since_epoch().count();
}

char* oracle_to_iso_string(int64_t micros, int extended, size_t* out_len) {
  SpecUtils::time_point_t tp{std::chrono::microseconds(micros)};
  std::string s = extended ? SpecUtils::to_extended_iso_string(tp) : SpecUtils::to_iso_string(tp);
  return copy_str(s, out_len);
}

char* oracle_to_common_string(int64_t micros, int twenty_four, size_t* out_len) {
  SpecUtils::time_point_t tp{std::chrono::microseconds(micros)};
  return copy_str(SpecUtils::to_common_string(tp, twenty_four != 0), out_len);
}

char* oracle_to_vax_string(int64_t micros, size_t* out_len) {
  SpecUtils::time_point_t tp{std::chrono::microseconds(micros)};
  return copy_str(SpecUtils::to_vax_string(tp), out_len);
}

float oracle_time_duration_to_sec(const char* s, size_t len) {
  return SpecUtils::time_duration_string_to_seconds(s, len);
}

int oracle_delimited_duration_to_sec(const char* s, size_t len, double* out) {
  try {
    *out = SpecUtils::delimited_duration_string_to_seconds(std::string(s, len));
    return 1;
  } catch (...) {
    return 0;
  }
}

// ---- ParseUtils ----
int oracle_parse_dms(const char* s, size_t len, double* lat, double* lon) {
  return SpecUtils::parse_deg_min_sec_lat_lon(s, len, *lat, *lon) ? 1 : 0;
}

uint32_t oracle_float_to_u32(float v) {
  return SpecUtils::float_to_integral<uint32_t>(v);
}

int32_t oracle_float_to_i32(float v) {
  return SpecUtils::float_to_integral<int32_t>(v);
}

int oracle_sample_num_from_remark(const char* s, size_t len) {
  return SpecUtils::sample_num_from_remark(std::string(s, len));
}

char* oracle_detector_name_from_remark(const char* s, size_t len, size_t* out_len) {
  return copy_str(SpecUtils::detector_name_from_remark(std::string(s, len)), out_len);
}

int oracle_speed_from_remark(const char* s, size_t len, float* out) {
  try {
    *out = SpecUtils::speed_from_remark(std::string(s, len));
    return 1;
  } catch (...) {
    return 0;
  }
}

int oracle_dose_units(const char* s, size_t len, float* out) {
  try {
    *out = SpecUtils::dose_units_usvPerH(s, len);
    return 1;
  } catch (...) {
    return 0;
  }
}

// ---- Filesystem ----
char* oracle_append_path(const char* a, const char* b, size_t* out_len) {
  return copy_str(SpecUtils::append_path(a, b), out_len);
}

char* oracle_filename(const char* p, size_t* out_len) {
  return copy_str(SpecUtils::filename(p), out_len);
}

char* oracle_parent_path(const char* p, size_t* out_len) {
  return copy_str(SpecUtils::parent_path(p), out_len);
}

char* oracle_file_extension(const char* p, size_t* out_len) {
  return copy_str(SpecUtils::file_extension(p), out_len);
}

char* oracle_lexically_normalize_path(const char* p, size_t* out_len) {
  return copy_str(SpecUtils::lexically_normalize_path(p), out_len);
}

char* oracle_fs_relative(const char* from, const char* to, size_t* out_len) {
  return copy_str(SpecUtils::fs_relative(from, to), out_len);
}

// ---- SerialToDetectorModel ----
uint32_t oracle_guess_detective_model(const char* s, size_t len) {
  return static_cast<uint32_t>(
      SerialToDetectorModel::guess_detective_model_from_serial(std::string(s, len)));
}

// ---- EnergyCalibration ----
int oracle_rebin_by_lower_edge(
    const float* orig_e, size_t n_orig_e,
    const float* orig_c, size_t n_orig_c,
    const float* new_e, size_t n_new_e,
    float** out_c, size_t* out_n) {
  try {
    std::vector<float> oe(orig_e, orig_e + n_orig_e);
    std::vector<float> oc(orig_c, orig_c + n_orig_c);
    std::vector<float> ne(new_e, new_e + n_new_e);
    std::vector<float> res;
    SpecUtils::rebin_by_lower_edge(oe, oc, ne, res);
    *out_n = res.size();
    *out_c = static_cast<float*>(std::malloc(sizeof(float) * res.size()));
    if (!res.empty()) std::memcpy(*out_c, res.data(), sizeof(float) * res.size());
    return 0;
  } catch (...) {
    *out_c = nullptr;
    *out_n = 0;
    return 1;
  }
}

int oracle_find_poly_channel(
    double energy, const float* coeffs, size_t ncoef, size_t nchan,
    const float* dev_x, const float* dev_y, size_t ndev, double* out) {
  try {
    std::vector<float> c(coeffs, coeffs + ncoef);
    std::vector<std::pair<float, float>> dp(ndev);
    for (size_t i = 0; i < ndev; ++i) dp[i] = {dev_x[i], dev_y[i]};
    *out = SpecUtils::find_polynomial_channel(energy, c, nchan, dp, 0.001);
    return 0;
  } catch (...) {
    return 1;
  }
}

int oracle_find_frf_channel(
    double energy, const float* coeffs, size_t ncoef, size_t nchan,
    const float* dev_x, const float* dev_y, size_t ndev, double* out) {
  try {
    std::vector<float> c(coeffs, coeffs + ncoef);
    std::vector<std::pair<float, float>> dp(ndev);
    for (size_t i = 0; i < ndev; ++i) dp[i] = {dev_x[i], dev_y[i]};
    *out = SpecUtils::find_fullrangefraction_channel(energy, c, nchan, dp, 0.001);
    return 0;
  } catch (...) {
    return 1;
  }
}

int oracle_fit_poly_cal(
    const float* chs, const float* ens, size_t n, size_t max_orders,
    float** out_c, size_t* out_n) {
  try {
    std::vector<std::pair<float, float>> pts(n);
    for (size_t i = 0; i < n; ++i) pts[i] = {chs[i], ens[i]};
    auto res = SpecUtils::fit_poly_energy_cal_from_points(pts, max_orders);
    *out_n = res.size();
    *out_c = static_cast<float*>(std::malloc(sizeof(float) * res.size()));
    if (!res.empty()) std::memcpy(*out_c, res.data(), sizeof(float) * res.size());
    return 0;
  } catch (...) {
    *out_c = nullptr;
    *out_n = 0;
    return 1;
  }
}

char* oracle_write_calp_poly(
    size_t nchan, const float* coeffs, size_t ncoef,
    const float* dev_x, const float* dev_y, size_t ndev,
    const char* det_name, size_t* out_len) {
  try {
    auto cal = std::make_shared<SpecUtils::EnergyCalibration>();
    std::vector<float> c(coeffs, coeffs + ncoef);
    std::vector<std::pair<float, float>> dp(ndev);
    for (size_t i = 0; i < ndev; ++i) dp[i] = {dev_x[i], dev_y[i]};
    cal->set_polynomial(nchan, c, dp);
    std::ostringstream oss;
    SpecUtils::write_CALp_file(oss, cal, det_name);
    return copy_str(oss.str(), out_len);
  } catch (...) {
    *out_len = 0;
    return nullptr;
  }
}

void oracle_rel_loc_polar_to_cart(float az, float inc, float dist, float* dx, float* dy, float* dz) {
  SpecUtils::RelativeLocation loc;
  loc.from_polar(az, inc, dist);
  *dx = loc.dx();
  *dy = loc.dy();
  *dz = loc.dz();
}

void oracle_rel_loc_cart_to_polar(float dx, float dy, float dz, float* az, float* inc, float* dist) {
  SpecUtils::RelativeLocation loc;
  loc.from_cartesian(dx, dy, dz);
  *az = loc.azimuth();
  *inc = loc.inclination();
  *dist = loc.distance();
}

// ---- SpecFile ----
struct OracleSpecSummary {
  size_t num_measurements;
  float gamma_live_time;
  float gamma_real_time;
  double gamma_count_sum;
  double neutron_counts_sum;
  int detector_type;
  int has_gps;
  double mean_lat;
  double mean_lon;
  int passthrough;
  int lane_number;
  size_t num_samples;
  size_t num_detectors;
  size_t num_gamma_dets;
  size_t num_neutron_dets;
  int has_analysis;
  size_t num_analysis_results;
  size_t num_multimedia;
};

struct OracleMeasSummary {
  int sample_number;
  float live_time;
  float real_time;
  float neutron_live_time;
  float dose_rate;
  double gamma_count_sum;
  double neutron_counts_sum;
  int contained_neutron;
  int source_type;
  int occupied;
  int64_t start_time_us;
  size_t num_gamma_channels;
  uint32_t derived_props;
};

void* oracle_specfile_new(void) {
  return new SpecUtils::SpecFile();
}

void oracle_specfile_free(void* p) {
  delete static_cast<SpecUtils::SpecFile*>(p);
}

int oracle_specfile_load_file(void* p, const char* path, int parser_type, const char* hint) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  return sf->load_file(path, static_cast<SpecUtils::ParserType>(parser_type), hint ? hint : "") ? 1 : 0;
}

int oracle_specfile_load_bytes(void* p, const uint8_t* data, size_t len, int format_id) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  std::string s(reinterpret_cast<const char*>(data), len);
  std::istringstream iss(s, std::ios::binary);
  switch (format_id) {
    case 0: return sf->load_from_txt_or_csv(iss) ? 1 : 0;
    case 1: return sf->load_from_txt_or_csv(iss) ? 1 : 0;
    case 2: return sf->load_from_pcf(iss) ? 1 : 0;
    case 3: return sf->load_from_N42(iss) ? 1 : 0;
    case 4: return sf->load_from_N42(iss) ? 1 : 0;
    case 5: return sf->load_from_chn(iss) ? 1 : 0;
    case 6: return sf->load_from_binary_spc(iss) ? 1 : 0;
    case 7: return sf->load_from_binary_spc(iss) ? 1 : 0;
    case 8: return sf->load_from_iaea_spc(iss) ? 1 : 0;
    case 9: return sf->load_from_binary_exploranium(iss) ? 1 : 0;
    case 10: return sf->load_from_binary_exploranium(iss) ? 1 : 0;
    case 11: return sf->load_from_iaea(iss) ? 1 : 0;
    case 12: return sf->load_from_cnf(iss) ? 1 : 0;
    case 13: return sf->load_from_tka(iss) ? 1 : 0;
    case 14: return sf->load_from_asc(iss) ? 1 : 0;
#if( SpecUtils_ENABLE_URI_SPECTRA )
    case 17: return sf->load_from_uri(iss) ? 1 : 0;
#endif
    default: return 0;
  }
}

char* oracle_specfile_write_bytes(void* p, int save_type, size_t* out_len) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  try {
    std::ostringstream oss(std::ios::binary);
    const auto& samples = sf->sample_numbers();
    const auto& det_vec = sf->detector_numbers();
    std::set<int> dets(det_vec.begin(), det_vec.end());
    sf->write(oss, samples, dets, static_cast<SpecUtils::SaveSpectrumAsType>(save_type));
    return copy_str(oss.str(), out_len);
  } catch (...) {
    if (out_len) *out_len = 0;
    return nullptr;
  }
}

int oracle_specfile_equal_enough(void* a, void* b, char** err_out, size_t* err_len) {
  auto* sa = static_cast<SpecUtils::SpecFile*>(a);
  auto* sb = static_cast<SpecUtils::SpecFile*>(b);
  try {
    SpecUtils::SpecFile::equal_enough(*sa, *sb);
    return 1;
  } catch (const std::exception& e) {
    if (err_out) *err_out = copy_str(e.what(), err_len);
    return 0;
  }
}

void oracle_specfile_summary(void* p, OracleSpecSummary* out) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  out->num_measurements = sf->num_measurements();
  out->gamma_live_time = sf->gamma_live_time();
  out->gamma_real_time = sf->gamma_real_time();
  out->gamma_count_sum = sf->gamma_count_sum();
  out->neutron_counts_sum = sf->neutron_counts_sum();
  out->detector_type = static_cast<int>(sf->detector_type());
  out->has_gps = sf->has_gps_info() ? 1 : 0;
  out->mean_lat = sf->mean_latitude();
  out->mean_lon = sf->mean_longitude();
  out->passthrough = sf->passthrough() ? 1 : 0;
  out->lane_number = sf->lane_number();
  out->num_samples = sf->sample_numbers().size();
  out->num_detectors = sf->detector_names().size();
  out->num_gamma_dets = sf->gamma_detector_names().size();
  out->num_neutron_dets = sf->neutron_detector_names().size();
  auto ana = sf->detectors_analysis();
  out->has_analysis = ana ? 1 : 0;
  out->num_analysis_results = ana ? ana->results_.size() : 0;
  out->num_multimedia = sf->multimedia_data().size();
}

char* oracle_specfile_get_str(void* p, int which, size_t* out_len) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  switch (which) {
    case 0: return copy_str(sf->uuid(), out_len);
    case 1: return copy_str(sf->manufacturer(), out_len);
    case 2: return copy_str(sf->instrument_model(), out_len);
    case 3: return copy_str(sf->instrument_id(), out_len);
    case 4: return copy_str(sf->instrument_type(), out_len);
    case 5: return copy_str(sf->generate_psuedo_uuid(), out_len);
    default: return copy_str("", out_len);
  }
}

int oracle_specfile_meas_summary(void* p, size_t idx, OracleMeasSummary* out) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  if (idx >= sf->num_measurements()) return 0;
  auto m = sf->measurement_at_index(idx);
  out->sample_number = m->sample_number();
  out->live_time = m->live_time();
  out->real_time = m->real_time();
  out->neutron_live_time = m->neutron_live_time();
  out->dose_rate = m->dose_rate();
  out->gamma_count_sum = m->gamma_count_sum();
  out->neutron_counts_sum = m->neutron_counts_sum();
  out->contained_neutron = m->contained_neutron() ? 1 : 0;
  out->source_type = static_cast<int>(m->source_type());
  out->occupied = static_cast<int>(m->occupied());
  out->start_time_us = m->start_time().time_since_epoch().count();
  out->num_gamma_channels = m->num_gamma_channels();
  out->derived_props = m->derived_data_properties();
  return 1;
}

char* oracle_specfile_meas_det_name(void* p, size_t idx, size_t* out_len) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  if (idx >= sf->num_measurements()) return copy_str("", out_len);
  return copy_str(sf->measurement_at_index(idx)->detector_name(), out_len);
}

int oracle_specfile_meas_counts(void* p, size_t idx, float** out_counts, size_t* out_n) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  if (idx >= sf->num_measurements()) return 0;
  auto m = sf->measurement_at_index(idx);
  auto gc = m->gamma_counts();
  if (!gc) { *out_counts = nullptr; *out_n = 0; return 1; }
  *out_n = gc->size();
  *out_counts = static_cast<float*>(std::malloc(sizeof(float) * gc->size()));
  if (*out_counts && !gc->empty()) std::memcpy(*out_counts, gc->data(), sizeof(float) * gc->size());
  return 1;
}

int oracle_specfile_meas_energies(void* p, size_t idx, float** out_energies, size_t* out_n) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  if (idx >= sf->num_measurements()) return 0;
  auto m = sf->measurement_at_index(idx);
  auto ce = m->channel_energies();
  if (!ce) { *out_energies = nullptr; *out_n = 0; return 1; }
  *out_n = ce->size();
  *out_energies = static_cast<float*>(std::malloc(sizeof(float) * ce->size()));
  if (*out_energies && !ce->empty()) std::memcpy(*out_energies, ce->data(), sizeof(float) * ce->size());
  return 1;
}

#if( SpecUtils_ENABLE_D3_CHART )
char* oracle_specfile_write_d3_html(void* p, size_t* out_len) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  std::ostringstream oss(std::ios::binary);
  D3SpectrumExport::D3SpectrumChartOptions opts;
  bool ok = sf->write_d3_html(oss, opts, sf->sample_numbers(), sf->detector_names());
  if (!ok) {
    if (out_len) *out_len = 0;
    return nullptr;
  }
  return copy_str(oss.str(), out_len);
}
#endif

#if( SpecUtils_INJA_TEMPLATES )
char* oracle_specfile_write_template(void* p, const char* tmpl_path, int strip_blocks, size_t* out_len) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  std::ostringstream oss(std::ios::binary);
  bool ok = sf->write_template(oss, tmpl_path, strip_blocks != 0);
  if (!ok) {
    if (out_len) *out_len = 0;
    return nullptr;
  }
  return copy_str(oss.str(), out_len);
}
#endif

#if( SpecUtils_ENABLE_URI_SPECTRA )
char* oracle_specfile_write_uri(void* p, size_t num_uris, uint8_t opts, size_t* out_len) {
  auto* sf = static_cast<SpecUtils::SpecFile*>(p);
  try {
    std::ostringstream oss(std::ios::binary);
    bool ok = sf->write_uri(oss, num_uris, opts);
    if (!ok) {
      if (out_len) *out_len = 0;
      return nullptr;
    }
    return copy_str(oss.str(), out_len);
  } catch (...) {
    if (out_len) *out_len = 0;
    return nullptr;
  }
}
#endif

} // extern "C"
