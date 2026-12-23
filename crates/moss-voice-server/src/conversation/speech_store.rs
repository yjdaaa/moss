//! 固定话术的合成结果落盘（2026-12-23 用户确认）：同一音色同一句只向云端合成一次，重启、换回旧音色都直接读盘。
//!
//! 只存固定话术清单里的句子，不存任何对话内容；目录可随时整个删除，删了只是下次重新合成。

use std::path::PathBuf;

use moss_voice_providers::Pcm;
use moss_voice_providers::wav::{decode_wav, encode_wav};
use sha2::{Digest, Sha256};

/// 最多保留的句数（每种音色约三十句，每句约 100 KB）；超出时删最早写入的。
const MAX_FILES: usize = 256;

#[derive(Debug, Clone)]
pub struct SpeechStore {
    dir: PathBuf,
}

impl SpeechStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `voice` 见 `Tts::voice_identity`。
    fn path(&self, voice: &str, spoken: &str) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(b"v1\0");
        hash.update(voice.as_bytes());
        hash.update(b"\0");
        hash.update(spoken.as_bytes());
        let name: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join(format!("{name}.wav"))
    }

    /// 读不到、长度对不上或解析失败都按没有处理，由调用方重新合成并覆盖。
    pub fn load(&self, voice: &str, spoken: &str) -> Option<Pcm> {
        let bytes = std::fs::read(self.path(voice, spoken)).ok()?;
        let pcm = decode_wav(&bytes).ok()?;
        // 断电可能留下写了一半的文件；重新编码后逐字节一致才算完整
        (!pcm.samples.is_empty() && encode_wav(&pcm.samples, pcm.sample_rate) == bytes)
            .then_some(pcm)
    }

    /// 先写临时文件再改名，读取方不会看到写了一半的内容。
    pub fn save(&self, voice: &str, spoken: &str, pcm: &Pcm) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let target = self.path(voice, spoken);
        let mut unique = [0u8; 8];
        getrandom::fill(&mut unique).map_err(std::io::Error::other)?;
        let temp = target.with_extension(format!("{:016x}.tmp", u64::from_le_bytes(unique)));
        std::fs::write(&temp, encode_wav(&pcm.samples, pcm.sample_rate))?;
        if let Err(error) = std::fs::rename(&temp, &target) {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        self.prune()
    }

    fn prune(&self) -> std::io::Result<()> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            files.push((entry.metadata()?.modified()?, entry.path()));
        }
        if files.len() > MAX_FILES {
            files.sort();
            for (_, path) in &files[..files.len() - MAX_FILES] {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(value: i16) -> Pcm {
        Pcm {
            samples: vec![value; 100],
            sample_rate: 24_000,
        }
    }

    #[test]
    fn separates_voices_and_treats_damaged_files_as_missing() {
        let temp = tempfile::tempdir().unwrap();
        let store = SpeechStore::new(temp.path().join("phrases"));
        assert!(store.load("甲", "你好").is_none());
        store.save("甲", "你好", &pcm(1)).unwrap();
        store.save("乙", "你好", &pcm(2)).unwrap();
        assert_eq!(store.load("甲", "你好").unwrap().samples[0], 1);
        assert_eq!(store.load("乙", "你好").unwrap().samples[0], 2);

        let path = store.path("甲", "你好");
        let whole = std::fs::read(&path).unwrap();
        for damaged in [&whole[..whole.len() - 20], &whole[..10], b"".as_slice()] {
            std::fs::write(&path, damaged).unwrap();
            assert!(store.load("甲", "你好").is_none());
        }
        store.save("甲", "你好", &pcm(3)).unwrap();
        assert_eq!(store.load("甲", "你好").unwrap().samples[0], 3);
    }

    #[test]
    fn keeps_a_bounded_number_of_files() {
        let temp = tempfile::tempdir().unwrap();
        let store = SpeechStore::new(temp.path().to_owned());
        for index in 0..MAX_FILES + 5 {
            store.save("甲", &index.to_string(), &pcm(1)).unwrap();
        }
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), MAX_FILES);
    }
}
