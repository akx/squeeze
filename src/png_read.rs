use png::chunk::{ChunkType, IDAT, safe_to_copy};
use std::fmt::Debug;
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone)]
pub struct PngChunk {
    pub chunk_type: ChunkType,
    pub data: Vec<u8>,
    pub before_idat: bool,
}

impl Debug for PngChunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PngChunk {{ type: {:?}, size: {} bytes, before_idat: {} }}",
            self.chunk_type,
            self.data.len(),
            self.before_idat
        )
    }
}

pub fn parse_png_chunks<R: Read + Seek>(reader: &mut R) -> anyhow::Result<Vec<PngChunk>> {
    let mut chunks = Vec::new();
    let mut before_idat = true;

    let mut signature = [0u8; 8];
    reader.read_exact(&mut signature)?;
    if signature != [137, 80, 78, 71, 13, 10, 26, 10] {
        anyhow::bail!("Invalid PNG signature");
    }

    loop {
        let mut length_bytes = [0u8; 4];
        if let Err(e) = reader.read_exact(&mut length_bytes) {
            if matches!(e.kind(), std::io::ErrorKind::UnexpectedEof) {
                break; // End of file reached
            } else {
                anyhow::bail!("Error reading PNG length: {}", e);
            }
        }
        let length = u32::from_be_bytes(length_bytes);

        if length >= (1 << 24) {
            anyhow::bail!("Huge chunk length: {}", length);
        }

        let mut chunk_type = [0u8; 4];
        reader.read_exact(&mut chunk_type)?;
        let chunk_type = ChunkType(chunk_type);

        let will_keep = !matches!(&chunk_type.0, b"IHDR" | b"PLTE" | b"IDAT" | b"IEND")
            && safe_to_copy(chunk_type);

        if will_keep {
            let mut chunk_data = vec![0u8; length as usize];
            reader.read_exact(&mut chunk_data)?;
            chunks.push(PngChunk {
                chunk_type,
                data: chunk_data,
                before_idat,
            });
            //debug!("Kept chunk: {:?}, size: {} bytes", chunk_type, length);
        } else {
            //debug!("Skip chunk: {:?}, size: {} bytes", chunk_type, length);
            reader.seek(SeekFrom::Current(length as i64))?;
        }

        let mut crc = [0u8; 4];
        reader.read_exact(&mut crc)?;

        if chunk_type == IDAT {
            before_idat = false;
        }

        if &chunk_type.0 == b"IEND" {
            break;
        }
    }

    Ok(chunks)
}
