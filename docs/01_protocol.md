# コンポーネント設計: Protocol & Codec (`crates/protocol`)

クライアントと Remote Bridge 間の 1 本の `stdio` ストリーム上で、RPC・ACP通信・ターミナル出力・ファイル監視イベントを安全かつ高速に多重化するための仕様。

---

## 1. ハンドシェイク（Phase 3、`stdout` 汚染対策）

SSH や WSL 経由でコマンドを起動した際、リモートの `.bashrc` 等が出力するバナー文字や警告が `stdout` に混入することがある。バイナリフレーム通信を開始する前に、テキスト行のマジックトークンで同期をとる。

1. クライアントが `bridge --workspace <path>` を起動。
2. Bridge は初期化完了後、`stdout` に1行だけ `MYACP_BRIDGE_READY v1\n` を出力して `flush()` する。
3. クライアントは `MYACP_BRIDGE_READY v1\n` を検出するまで `stdout` の行を読み飛ばす（デバッグログには記録する）。
4. マジックトークン検出直後のバイトから、バイナリフレーム通信を開始する。
5. Bridge 自身のログ出力はすべて `stderr` またはログファイルへ逃がし、`stdout` はフレーム専用とする。

---

## 2. フレーミングとシリアライズ

- **フレーミング**: 4バイト長ヘッダ（Big Endian, `u32`）＋ ペイロード
- **シリアライズ**: **MessagePack (`rmp-serde`)**
  - ターミナルの生バイト列や Markdown 内の画像バイナリを Base64 変換なしで高速に運ぶため。
  - `rmp_serde::to_vec_named` を使用し、フィールド名を含めることでバージョン間の後方互換性を確保する。
  - バイト列フィールドには必ず `#[serde(with = "serde_bytes")]` を付与する。
- **上限**: 下表の値は境界を含む（1 MiB = 1,048,576 バイト）。ファイルと diff は Local / Remote 共通。テキストは UTF-8 バイト数で数える。

| 定数 | MiB | 適用対象 |
|---|---:|---|
| MAX_FRAME_SIZE | 32 | 4 バイトのヘッダーを除く、RPC 等の包装を含む MessagePack 全体 |
| MAX_TEXT_SIZE | 16 | テキスト読み書き |
| MAX_BINARY_SIZE | 24 | バイナリ読み込み |
| MAX_GIT_DIFF_SIZE | 8 | staged / unstaged の差分 |

ホストは上限 + 1 バイトまでの読み取り等で超過を検出し、切り詰めず `PayloadTooLarge` を返す。diff は UTF-8 へ変換後のバイト数で数える。フレーム上限は一覧等の集合にも適用し、送信前に検査する。チャンク転送は対象外。

```text
+-----------------------+-----------------------------------+
| Length (4 bytes, BE)  | Payload (MessagePack encoded)     |
+-----------------------+-----------------------------------+
```

---

## 3. メッセージ型定義

### 最上位フレーム (`Frame`)
```rust
#[derive(Debug, Serialize, Deserialize)]
pub enum Frame {
    /// Client -> Bridge: 応答を期待するリクエスト
    Request {
        id: u64,
        req: RpcRequest,
    },
    /// Bridge -> Client: Request に対する応答
    Response {
        id: u64,
        result: Result<RpcResponse, RpcError>,
    },
    /// 双方向: 応答不要なストリーム・通知
    Event(StreamEvent),
}
```

### RPC リクエスト / レスポンス (`RpcRequest` / `RpcResponse`)
| カテゴリ | Request | Response |
|---|---|---|
| **Bridge制御** | `Ping { seq }`, `InitWorkspace { root }` | `Pong { seq }`, `Ok` |
| **File System** | `ListDir { path }`, `ReadTextFile { path }`, `WriteTextFile { path, content }`, `ReadBinaryFile { path }` | `DirEntries(Vec<FileEntry>)`, `TextContent(String)`, `Ok`, `BinaryContent(Vec<u8>)` |
| **Git** | `GitStatus`, `GitDiff { path, staged }`, `GitStage { paths }`, `GitUnstage { paths }`, `GitCommit { message }` | `GitStatus(Vec<GitFileStatus>)`, `GitDiff(String)`, `Ok` |
| **Terminal** | `TermOpen { cols, rows, cwd, cmd }`, `TermResize { term_id, cols, rows }`, `TermClose { term_id }` | `TermOpened { term_id }`, `Ok` |
| **ACP** | `AcpSpawn { command, args, env }`, `AcpStop` | `Ok` |

