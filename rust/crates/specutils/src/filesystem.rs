// Ported from: SpecUtils/Filesystem.h, src/Filesystem.cpp

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use rand::Rng;

use crate::string_algo::{iends_with, iequals_ascii, split, starts_with};
use crate::{Result, SpecUtilsError};

/// Maximum recursion depth for [`recursive_ls`].
pub const SM_RECURSIVE_LS_MAX_DEPTH: usize = 25;

/// Approximate maximum number of entries returned by listing functions.
pub const SM_LS_MAX_RESULTS: usize = 100_000;

/// Returns the operating system temporary directory (or `"/tmp"` on Unix).
// Ported from: src/Filesystem.cpp:temp_dir
pub fn temp_dir() -> String {
    for var in ["TMPDIR", "TMP", "TEMP", "TEMPDIR"] {
        if let Ok(val) = std::env::var(var)
            && !val.is_empty()
        {
            if is_directory(&val) {
                return val;
            }
            break;
        }
    }
    #[cfg(windows)]
    {
        "C:\\Temp".to_owned()
    }
    #[cfg(not(windows))]
    {
        "/tmp".to_owned()
    }
}

/// Removes a file from the filesystem, returning `true` on success.
// Ported from: src/Filesystem.cpp:remove_file
pub fn remove_file(name: &str) -> bool {
    fs::remove_file(name).is_ok()
}

/// Renames `source` to `destination`, failing if `source` is not a file or `destination` exists.
// Ported from: src/Filesystem.cpp:rename_file
pub fn rename_file(source: &str, destination: &str) -> bool {
    if !is_file(source) || is_file(destination) || is_directory(destination) {
        return false;
    }
    fs::rename(source, destination).is_ok()
}

/// Returns `true` if `name` is an accessible regular file (or symlink to one).
// Ported from: src/Filesystem.cpp:is_file
pub fn is_file(name: &str) -> bool {
    match fs::metadata(name) {
        Ok(meta) => meta.is_file(),
        Err(_) => false,
    }
}

/// Returns `true` if `name` is an accessible directory.
// Ported from: src/Filesystem.cpp:is_directory
pub fn is_directory(name: &str) -> bool {
    match fs::metadata(name) {
        Ok(meta) => meta.is_dir(),
        Err(_) => false,
    }
}

/// Creates a directory. Returns `-1` if it already exists, `1` if created, `0` on error.
// Ported from: src/Filesystem.cpp:create_directory
pub fn create_directory(name: &str) -> i32 {
    if is_directory(name) {
        return -1;
    }
    match fs::create_dir(name) {
        Ok(()) => 1,
        Err(_) => 0,
    }
}

/// Checks whether `name` is a directory that the current process can read, write, and traverse.
// Ported from: src/Filesystem.cpp:can_rw_in_directory
pub fn can_rw_in_directory(name: &str) -> bool {
    if !is_directory(name) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(name) {
            let mode = meta.permissions().mode();
            // Check readable + writable + executable; also confirm read_dir works.
            if (mode & 0o700) == 0o700 && fs::read_dir(name).is_ok() {
                // Verify we can actually check writability without mutating unless needed:
                // check owner/group/other bits loosely, and confirm not read-only.
                return !meta.permissions().readonly();
            }
            if (mode & 0o007) == 0o007 && fs::read_dir(name).is_ok() {
                return true;
            }
            return false;
        }
        false
    }
    #[cfg(not(unix))]
    {
        fs::metadata(name)
            .map(|m| m.is_dir() && !m.permissions().readonly())
            .unwrap_or(false)
    }
}

