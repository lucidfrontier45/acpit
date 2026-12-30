// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Codec and type round-trip tests.

use std::collections::HashMap;
use std::io::ErrorKind;

use crate::{
    ErrorCode, FileEntry, Frame, GitFileStatus, MAX_FRAME_SIZE, PROTOCOL_VERSION, RpcError,
    RpcRequest, RpcResponse, StreamEvent, encode_frame, read_frame, write_frame,
};

fn all_requests() -> Vec<RpcRequest> {
    let mut env = HashMap::new();
    env.insert("KEY".to_string(), "value".to_string());
    vec![
        RpcRequest::Ping { seq: 42 },
        RpcRequest::InitWorkspace {
            root: "/tmp/ws".to_string(),
        },
        RpcRequest::ListDir {
            path: ".".to_string(),
        },
        RpcRequest::ReadTextFile {
            path: "a.txt".to_string(),
        },
        RpcRequest::WriteTextFile {
            path: "a.txt".to_string(),
            content: "hello".to_string(),
        },
        RpcRequest::ReadBinaryFile {
            path: "a.bin".to_string(),
        },
        RpcRequest::GitStatus,
        RpcRequest::GitDiff {
            path: None,
            staged: false,
        },
        RpcRequest::GitDiff {
            path: Some("a.txt".to_string()),
            staged: true,
        },
        RpcRequest::GitStage {
            paths: vec!["a.txt".to_string()],
        },
        RpcRequest::GitUnstage {
            paths: vec!["a.txt".to_string()],
        },
        RpcRequest::GitCommit {
            message: "msg".to_string(),
        },
        RpcRequest::TermOpen {
            cols: 120,
            rows: 40,
            cwd: Some("sub".to_string()),
            cmd: Some(vec![
                "sh".to_string(),
                "-c".to_string(),
                "echo hi".to_string(),
            ]),
        },
        RpcRequest::TermOpen {
            cols: 80,
            rows: 24,
            cwd: None,
            cmd: None,
        },
        RpcRequest::TermResize {
            term_id: "id".to_string(),
            cols: 80,
            rows: 24,
        },
        RpcRequest::TermClose {
            term_id: "id".to_string(),
        },
        RpcRequest::AcpSpawn {
            command: "agent".to_string(),
            args: vec!["--stdio".to_string()],
            env,
        },
        RpcRequest::AcpStop,
    ]
}

fn all_responses() -> Vec<RpcResponse> {
    vec![
        RpcResponse::Pong { seq: 7 },
        RpcResponse::Ok,
        RpcResponse::DirEntries(vec![FileEntry {
            name: "a".to_string(),
            path: "a".to_string(),
            is_dir: true,
            is_symlink: false,
            size: 128,
        }]),
        RpcResponse::TextContent("text".to_string()),
        RpcResponse::BinaryContent(vec![0, 1, 2, 255]),
        RpcResponse::GitStatus(vec![GitFileStatus {
            path: "a.txt".to_string(),
            index: 'M',
            worktree: ' ',
            original_path: Some("b.txt".to_string()),
        }]),
        RpcResponse::GitDiff("diff --git".to_string()),
        RpcResponse::TermOpened {
            term_id: "abc".to_string(),
        },
    ]
}

fn all_events() -> Vec<StreamEvent> {
    vec![
        StreamEvent::TermInput {
            term_id: "t".to_string(),
            data: vec![1, 2, 3],
        },
        StreamEvent::TermOutput {
            term_id: "t".to_string(),
            data: vec![27, 91, 54, 110],
        },
        StreamEvent::TermExit {
            term_id: "t".to_string(),
            code: Some(0),
        },
        StreamEvent::TermExit {
            term_id: "t".to_string(),
            code: None,
        },
        StreamEvent::FsChanged {
            paths: vec!["a".to_string(), "b".to_string()],
        },
        StreamEvent::FsChanged { paths: vec![] },
        StreamEvent::AcpMessage {
            json: "{}".to_string(),
        },
        StreamEvent::AcpExited { code: Some(-1) },
    ]
}

fn all_frames() -> Vec<Frame> {
    let mut frames = Vec::new();
    for (i, req) in all_requests().into_iter().enumerate() {
        frames.push(Frame::Request {
            id: i as u64 + 1,
            req,
        });
    }
    for (i, resp) in all_responses().into_iter().enumerate() {
        frames.push(Frame::Response {
            id: i as u64 + 100,
            result: Ok(resp),
        });
    }
    let error_codes = [
        ErrorCode::Io,
        ErrorCode::NotFound,
        ErrorCode::InvalidPath,
        ErrorCode::PermissionDenied,
        ErrorCode::InvalidArgument,
        ErrorCode::InvalidEncoding,
        ErrorCode::PayloadTooLarge,
        ErrorCode::Conflict,
        ErrorCode::Git,
        ErrorCode::Terminal,
        ErrorCode::Unsupported,
        ErrorCode::Internal,
        ErrorCode::Protocol,
        ErrorCode::Timeout,
        ErrorCode::Disconnected,
        ErrorCode::Cancelled,
    ];
    assert_eq!(error_codes.len(), 16);
    for (i, code) in error_codes.into_iter().enumerate() {
        frames.push(Frame::Response {
            id: i as u64 + 500,
            result: Err(RpcError::new(code, "detail")),
        });
    }
    for event in all_events() {
        frames.push(Frame::Event(event));
    }
    frames
}