### 双方向イベント (`StreamEvent`)
```rust
#[derive(Debug, Serialize, Deserialize)]
pub enum StreamEvent {
    // Terminal (双方向)
    TermInput { term_id: String, #[serde(with = "serde_bytes")] data: Vec<u8> },
    TermOutput { term_id: String, #[serde(with = "serde_bytes")] data: Vec<u8> },
    TermExit { term_id: String, code: Option<i32> },

    // File Watcher (Bridge -> Client)
    FsChanged { paths: Vec<String> },

    // ACP (双方向: JSON-RPC 2.0 メッセージを透過的に運ぶ)
    AcpMessage { json: String },
    AcpExited { code: Option<i32> },
}
```

---

## 4. v1 の互換性とエラー

`PROTOCOL_VERSION = 1`。Phase 1a では型・コーデックを検証し、Phase 3 の接続時には非互換バージョンを拒否する。既存の名前・意味は変更しない。追加フィールドは必要に応じて `#[serde(default)]` で欠落を許容し、未知のバリアントはプロトコルエラー。非互換変更時はバージョンを上げる。

`RpcResult<T> = Result<T, RpcError>`。共通の `RpcError { code: ErrorCode, message: String }` を使い、呼び出し元はメッセージを解析せず code で分岐する。

| 分類 | ErrorCode |
|---|---|
| I/O・パス | Io, NotFound, InvalidPath, PermissionDenied |
| 入力・制限 | InvalidArgument, InvalidEncoding, PayloadTooLarge, Conflict |
| 機能・実行 | Git, Terminal, Unsupported, Internal |
| 通信・中断 | Protocol, Timeout, Disconnected, Cancelled |

### コーデック

- `encode_frame` / `write_frame` はサイズ検査の後、長さと本文を書き込む。`read_frame` は本文の確保前に長さを検査する。I/O は Tokio の AsyncRead / AsyncWrite を使う。
- 次のヘッダーの先頭を読む前の EOF のみ `Ok(None)`。ヘッダー途中・本文途中の切断は `UnexpectedEof`。上限超過や不正な MessagePack は `InvalidData`。壊れたフレームの後は読み続けない。
- `BinaryContent` の内側のバイト列にも serde_bytes を適用する。往復だけでなく MessagePack の bin 型を検証する。

### パスとイベント

- 初期化時の root はホスト側の指定。操作対象（PTY の cwd を含む）はルート相対 POSIX パス。`.` はルート。コマンド引数そのものはパス変換しない。検証は [Host Core](./02_host_core.md) に従う。
- `FileEntry { name, path, is_dir, is_symlink, size }`、`GitFileStatus { path, index, worktree, original_path }` のパスも同じ基準。Git の XY は各 char、旧パスは任意。GitDiff の path 省略は workspace 全体。
- `FsChanged { paths: [] }` は変更範囲不明のため全再読込。PTY は同一 ID の出力順を維持し、正常終了時の最後は TermExit。ワイヤー上の ID はクライアントのセッション内に隠す。
- Phase 2 の ACP は既存の AcpSpawn / AcpStop と AcpMessage / AcpExited を使い、外側の v1 ワイヤー型を変更しない。[Transport](./03_bridge_and_transport.md) の専用経路で配信する。

### ACP 内側の通信契約（Phase 2）

- ACP v1、UTF-8 の改行区切り JSON-RPC 2.0。1 行につき単一オブジェクト。本文上限 24 MiB（改行を除く）を読み込み中に検査する。MessagePack の 32 MiB 上限、FS テキストの 16 MiB 上限も独立して適用する。
- 不正 UTF-8 は InvalidEncoding、不正な JSON-RPC は Protocol、上限超過は PayloadTooLarge。起動・購読の重複は Conflict、配送不能は Disconnected、応答期限超過は Timeout。エージェントの JSON-RPC error は同じ ID のまま呼び出し元に返す。
- 双方向の要求 ID は別々に照合する。通知に応答しない。ACP から渡された絶対パスはホスト内で workspace 相対に変換し、通常のパス検証を省略しない。
