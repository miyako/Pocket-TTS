//! Streaming WAV writer: PCM16 mono, written to a temporary sibling and renamed on success.

use crate::protocol::{Code, Failure};
use crate::request::PartialFilePolicy;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

pub const BITS: u16 = 16;

pub struct WavSink {
    dest: PathBuf,
    tmp: PathBuf,
    writer: Option<hound::WavWriter<BufWriter<File>>>,
    samples: u64,
}

fn file_error(path: &Path, message: impl Into<String>) -> Failure {
    Failure::new(Code::OutputFileError, message).with("path", path.to_string_lossy().into_owned())
}

/// Convert one canonical `f32` sample to PCM16, clamping out-of-range values.
pub fn to_i16(s: f32) -> i16 {
    if s.is_nan() {
        return 0;
    }
    (s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16
}

impl WavSink {
    /// Prepare `dest`. Nothing at `dest` changes until [`Self::finish`] succeeds.
    pub fn create(
        dest: &Path,
        sample_rate: u32,
        overwrite: bool,
        create_folders: bool,
    ) -> Result<Self, Failure> {
        let name = dest
            .file_name()
            .ok_or_else(|| file_error(dest, "output.file has no file name"))?;
        let parent = dest
            .parent()
            .ok_or_else(|| file_error(dest, "output.file has no parent folder"))?;
        if !parent.is_dir() {
            if !create_folders {
                return Err(file_error(
                    dest,
                    "the output folder does not exist; pass createFolders to create it",
                ));
            }
            std::fs::create_dir_all(parent)
                .map_err(|e| file_error(dest, format!("cannot create the output folder: {e}")))?;
        }
        match std::fs::symlink_metadata(dest) {
            Ok(meta) if meta.is_dir() => return Err(file_error(dest, "output.file is a folder")),
            Ok(_) if !overwrite => {
                return Err(file_error(
                    dest,
                    "output.file exists; pass overwrite to replace it",
                ));
            }
            _ => {}
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let tmp = parent.join(format!(
            ".{}.{}.{nonce}.partial",
            name.to_string_lossy(),
            std::process::id()
        ));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: BITS,
            sample_format: hound::SampleFormat::Int,
        };
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| file_error(dest, format!("cannot create the output file: {e}")))?;
        let writer = hound::WavWriter::new(BufWriter::new(file), spec)
            .map_err(|e| file_error(dest, format!("cannot write the WAV header: {e}")))?;
        Ok(Self {
            dest: dest.to_path_buf(),
            tmp,
            writer: Some(writer),
            samples: 0,
        })
    }

    pub fn write(&mut self, pcm: &[f32]) -> Result<(), Failure> {
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| file_error(&self.dest, "the WAV file is already closed"))?;
        for &s in pcm {
            writer
                .write_sample(to_i16(s))
                .map_err(|e| file_error(&self.dest, format!("cannot write audio: {e}")))?;
        }
        self.samples += pcm.len() as u64;
        Ok(())
    }

    #[cfg(test)]
    pub fn samples(&self) -> u64 {
        self.samples
    }

    fn finalize(&mut self) -> Result<(), Failure> {
        if let Some(writer) = self.writer.take() {
            writer.finalize().map_err(|e| {
                file_error(&self.dest, format!("cannot finalize the WAV file: {e}"))
            })?;
        }
        Ok(())
    }

    /// Finalize the header and atomically move the file into place.
    pub fn finish(mut self) -> Result<PathBuf, Failure> {
        self.finalize()?;
        std::fs::rename(&self.tmp, &self.dest).map_err(|e| {
            file_error(
                &self.dest,
                format!("cannot move the WAV file into place: {e}"),
            )
        })?;
        Ok(self.dest.clone())
    }

    /// End an incomplete job according to `policy`. Returns the destination if a partial
    /// file was kept. The caller's destination is never deleted.
    pub fn abandon(mut self, policy: PartialFilePolicy) -> Option<PathBuf> {
        let finalized = self.finalize().is_ok();
        if policy == PartialFilePolicy::Keep
            && finalized
            && std::fs::rename(&self.tmp, &self.dest).is_ok()
        {
            return Some(self.dest.clone());
        }
        let _ = std::fs::remove_file(&self.tmp);
        None
    }
}

impl Drop for WavSink {
    fn drop(&mut self) {
        // Only an unfinished sink still owns its temporary file.
        if self.writer.is_some() || self.tmp.exists() {
            self.writer.take();
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("phonon-wav-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn writes_a_valid_pcm16_header_and_samples() {
        let d = dir("valid");
        let dest = d.join("speech é.wav");
        let mut sink = WavSink::create(&dest, 24_000, false, false).unwrap();
        let pcm: Vec<f32> = (0..2400).map(|i| (i as f32 / 100.0).sin() * 0.5).collect();
        sink.write(&pcm).unwrap();
        sink.write(&[2.0, -2.0, f32::NAN]).unwrap();
        assert_eq!(sink.samples(), 2403);
        assert!(!dest.exists(), "nothing at the destination before finish");
        sink.finish().unwrap();
        let reader = hound::WavReader::open(&dest).unwrap();
        let spec = reader.spec();
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.bits_per_sample),
            (1, 24_000, 16)
        );
        let got: Vec<i16> = reader.into_samples::<i16>().map(Result::unwrap).collect();
        assert_eq!(got.len(), 2403);
        assert_eq!(
            got[..2400],
            pcm.iter().map(|&s| to_i16(s)).collect::<Vec<_>>()[..]
        );
        assert_eq!(&got[2400..], &[i16::MAX, -i16::MAX, 0]);
        assert_eq!(
            std::fs::read_dir(&d).unwrap().count(),
            1,
            "no temporary file left behind"
        );
    }

    #[test]
    fn respects_overwrite_and_folders() {
        let d = dir("rules");
        let dest = d.join("a.wav");
        std::fs::write(&dest, b"keep").unwrap();
        assert_eq!(
            WavSink::create(&dest, 24_000, false, false)
                .err()
                .unwrap()
                .code,
            Code::OutputFileError
        );
        let nested = d.join("x").join("y").join("b.wav");
        assert_eq!(
            WavSink::create(&nested, 24_000, false, false)
                .err()
                .unwrap()
                .code,
            Code::OutputFileError
        );
        let s = WavSink::create(&nested, 24_000, false, true).unwrap();
        s.finish().unwrap();
        assert!(nested.is_file());
    }

    #[test]
    fn abandon_never_deletes_the_callers_file() {
        let d = dir("abandon");
        let dest = d.join("a.wav");
        std::fs::write(&dest, b"original").unwrap();
        let mut sink = WavSink::create(&dest, 24_000, true, false).unwrap();
        sink.write(&[0.1; 100]).unwrap();
        assert_eq!(sink.abandon(PartialFilePolicy::Delete), None);
        assert_eq!(std::fs::read(&dest).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);

        let mut sink = WavSink::create(&dest, 24_000, true, false).unwrap();
        sink.write(&[0.1; 240]).unwrap();
        assert_eq!(sink.abandon(PartialFilePolicy::Keep), Some(dest.clone()));
        let reader = hound::WavReader::open(&dest).unwrap();
        assert_eq!(reader.len(), 240);
    }

    #[test]
    fn dropping_an_unfinished_sink_removes_its_temporary_file() {
        let d = dir("drop");
        let dest = d.join("a.wav");
        {
            let mut sink = WavSink::create(&dest, 24_000, false, false).unwrap();
            sink.write(&[0.0; 10]).unwrap();
        }
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
    }
}
