//! 任意の libaec があれば GRIB2 5.42 の CCSDS を利用する。未導入時は 5.0 を使う。
use super::packing::Simple;
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    path::PathBuf,
    sync::OnceLock,
};

#[repr(C)]
struct Stream {
    next_in: *const u8,
    avail_in: usize,
    total_in: usize,
    next_out: *mut u8,
    avail_out: usize,
    total_out: usize,
    bits_per_sample: u32,
    block_size: u32,
    rsi: u32,
    flags: u32,
    state: *mut c_void,
}
type Encode = unsafe extern "C" fn(*mut Stream) -> i32;
struct Aec {
    _lib: Library,
    encode: Encode,
}
// ecCodes のビルドに AEC がない場合、出力をその環境で読めるよう 5.0/5.4 に戻す。
fn decoder_supports_aec() -> bool {
    static SUPPORT: OnceLock<bool> = OnceLock::new();
    *SUPPORT.get_or_init(|| {
        let name = libloading::library_filename("eccodes");
        let explicit = std::env::var_os("VILOKA_ECCODES_LIB").map(PathBuf::from);
        let mut paths = vec![];
        if let Some(path) = explicit {
            paths.push(path);
        } else {
            paths.push(PathBuf::from(&name));
            #[cfg(target_os = "linux")]
            paths.push("libeccodes.so.0".into());
            #[cfg(target_os = "macos")]
            for prefix in ["/opt/homebrew", "/usr/local"] {
                paths.push(PathBuf::from(prefix).join("opt/eccodes/lib").join(&name));
            }
            if let Some(prefix) = std::env::var_os("CONDA_PREFIX").map(PathBuf::from) {
                paths.push(prefix.join("lib").join(&name));
            }
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
                for root in ["miniforge3", "miniconda3", "anaconda3", "mambaforge"] {
                    paths.push(home.join(root).join("envs/latest/lib").join(&name));
                    paths.push(home.join(root).join("lib").join(&name));
                }
            }
        }
        type Features = unsafe extern "C" fn(*mut c_char, *mut usize, c_int) -> c_int;
        for path in paths {
            // 最初に見つかった ecCodes の機能だけを判定する。
            let Ok(lib) = (unsafe { Library::new(path) }) else {
                continue;
            };
            let Ok(features) = (unsafe { lib.get::<Features>(b"codes_get_features\0") }) else {
                return false;
            };
            let mut buf = [0u8; 4096];
            let mut len = buf.len();
            // C API は書き込み先とその長さを受け取る。
            if unsafe { features(buf.as_mut_ptr().cast(), &mut len, 1) } != 0 {
                return false;
            }
            let Ok(features) = CStr::from_bytes_until_nul(&buf) else {
                return false;
            };
            return features
                .to_str()
                .is_ok_and(|s| s.split_whitespace().any(|f| f == "AEC"));
        }
        false
    })
}

fn library() -> Option<&'static Aec> {
    static LIB: OnceLock<Option<Aec>> = OnceLock::new();
    LIB.get_or_init(|| {
        let name = libloading::library_filename("aec");
        let mut paths = vec![PathBuf::from(&name)];
        #[cfg(target_os = "linux")]
        paths.push("libaec.so.0".into());
        #[cfg(target_os = "macos")]
        {
            paths.push("libaec.0.dylib".into());
            paths.push("/opt/homebrew/opt/libaec/lib/libaec.dylib".into());
            paths.push("/usr/local/opt/libaec/lib/libaec.dylib".into());
        }
        if let Some(p) = std::env::var_os("VILOKA_ECCODES_LIB").map(PathBuf::from)
            && let Some(dir) = p.parent()
        {
            paths.push(dir.join(&name));
        }
        if let Some(p) = std::env::var_os("CONDA_PREFIX").map(PathBuf::from) {
            paths.push(p.join("lib").join(&name));
        }
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            for root in ["miniforge3", "miniconda3", "anaconda3", "mambaforge"] {
                paths.push(home.join(root).join("envs/latest/lib").join(&name));
            }
        }
        for path in paths {
            // 関数ポインターを使う間は Library を保持する。
            let Ok(lib) = (unsafe { Library::new(path) }) else {
                continue;
            };
            let Ok(symbol) = (unsafe { lib.get::<Encode>(b"aec_buffer_encode\0") }) else {
                continue;
            };
            let encode = *symbol;
            return Some(Aec { _lib: lib, encode });
        }
        None
    })
    .as_ref()
}

pub(super) const FLAGS: u8 = 14; // 3-byte storage, MSB first, preprocessing
// 参照区間は4,096標本のまま、ブロックごとの処理を減らす。
pub(super) const BLOCK: u8 = 64;
pub(super) const RSI: u16 = 64;

pub(super) fn encode(p: Simple, values: &[f32], count: usize) -> Option<Vec<u8>> {
    if count < 8192 || p.bits == 0 || !decoder_supports_aec() {
        return None;
    }
    let lib = library()?;
    let code = p.encoder();
    let width = usize::from(p.bits).div_ceil(8);
    let size = count.checked_mul(width)?;
    // 入出力の一時領域を合計 128 MiB 未満に抑える。
    if size > 60 * 1024 * 1024 {
        return None;
    }
    let mut input = Vec::with_capacity(size);
    for x in values.iter().copied().filter(|x| x.is_finite()) {
        let q = code.get(x).to_be_bytes();
        input.extend_from_slice(&q[4 - width..]);
    }
    let mut output = vec![0u8; size.checked_add(size / 8)?.checked_add(4096)?];
    let mut stream = Stream {
        next_in: input.as_ptr(),
        avail_in: input.len(),
        total_in: 0,
        next_out: output.as_mut_ptr(),
        avail_out: output.len(),
        total_out: 0,
        bits_per_sample: u32::from(p.bits),
        block_size: u32::from(BLOCK),
        rsi: u32::from(RSI),
        flags: u32::from(FLAGS),
        state: std::ptr::null_mut(),
    };
    // libaec は入力と出力の範囲内だけを使用し、buffer API が状態を解放する。
    let status = unsafe { (lib.encode)(&mut stream) };
    if status != 0 || stream.total_in != size || stream.total_out > output.len() {
        return None;
    }
    let simple_size = count.checked_mul(usize::from(p.bits))?.div_ceil(8);
    // 小さな削減では、追加の圧縮時間と復号依存に見合わない。
    if stream.total_out.checked_mul(5)? >= simple_size.checked_mul(4)? {
        return None;
    }
    output.truncate(stream.total_out);
    Some(output)
}
