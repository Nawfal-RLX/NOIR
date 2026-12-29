//! Discord's local IPC framing: `u32 opcode | u32 length | UTF-8 JSON`, both integers little-endian.

use std::io;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

/// Discord's own frames are a few hundred bytes. A bigger one is not Discord, or Discord not working: a
/// length field read off a socket must never decide how much memory is set aside.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub op: u32,
    pub payload: Vec<u8>,
}

impl Frame {
    /// The payload as JSON, if it is.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.payload).ok()
    }
}

pub fn encode(op: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn encode_json(op: u32, value: &Value) -> Vec<u8> {
    // serializing a `Value` cannot fail
    encode(op, &serde_json::to_vec(value).unwrap_or_default())
}

pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Frame> {
    let mut head = [0u8; 8];
    reader.read_exact(&mut head).await?;
    let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame of {len} bytes"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Frame { op, payload })
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    op: u32,
    value: &Value,
) -> io::Result<()> {
    writer.write_all(&encode_json(op, value)).await?;
    writer.flush().await
}

pub async fn write_raw<W: AsyncWrite + Unpin>(
    writer: &mut W,
    op: u32,
    payload: &[u8],
) -> io::Result<()> {
    writer.write_all(&encode(op, payload)).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::duplex;

    #[test]
    fn a_frame_is_two_little_endian_integers_and_the_json() {
        let bytes = encode_json(
            OP_HANDSHAKE,
            &json!({"v":1,"client_id":"1574315785575202906"}),
        );
        assert_eq!(&bytes[0..4], &[0, 0, 0, 0], "the opcode");
        let body = br#"{"client_id":"1574315785575202906","v":1}"#;
        assert_eq!(
            &bytes[4..8],
            &(body.len() as u32).to_le_bytes(),
            "the length"
        );
        assert_eq!(
            &bytes[8..],
            body,
            "the JSON, keys in the order serde_json writes them"
        );
        assert_eq!(&encode(OP_FRAME, b"{}")[..8], &[1, 0, 0, 0, 2, 0, 0, 0]);
    }

    #[tokio::test]
    async fn frames_survive_being_written_and_read_in_pieces() {
        let (mut a, mut b) = duplex(64);
        let whole = encode_json(OP_FRAME, &json!({"cmd":"SET_ACTIVITY","nonce":"x"}));
        let writer = tokio::spawn(async move {
            for chunk in whole.chunks(3) {
                a.write_all(chunk).await.unwrap();
                tokio::task::yield_now().await;
            }
            a
        });
        let frame = read_frame(&mut b).await.unwrap();
        assert_eq!(frame.op, OP_FRAME);
        assert_eq!(frame.json().unwrap()["cmd"], "SET_ACTIVITY");
        drop(writer.await.unwrap());
    }

    #[tokio::test]
    async fn a_length_that_is_too_big_is_refused_before_anything_is_set_aside() {
        let (mut a, mut b) = duplex(64);
        a.write_all(&OP_FRAME.to_le_bytes()).await.unwrap();
        a.write_all(&u32::MAX.to_le_bytes()).await.unwrap();
        let err = read_frame(&mut b).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        // exactly the limit is fine
        let (mut a, mut b) = duplex(MAX_FRAME_BYTES * 2);
        write_raw(&mut a, OP_FRAME, &vec![b' '; MAX_FRAME_BYTES])
            .await
            .unwrap();
        assert_eq!(
            read_frame(&mut b).await.unwrap().payload.len(),
            MAX_FRAME_BYTES
        );
    }

    #[tokio::test]
    async fn a_connection_that_ends_in_the_middle_of_a_frame_is_an_error_not_a_hang() {
        let (mut a, mut b) = duplex(64);
        let bytes = encode_json(OP_FRAME, &json!({"a":1}));
        a.write_all(&bytes[..bytes.len() - 2]).await.unwrap();
        drop(a);
        assert_eq!(
            read_frame(&mut b).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        // and one that ends between frames
        let (a, mut b) = duplex(64);
        drop(a);
        assert_eq!(
            read_frame(&mut b).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn a_payload_that_is_not_json_is_none() {
        assert!(Frame {
            op: OP_FRAME,
            payload: b"not json".to_vec()
        }
        .json()
        .is_none());
    }
}
