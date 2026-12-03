//! 分卷 zip 的连续读取。
//!
//! 官方把整包切成 `xxx.zip.001`、`xxx.zip.002`……每一卷是同一个 zip 流的片段，
//! 按顺序拼接就是一整个 zip。这里把多卷伪装成一个 `Read + Seek`，直接交给 `zip`。

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::error::{CoreError, Result};

#[derive(Debug)]
pub struct SplitReader {
    files: Vec<File>,
    /// 每卷的起始偏移（前缀和）
    offsets: Vec<u64>,
    sizes: Vec<u64>,
    length: u64,
    position: u64,
}

impl SplitReader {
    pub fn open(parts: &[PathBuf]) -> Result<Self> {
        if parts.is_empty() {
            return Err(CoreError::invalid("分卷列表为空"));
        }
        let mut files = Vec::with_capacity(parts.len());
        let mut sizes = Vec::with_capacity(parts.len());
        let mut offsets = Vec::with_capacity(parts.len());
        let mut cursor = 0u64;
        for part in parts {
            let file = File::open(part)
                .map_err(|err| CoreError::io(format!("打开分卷 {} 失败: {err}", part.display())))?;
            let size = file.metadata()?.len();
            offsets.push(cursor);
            sizes.push(size);
            cursor += size;
            files.push(file);
        }
        Ok(Self {
            files,
            offsets,
            sizes,
            length: cursor,
            position: 0,
        })
    }

    pub fn len(&self) -> u64 {
        self.length
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    fn locate(&self, position: u64) -> usize {
        match self
            .offsets
            .binary_search_by(|offset| offset.cmp(&position))
        {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        }
    }

    fn part_count(&self) -> usize {
        self.files.len()
    }
}

impl Read for SplitReader {
    /// 与 `File` 一致：尽量填满缓冲区，跨卷边界时继续读下一卷。
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.position >= self.length {
            return Ok(0);
        }

        let mut total = 0;
        while total < buffer.len() && self.position < self.length {
            let index = self.locate(self.position);
            let offset_in_part = self.position - self.offsets[index];
            let remaining_in_part = self.sizes[index].saturating_sub(offset_in_part);
            if remaining_in_part == 0 {
                // 正好落在卷边界上，跳到下一卷
                if index + 1 >= self.part_count() {
                    break;
                }
                self.position = self.offsets[index + 1];
                continue;
            }

            let want = (buffer.len() - total).min(remaining_in_part as usize);
            self.files[index].seek(SeekFrom::Start(offset_in_part))?;
            let read = self.files[index].read(&mut buffer[total..total + want])?;
            if read == 0 {
                // 文件比记录的长度短：停止，避免死循环
                break;
            }
            total += read;
            self.position += read as u64;
        }
        Ok(total)
    }
}

impl Seek for SplitReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let base = match target {
            SeekFrom::Start(value) => value as i128,
            SeekFrom::Current(delta) => self.position as i128 + delta as i128,
            SeekFrom::End(delta) => self.length as i128 + delta as i128,
        };
        if base < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek 到文件头之前",
            ));
        }
        self.position = base as u64;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;

    fn build_zip(path: &Path) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options: zip::write::FileOptions<()> = zip::write::FileOptions::default();
        writer.start_file("config.ini", options).unwrap();
        writer
            .write_all(b"[General]\r\ngame_version=9.9.9\r\n")
            .unwrap();
        writer.start_file("bin/payload.bin", options).unwrap();
        let payload: Vec<u8> = (0..70_000u32).map(|value| (value % 251) as u8).collect();
        writer.write_all(&payload).unwrap();
        writer.finish().unwrap();
    }

    fn split_file(path: &Path, parts: usize) -> (tempfile::TempDir, Vec<PathBuf>) {
        let bytes = std::fs::read(path).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let chunk = bytes.len().div_ceil(parts);
        let mut paths = Vec::new();
        for (index, slice) in bytes.chunks(chunk).enumerate() {
            let part = dir.path().join(format!("archive.zip.{:03}", index + 1));
            std::fs::write(&part, slice).unwrap();
            paths.push(part);
        }
        (dir, paths)
    }

    #[test]
    fn reassembles_split_zip_and_reads_entries() {
        let work = tempfile::tempdir().unwrap();
        let zip_path = work.path().join("archive.zip");
        build_zip(&zip_path);
        let (_parts_dir, parts) = split_file(&zip_path, 3);
        assert_eq!(parts.len(), 3, "应被切成 3 卷");

        let reader = SplitReader::open(&parts).unwrap();
        let mut archive = zip::ZipArchive::new(reader).unwrap();
        assert_eq!(archive.len(), 2);
        let mut text = String::new();
        archive
            .by_name("config.ini")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains("9.9.9"));

        let mut payload = Vec::new();
        archive
            .by_name("bin/payload.bin")
            .unwrap()
            .read_to_end(&mut payload)
            .unwrap();
        assert_eq!(payload.len(), 70_000);
        assert_eq!(payload[0], 0);
        assert_eq!(payload[250], 250);
        assert_eq!(payload[251], 0);
    }

    #[test]
    fn seek_is_consistent_with_read() {
        let work = tempfile::tempdir().unwrap();
        let zip_path = work.path().join("archive.zip");
        build_zip(&zip_path);
        let (_dir, parts) = split_file(&zip_path, 4);
        let whole = std::fs::read(&zip_path).unwrap();

        let mut reader = SplitReader::open(&parts).unwrap();
        assert_eq!(reader.len(), whole.len() as u64);

        let middle = whole.len() as u64 / 2;
        for position in [0u64, 1, middle, whole.len() as u64 - 1] {
            reader.seek(SeekFrom::Start(position)).unwrap();
            let mut buffer = [0u8; 16];
            let read = reader.read(&mut buffer).unwrap();
            let expected = (whole.len() as u64 - position).min(16) as usize;
            assert_eq!(read, expected, "位置 {position} 读取长度不符");
            assert_eq!(
                &buffer[..read],
                &whole[position as usize..position as usize + read]
            );
        }

        reader.seek(SeekFrom::End(-1)).unwrap();
        let mut last = [0u8; 4];
        assert_eq!(reader.read(&mut last).unwrap(), 1);
    }

    #[test]
    fn empty_part_list_is_rejected() {
        assert_eq!(SplitReader::open(&[]).unwrap_err().code, "invalid_argument");
    }
}