/// Concatenates path segments with the platform separator (`/` on Unix, `\` on Windows).
// Ported from: src/Filesystem.cpp:append_path
pub fn append_path(base: &str, name: &str) -> String {
    if base.is_empty() || name.is_empty() {
        let mut out = String::with_capacity(base.len() + name.len());
        out.push_str(base);
        out.push_str(name);
        return out;
    }

    #[cfg(windows)]
    {
        const SEP: char = '\\';
        let base_ends = base.ends_with(SEP) || base.ends_with('/');
        let name_starts = name.starts_with(SEP) || name.starts_with('/');
        let mut answer = if !base_ends && !name_starts {
            format!("{base}{SEP}{name}")
        } else if base_ends != name_starts {
            format!("{base}{name}")
        } else {
            format!("{base}{}", &name[1..])
        };
        answer = answer.replace('/', "\\");
        answer
    }

    #[cfg(not(windows))]
    {
        const SEP: char = '/';
        let base_ends = base.ends_with(SEP);
        let name_starts = name.starts_with(SEP);
        if !base_ends && !name_starts {
            format!("{base}{SEP}{name}")
        } else if base_ends != name_starts {
            format!("{base}{name}")
        } else {
            format!("{base}{}", &name[1..])
        }
    }
}

/// Pure-Rust implementation of POSIX `basename(3)` matching glibc `libgen.h`.
fn posix_basename(path: &str) -> &str {
    if path.is_empty() {
        return ".";
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    match trimmed.rfind('/') {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Pure-Rust implementation of POSIX `dirname(3)` matching glibc `libgen.h`.
fn posix_dirname(path: &str) -> &str {
    if path.is_empty() {
        return ".";
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    match trimmed.rfind('/') {
        Some(0) => "/",
        Some(idx) => {
            let parent = trimmed[..idx].trim_end_matches('/');
            if parent.is_empty() { "/" } else { parent }
        }
        None => ".",
    }
}

/// Returns the filename component of `path_and_name` (empty for trailing `/`, `.`, `..`, `/`).
// Ported from: src/Filesystem.cpp:filename
pub fn filename(path_and_name: &str) -> String {
    if path_and_name.is_empty() || path_and_name.ends_with('/') {
        return String::new();
    }
    let bname = posix_basename(path_and_name);
    if bname == ".." || bname == "." {
        return String::new();
    }
    bname.to_owned()
}

/// Returns the parent path of `path`, resolving trailing `..` segments first.
// Ported from: src/Filesystem.cpp:parent_path
pub fn parent_path(path: &str) -> String {
    let mut cur = path.to_owned();
    let mut nparent = 0usize;

    while posix_basename(&cur) == ".." {
        cur = posix_dirname(&cur).to_owned();
        nparent += 1;
    }
    for _ in 0..nparent {
        cur = posix_dirname(&cur).to_owned();
    }

    let mut answer = posix_dirname(&cur).to_owned();
    if answer == path {
        answer.clear();
    }
    if answer == "." && !path.is_empty() && !path.starts_with('.') {
        answer.clear();
    }
    if answer == "." && path.starts_with("..") {
        answer.clear();
    }
    answer
}

/// Returns the extension (including leading `.`) of `path`, or `""` if none.
// Ported from: src/Filesystem.cpp:file_extension
pub fn file_extension(path: &str) -> String {
    let f = filename(path);
    match f.rfind('.') {
        Some(pos) => f[pos..].to_owned(),
        None => String::new(),
    }
}

/// Returns the size of the file in bytes, or `0` if not a file / is a directory.
// Ported from: src/Filesystem.cpp:file_size
pub fn file_size(path: &str) -> usize {
    match fs::metadata(path) {
        Ok(meta) if !meta.is_dir() => meta.len() as usize,
        _ => 0,
    }
}

/// Returns `true` if `path` is an absolute path.
// Ported from: src/Filesystem.cpp:is_absolute_path
pub fn is_absolute_path(path: &str) -> bool {
    #[cfg(windows)]
    {
        Path::new(path).is_absolute()
    }
    #[cfg(not(windows))]
    {
        path.starts_with('/')
    }
}

/// Returns the current working directory as a UTF-8 string, or `""` on error.
// Ported from: src/Filesystem.cpp:get_working_path
pub fn get_working_path() -> String {
    std::env::current_dir()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or_default()
}

/// Generates a unique temporary filename replacing `%` placeholders with random hex digits.
// Ported from: src/Filesystem.cpp:temp_file_name
pub fn temp_file_name(filebasename: &str, directory: &str) -> String {
    let mut base = filebasename.to_owned();
    let num_placeholders = base.bytes().filter(|&b| b == b'%').count();
    if num_placeholders < 8 {
        if !base.is_empty() {
            base.push('_');
        }
        base.push_str("%%%%-%%%%-%%%%-%%%%");
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rng = rand::rng();
    let bytes: Vec<u8> = base
        .into_bytes()
        .into_iter()
        .map(|b| {
            if b == b'%' {
                HEX[rng.random_range(0..16)]
            } else {
                b
            }
        })
        .collect();
    let filled = String::from_utf8(bytes).unwrap_or_default();
    append_path(directory, &filled)
}

/// Converts `path` to a canonical absolute path (must exist). Returns `true` on success.
// Ported from: src/Filesystem.cpp:make_canonical_path
pub fn make_canonical_path(path: &mut String, cwd: &str) -> bool {
    if !is_absolute_path(path) {
        let base = if cwd.is_empty() {
            let cwdtmp = get_working_path();
            if cwdtmp.is_empty() {
                return false;
            }
            cwdtmp
        } else {
            cwd.to_owned()
        };
        *path = append_path(&base, path);
    }

    match fs::canonicalize(&*path) {
        Ok(canon) => match canon.into_os_string().into_string() {
            Ok(s) => {
                *path = s;
                true
            }
            Err(_) => false,
        },
        Err(_) => false,
    }
}

fn is_same_or_parent_dir(dir: &str, path: &str) -> bool {
    starts_with(path, dir)
        && (path.len() == dir.len() || path.as_bytes().get(dir.len()) == Some(&b'/') || dir == "/")
}

fn check_if_symlink_is_to_parent(filepath: &str) -> i32 {
    let Ok(target) = fs::read_link(filepath) else {
        return -1;
    };
    let parent = parent_path(filepath);
    let link_full: PathBuf = if target.is_absolute() {
        target
    } else {
        Path::new(&parent).join(target)
    };
    let (Ok(canon_link), Ok(canon_parent)) =
        (fs::canonicalize(&link_full), fs::canonicalize(&parent))
    else {
        return -1;
    };
    let (Some(ls), Some(ps)) = (canon_link.to_str(), canon_parent.to_str()) else {
        return -1;
    };
    if is_same_or_parent_dir(ls, ps) { 1 } else { 0 }
}

fn recursive_ls_internal<F>(
    sourcedir: &str,
    match_fcn: &Option<F>,
    depth: usize,
    numfiles: usize,
) -> Vec<String>
where
    F: Fn(&str) -> bool,
{
    let mut files = Vec::new();
    if depth >= SM_RECURSIVE_LS_MAX_DEPTH {
        return files;
    }

    let Ok(entries) = fs::read_dir(sourcedir) else {
        return files;
    };

    for entry in entries.flatten() {
        if numfiles + files.len() >= SM_LS_MAX_RESULTS {
            break;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        let full = append_path(sourcedir, &name);
        let Ok(ft) = entry.file_type() else {
            continue;
        };

        let mut is_dir = ft.is_dir();
        if !is_dir && ft.is_symlink() && is_directory(&full) {
            is_dir = check_if_symlink_is_to_parent(&full) == 0;
        }

        let is_reg_file = !is_dir && (ft.is_file() || (ft.is_symlink() && is_file(&full)));

        if is_dir {
            let sub = recursive_ls_internal(&full, match_fcn, depth + 1, files.len() + numfiles);
            files.extend(sub);
        } else if is_reg_file && match_fcn.as_ref().is_none_or(|f| f(&full)) {
            files.push(full);
        }
    }

    files
}

/// Recursively lists files in `sourcedir`, optionally filtered by case-insensitive `ending`.
// Ported from: src/Filesystem.cpp:recursive_ls
pub fn recursive_ls(sourcedir: &str, ending: &str) -> Vec<String> {
    if ending.is_empty() {
        recursive_ls_internal::<fn(&str) -> bool>(sourcedir, &None, 0, 0)
    } else {
        let f = |p: &str| iends_with(p, ending);
        recursive_ls_internal(sourcedir, &Some(f), 0, 0)
    }
}

/// Recursively lists files in `sourcedir` satisfying `match_fcn`.
pub fn recursive_ls_filter<F: Fn(&str) -> bool>(sourcedir: &str, match_fcn: F) -> Vec<String> {
    recursive_ls_internal(sourcedir, &Some(match_fcn), 0, 0)
}

/// Lists files directly inside `sourcedir`, optionally filtered by case-insensitive `ending`.
// Ported from: src/Filesystem.cpp:ls_files_in_directory
pub fn ls_files_in_directory(sourcedir: &str, ending: &str) -> Vec<String> {
    if ending.is_empty() {
        recursive_ls_internal::<fn(&str) -> bool>(
            sourcedir,
            &None,
            SM_RECURSIVE_LS_MAX_DEPTH - 1,
            0,
        )
    } else {
        let f = |p: &str| iends_with(p, ending);
        recursive_ls_internal(sourcedir, &Some(f), SM_RECURSIVE_LS_MAX_DEPTH - 1, 0)
    }
}

/// Lists subdirectories directly inside `src`.
// Ported from: src/Filesystem.cpp:ls_directories_in_directory
pub fn ls_directories_in_directory(src: &str) -> Vec<String> {
    let mut answer = Vec::new();
    let Ok(entries) = fs::read_dir(src) else {
        return answer;
    };

    for entry in entries.flatten() {
        if answer.len() >= SM_LS_MAX_RESULTS {
            break;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        let full = append_path(src, &name);
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let mut is_dir = ft.is_dir();
        if !is_dir && ft.is_symlink() && is_directory(&full) {
            is_dir = check_if_symlink_is_to_parent(&full) == 0;
        }
        if is_dir {
            answer.push(full);
        }
    }

    answer
}

/// Lexically normalizes a path string (resolving `.` and `..`, collapsing slashes, preserving
/// trailing slash) without accessing the filesystem.
// Ported from: src/Filesystem.cpp:lexically_normalize_path
pub fn lexically_normalize_path(input: &str) -> String {
    let isabs = is_absolute_path(input);
    const DELIM: &str = "/";
    const DELIM_BYTE: u8 = b'/';

    let mut components = split(input, DELIM);
    components.retain(|c| c != ".");

    let mut nlead_dotdot = 0usize;
    while let Some(pos) = components.iter().position(|c| c == "..") {
        if pos == 0 {
            if !isabs {
                nlead_dotdot += 1;
            }
            components.remove(0);
        } else {
            components.drain((pos - 1)..=pos);
        }
    }

    let mut answer = String::new();
    for i in 0..nlead_dotdot {
        if i > 0 {
            answer.push_str(DELIM);
        }
        answer.push_str("..");
    }
    for comp in &components {
        if !answer.is_empty() {
            answer.push_str(DELIM);
        }
        answer.push_str(comp);
    }

    let first = input.as_bytes().first().copied().unwrap_or(b' ');
    let last = if input.len() > 1 {
        input.as_bytes()[input.len() - 1]
    } else {
        b' '
    };

    if (first == DELIM_BYTE || first == b'/') && !answer.starts_with(DELIM) {
        answer.insert(0, '/');
    }
    if (last == DELIM_BYTE || last == b'/') && !answer.ends_with(DELIM) {
        answer.push('/');
    }

    answer
}

/// Computes a relative path from `from_path` to `to_path` without requiring either to exist.
// Ported from: src/Filesystem.cpp:fs_relative
pub fn fs_relative(from_path: &str, to_path: &str) -> String {
    let from_is_abs = is_absolute_path(from_path);
    let to_is_abs = is_absolute_path(to_path);
    let cwd = if !from_is_abs || !to_is_abs {
        get_working_path()
    } else {
        String::new()
    };

    let from_abs = if from_is_abs {
        from_path.to_owned()
    } else {
        append_path(&cwd, from_path)
    };
    let to_abs = if to_is_abs {
        to_path.to_owned()
    } else {
        append_path(&cwd, to_path)
    };

    let from_norm = lexically_normalize_path(&from_abs);
    let to_norm = lexically_normalize_path(&to_abs);

    let from_components = split(&from_norm, "/");
    let to_components = split(&to_norm, "/");

    let mut idx = 0usize;
    while idx < from_components.len()
        && idx < to_components.len()
        && from_components[idx] == to_components[idx]
    {
        idx += 1;
    }

    let mut answer = String::new();
    for comp in &from_components[idx..] {
        if comp != "." {
            answer = append_path(&answer, "..");
        }
    }
    for comp in &to_components[idx..] {
        answer = append_path(&answer, comp);
    }
    answer
}

/// Reads an entire file into a byte vector (capped at 512 MB matching C++ `load_file_data`).
// Ported from: src/Filesystem.cpp:load_file_data
pub fn load_file_data(filename: &str) -> Result<Vec<u8>> {
    let mut file = fs::File::open(filename)
        .map_err(|_| SpecUtilsError::Filesystem(format!("cannot open file {filename}")))?;
    let meta = file.metadata().map_err(|_| {
        SpecUtilsError::Filesystem(format!("cannot determine size of file {filename}"))
    })?;
    let size = meta.len() as usize;
    if size > 512 * 1024 * 1024 {
        return Err(SpecUtilsError::Filesystem(format!(
            "file too large: {filename}"
        )));
    }
    let mut data = Vec::with_capacity(size);
    file.read_to_end(&mut data)?;
    Ok(data)
}

/// Heuristic filter returning `true` if `fullpath` is likely not a spectrum file.
// Ported from: src/Filesystem.cpp:likely_not_spec_file
pub fn likely_not_spec_file(fullpath: &str) -> bool {
    const BAD_EXTS: &[&str] = &[
        ".jpg",
        ".jpeg",
        ".zip",
        ".docx",
        ".png",
        ".pdf",
        ".html",
        ".xtk3d",
        ".xtk",
        ".doc",
        ".An1",
        ".rpt",
        ".ufo",
        ".bmp",
        ".IIF",
        ".xls",
        ".xlsx",
        ".ds_store",
        ".kmz",
        ".msg",
        ".exe",
        ".jp2",
        ".wmv",
        ".pptx",
        ".htm",
        ".ppt",
        ".mht",
        ".ldb",
        ".lis",
        ".zep",
        ".ana",
        ".eft",
        ".clb",
        ".lib",
        ".wav",
        ".gif",
        ".wmf",
        ".log",
        ".vi",
        ".incident",
        ".tiff",
        ".cab",
        ".ANS",
        ".menc",
        ".tif",
        ".psd",
        ".mdb",
        ".drill",
        ".lnk",
        ".mov",
        ".rtf",
        ".shx",
        ".dbf",
        ".prj",
        ".sbn",
        ".shb",
        ".inp1",
        ".bat",
        ".xps",
        ".svy",
        ".ini",
        ".2",
        ".mp4",
        ".sql",
        ".gz",
        ".url",
        ".zipx",
        ".001",
        ".002",
        ".003",
        ".html",
        ".sqlite3",
    ];

    let extension = file_extension(fullpath);
    let fname = filename(fullpath);

    for &bad in BAD_EXTS {
        if iequals_ascii(&extension, bad) {
            return true;
        }
    }

    fname.contains("Neutron.n42")
        || fname.contains(".xml.XML")
        || fname.contains("results.xml")
        || fname.contains("Rebin.dat")
        || fname.contains("Detector.dat")
        || iends_with(fullpath, ".html")
        || fname.is_empty()
        || fname.starts_with('.')
        || extension.is_empty()
        || file_size(fullpath) < 100
}
