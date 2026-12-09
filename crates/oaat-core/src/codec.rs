use crate::error::OaatError;
use crate::message::Message;
use bytes::{Buf, BytesMut};

const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024; // 16 MB

/// How an HTTP request or response starts. Read as a frame length, any of
/// these is far above `MAX_FRAME_SIZE` (an ASCII capital letter first), so
/// they cannot be mistaken for a real frame.
const HTTP_PREFIXES: &[&[u8; 4]] = &[b"GET ", b"POST", b"HEAD", b"PUT ", b"OPTI", b"DELE", b"PATC", b"CONN", b"HTTP"];

pub struct FrameCodec {
    buf: BytesMut,
}

impl FrameCodec {
    pub fn new() -> Self {
        Self {
            buf: BytesMut::with_capacity(8192),
        }
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn decode_next(&mut self) -> Result<Option<Message>, OaatError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }

        let len = u32::from_be_bytes(self.buf[..4].try_into().unwrap()) as usize;

        if len > MAX_FRAME_SIZE {
            if HTTP_PREFIXES.iter().any(|p| self.buf[..4] == p[..]) {
                return Err(OaatError::HttpOnControlPort);
            }
            return Err(OaatError::MessageTooLarge(len));
        }

        if self.buf.len() < 4 + len {
            return Ok(None);
        }

        self.buf.advance(4);
        let json_bytes = self.buf.split_to(len);
        let msg = Message::decode_json(&json_bytes)?;
        Ok(Some(msg))
    }

    pub fn encode(msg: &Message) -> Vec<u8> {
        msg.encode_framed()
    }
}

impl Default for FrameCodec {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Hello;

    #[test]
    fn codec_feed_and_decode() {
        let msg = Message::Hello(Hello {
            protocol_version: 1,
            controller_id: "ctrl-1".into(),
            controller_name: "Test".into(),
            clock_port: 9742,
            features: vec![],
        });

        let frame = FrameCodec::encode(&msg);
        let mut codec = FrameCodec::new();

        // Feed in two parts to test buffering
        let mid = frame.len() / 2;
        codec.feed(&frame[..mid]);
        assert!(codec.decode_next().unwrap().is_none());

        codec.feed(&frame[mid..]);
        let decoded = codec.decode_next().unwrap().unwrap();
        match decoded {
            Message::Hello(h) => assert_eq!(h.controller_id, "ctrl-1"),
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn codec_multiple_messages() {
        let mut codec = FrameCodec::new();
        for i in 0..5 {
            let msg = Message::Hello(Hello {
                protocol_version: 1,
                controller_id: format!("ctrl-{i}"),
                controller_name: "Test".into(),
                clock_port: 9742,
                features: vec![],
            });
            codec.feed(&FrameCodec::encode(&msg));
        }

        for i in 0..5 {
            let decoded = codec.decode_next().unwrap().unwrap();
            match decoded {
                Message::Hello(h) => assert_eq!(h.controller_id, format!("ctrl-{i}")),
                _ => panic!("wrong variant"),
            }
        }
        assert!(codec.decode_next().unwrap().is_none());
    }

    /// Forum 3217: a browser pointed at the control port (9740) was logged
    /// as "message too large: 1195725856 bytes" (0x47455420 = "GET ").
    #[test]
    fn une_requete_http_est_reconnue_et_non_prise_pour_une_trame_geante() {
        for req in [
            &b"GET / HTTP/1.1\r\nHost: bridge:9740\r\n\r\n"[..],
            b"POST /api/release HTTP/1.1\r\n\r\n",
            b"HEAD / HTTP/1.1\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n\r\n",
        ] {
            let mut codec = FrameCodec::new();
            codec.feed(req);
            let err = codec.decode_next().unwrap_err();
            assert!(
                matches!(err, OaatError::HttpOnControlPort),
                "{:?}: {err}",
                String::from_utf8_lossy(&req[..4])
            );
            assert!(err.to_string().contains("9741"), "{err}");
        }
    }

    /// A genuinely oversized binary frame is still reported as such.
    #[test]
    fn une_trame_binaire_trop_grande_reste_message_too_large() {
        let mut codec = FrameCodec::new();
        codec.feed(&[0x7f, 0, 0, 0, b'{']);
        assert!(matches!(
            codec.decode_next(),
            Err(OaatError::MessageTooLarge(0x7f00_0000))
        ));
    }
}
