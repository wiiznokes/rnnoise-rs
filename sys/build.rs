use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::bail;

fn download_model(dst: &Path, model_name: &str) -> anyhow::Result<()> {
    println!("Downloading {model_name}");

    let url = format!("https://media.xiph.org/rnnoise/models/{model_name}.tar.gz");

    let response = reqwest::blocking::get(&url)?;

    if !response.status().is_success() {
        bail!("download failed: {}", response.status())
    }

    let bytes = response.bytes()?;
    fs::write(dst, &bytes)?;

    Ok(())
}

fn unpack(src: &Path, dst: &Path) -> anyhow::Result<()> {
    let tar_gz = fs::File::open(src)?;
    let decoder = flate2::read::GzDecoder::new(tar_gz);
    let mut archive = tar::Archive::new(decoder);

    archive.unpack(dst)?;

    println!("Model extracted to {}", dst.display());

    Ok(())
}

const LAST_MODEL_VERSION: &str = "0a8755f8e2d834eff6a54714ecc7d75f9932e845df35f8b59bc52a7cfe6e8b37";

fn main() {
    let dst = PathBuf::from(env::var_os("OUT_DIR").unwrap());

    println!("cargo:rerun-if-env-changed=RNNOISE_MODEL_PATH");
    println!("cargo:rerun-if-env-changed=RNNOISE_MODEL");

    let mut cfg = cc::Build::new();

    if cfg!(feature = "runtime-model") {
        cfg.define("USE_WEIGHTS_FILE", None);

        cfg.include("include_runtime_model");
    } else {
        enum Source {
            LocalPath(PathBuf),
            DownloadVersion(String),
        }

        let mut source = None;

        match env::var("RNNOISE_MODEL_PATH") {
            Ok(value) => {
                if !value.ends_with("tar.gz") {
                    panic!("RNNOISE_MODEL_PATH doesn't end with tar.gz");
                }

                let path = PathBuf::from(value);
                if !path.exists() {
                    panic!("RNNOISE_MODEL_PATH value doesn't exist");
                }

                source = Some(Source::LocalPath(path));
            }
            Err(env::VarError::NotPresent) => {}
            Err(err) => {
                panic!("Invalid RNNOISE_MODEL_PATH: {err}");
            }
        };

        if source.is_none() {
            match env::var("RNNOISE_MODEL") {
                Ok(value) => {
                    source = Some(Source::DownloadVersion(value));
                }
                Err(env::VarError::NotPresent) => {}
                Err(err) => {
                    panic!("Invalid RNNOISE_MODEL: {err}");
                }
            };
        }

        if source.is_none() {
            if cfg!(feature = "embed-model") {
                source = Some(Source::LocalPath(
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("models")
                        .join(format!("rnnoise_data-{LAST_MODEL_VERSION}.tar.gz")),
                ))
            }
        }

        if source.is_none() {
            source = Some(Source::DownloadVersion(LAST_MODEL_VERSION.to_string()));
        }

        let source = source.unwrap();

        let model_name = match &source {
            Source::LocalPath(model_path) => model_path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .strip_suffix("tar.gz")
                .unwrap()
                .to_string(),
            Source::DownloadVersion(version) => {
                format!("rnnoise_data-{version}")
            }
        };

        let unpacked_archive_path = dst.join(&model_name);
        let archive_path = dst.join(format!("{model_name}.tar.gz"));

        if !unpacked_archive_path.exists() {
            match source {
                Source::LocalPath(model_path) => {
                    unpack(&model_path, &unpacked_archive_path).unwrap();
                }
                Source::DownloadVersion(model_name) => {
                    download_model(&archive_path, &model_name).unwrap();
                    unpack(&archive_path, &unpacked_archive_path).unwrap();
                }
            }
        }

        cfg.include(unpacked_archive_path.join("src"));
        cfg.file(unpacked_archive_path.join("src/rnnoise_data.c"));
    }

    cfg.include("rnnoise/include");
    cfg.include("rnnoise/src");

    let common_c_files = [
        "denoise.c",
        "rnn.c",
        "pitch.c",
        "kiss_fft.c",
        "celt_lpc.c",
        "nnet.c",
        "nnet_default.c",
        "parse_lpcnet_weights.c",
        "rnnoise_tables.c",
    ];

    for f in common_c_files {
        cfg.file(Path::new("rnnoise/src").join(f));
    }

    cfg.warnings(false);

    cfg.compile("rnnoise");

    let mut builder = bindgen::builder().header("rnnoise/include/rnnoise.h");

    // Make the `FILE` type opaque, so bindgen does not pull other types from the
    // standard library.
    // Then block `FILE`, so bindgen does not emit it.
    // Then define `FILE` explicitly so that it can only be used behind a pointer.
    builder = builder.opaque_type("^FILE$");
    builder = builder.blocklist_type("^FILE$");
    builder = builder.raw_line("pub type FILE = ::std::ffi::c_void;");

    builder = builder.allowlist_function("^rnnoise_.+$");

    let mut file = File::create(dst.join("lib.rs")).unwrap();

    let bindings = builder.generate().unwrap();

    file.write_all(bindings.to_string().as_bytes()).unwrap();
}