#[test]
fn protocol_version_is_one() {
    assert_eq!(PROTOCOL_VERSION, 1);
}

#[test]
fn roundtrip_all_frames() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    for frame in all_frames() {
        let encoded = encode_frame(&frame).expect("encode");
        let mut bytes: &[u8] = &encoded;
        let decoded = runtime
            .block_on(read_frame(&mut bytes))
            .expect("decode")
            .expect("some frame");
        assert_eq!(frame, decoded);
        assert!(bytes.is_empty());
    }
}

fn collect_binaries(value: &rmpv::Value, found: &mut Vec<Vec<u8>>) {
    match value {
        rmpv::Value::Binary(bytes) => found.push(bytes.clone()),
        rmpv::Value::Array(items) => {
            for item in items {
                collect_binaries(item, found);
            }
        }
        rmpv::Value::Map(entries) => {
            for (key, val) in entries {
                collect_binaries(key, found);
                collect_binaries(val, found);
            }
        }
        _ => {}
    }
}

#[test]
fn binary_fields_use_messagepack_bin() {
    let data = vec![0x00, 0x01, 0xfe, 0xff, 0x10];
    let frames = [
        Frame::Response {
            id: 1,
            result: Ok(RpcResponse::BinaryContent(data.clone())),
        },
        Frame::Event(StreamEvent::TermInput {
            term_id: "t".to_string(),
            data: data.clone(),
        }),
        Frame::Event(StreamEvent::TermOutput {
            term_id: "t".to_string(),
            data: data.clone(),
        }),
    ];
    for frame in frames {
        let encoded = encode_frame(&frame).expect("encode");
        let payload = &encoded[4..];
        let value = rmpv::decode::read_value(&mut &payload[..]).expect("rmpv decode");
        let mut found = Vec::new();
        collect_binaries(&value, &mut found);
        assert_eq!(found, vec![data.clone()], "bin value expected in {value:?}");
    }
}

#[test]
fn consecutive_frames_roundtrip() {
    let frames = vec![
        Frame::Request {
            id: 1,
            req: RpcRequest::Ping { seq: 1 },
        },
        Frame::Response {
            id: 1,
            result: Ok(RpcResponse::Pong { seq: 1 }),
        },
        Frame::Event(StreamEvent::FsChanged {
            paths: vec!["x".to_string()],
        }),
    ];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let mut buf = Vec::new();
        for frame in &frames {
            write_frame(&mut buf, frame).await.expect("write");
        }
        let mut reader: &[u8] = &buf;
        for frame in &frames {
            let decoded = read_frame(&mut reader).await.expect("read").expect("frame");
            assert_eq!(frame, &decoded);
        }
        assert!(read_frame(&mut reader).await.expect("eof").is_none());
    });
}

#[test]
fn eof_boundaries_and_truncation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let mut empty: &[u8] = &[];
        assert!(read_frame(&mut empty).await.expect("eof").is_none());

        let frame = Frame::Request {
            id: 9,
            req: RpcRequest::Ping { seq: 3 },
        };
        let encoded = encode_frame(&frame).expect("encode");

        let mut partial_header: &[u8] = &encoded[..2];
        let err = read_frame(&mut partial_header).await.expect_err("err");
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);

        let mut partial_body: &[u8] = &encoded[..encoded.len() - 1];
        let err = read_frame(&mut partial_body).await.expect_err("err");
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
    });
}

#[test]
fn rejects_invalid_msgpack_and_unknown_variants() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let mut invalid = Vec::new();
        invalid.extend_from_slice(&3u32.to_be_bytes());
        invalid.extend_from_slice(&[0xc1, 0xc1, 0xc1]);
        let mut reader: &[u8] = &invalid;
        let err = read_frame(&mut reader).await.expect_err("err");
        assert_eq!(err.kind(), ErrorKind::InvalidData);

        let value = rmpv::Value::Map(vec![(
            rmpv::Value::from("BogusVariant"),
            rmpv::Value::from(1u64),
        )]);
        let mut payload = Vec::new();
        rmpv::encode::write_value(&mut payload, &value).expect("rmpv encode");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&payload);
        let mut reader: &[u8] = &bytes;
        let err = read_frame(&mut reader).await.expect_err("err");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    });
}

#[test]
fn rejects_oversized_header_before_allocation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&((MAX_FRAME_SIZE + 1) as u32).to_be_bytes());
        let mut reader: &[u8] = &bytes;
        let err = read_frame(&mut reader).await.expect_err("err");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    });
}

#[test]
fn frame_size_limit_boundary() {
    let probe_len = 100_000usize;
    let probe = Frame::Event(StreamEvent::TermOutput {
        term_id: String::new(),
        data: vec![0u8; probe_len],
    });
    let base = encode_frame(&probe).expect("encode");
    let overhead = base.len() - 4 - probe_len;

    let exact = Frame::Event(StreamEvent::TermOutput {
        term_id: String::new(),
        data: vec![0u8; MAX_FRAME_SIZE - overhead],
    });
    let encoded = encode_frame(&exact).expect("exact limit must encode");
    assert_eq!(encoded.len() - 4, MAX_FRAME_SIZE);

    let over = Frame::Event(StreamEvent::TermOutput {
        term_id: String::new(),
        data: vec![0u8; MAX_FRAME_SIZE - overhead + 1],
    });
    let err = encode_frame(&over).expect_err("over limit must fail");
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}
