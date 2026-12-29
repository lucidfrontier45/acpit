// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Length-prefixed MessagePack framing.

use std::io::{Error, ErrorKind};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::frame::Frame;
use crate::limits::MAX_FRAME_SIZE;

fn invalid_data(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, message.into())
}

/// Encode a frame into a length-prefixed buffer (4 byte big-endian length + payload).
///
/// The payload size is checked against MAX_FRAME_SIZE before anything is returned.
pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>, Error> {
    let payload = rmp_serde::to_vec_named(frame)
        .map_err(|err| invalid_data(format!("failed to encode frame: {err}")))?;
    if payload.len() > MAX_FRAME_SIZE {
        return Err(invalid_data(format!(
            "frame payload of {} bytes exceeds limit of {} bytes",
            payload.len(),
            MAX_FRAME_SIZE
        )));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| invalid_data("frame payload length exceeds u32"))?;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Encode and write a single frame.
pub async fn write_frame<W>(writer: &mut W, frame: &Frame) -> Result<(), Error>
where
    W: AsyncWrite + Unpin,
{
    let bytes = encode_frame(frame)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Read a single frame.
///
/// Returns Ok(None) only when EOF is reached exactly at a frame boundary. EOF in the
/// middle of a header or payload is reported as ErrorKind::UnexpectedEof. Oversized
/// frames and malformed MessagePack payloads are reported as ErrorKind::InvalidData.
pub async fn read_frame<R>(reader: &mut R) -> Result<Option<Frame>, Error>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < header.len() {
        let n = reader.read(&mut header[filled..]).await?;
        if n == 0 {
            if filled == 0 {
                return Ok(None);
            }
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                "eof while reading frame header",
            ));
        }
        filled += n;
    }

    let len = u32::from_be_bytes(header) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(invalid_data(format!(
            "frame payload of {len} bytes exceeds limit of {MAX_FRAME_SIZE} bytes"
        )));
    }

    let mut payload = vec![0u8; len];
    let mut filled = 0;
    while filled < len {
        let n = reader.read(&mut payload[filled..]).await?;
        if n == 0 {
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                "eof while reading frame payload",
            ));
        }
        filled += n;
    }

    let frame = rmp_serde::from_slice(&payload)
        .map_err(|err| invalid_data(format!("invalid messagepack frame: {err}")))?;
    Ok(Some(frame))
}
