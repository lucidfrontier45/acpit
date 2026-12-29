# コンポーネント設計: Host Core (`crates/host-core`)

ローカル実行時はクライアントからインプロセスで直接呼ばれ、リモート実行時は `bridge` バイナリ内で動くコア実行エンジン。

---

## 1. モジュール構成

```text
crates/host-core/src/
├── lib.rs          # HostCore 構造体（各マネージャーの統合とイベント発火）
├── fs.rs           # ファイル操作 & ファイル監視
├── git.rs          # Git 操作ラッパー
├── terminal.rs     # PTY マネージャー
└── acp.rs          # ACP エージェント起動・JSON-RPC インターセプト
```

---

## 2. File System & Watcher (`fs.rs`)
- **ディレクトリ走査**: `ignore` クレート（ripgrep ベース）を使用し、`.gitignore` や隠しファイルを考慮した高速なツリー取得を行う。
- **ファイル読み書き**:
  - テキストファイル: UTF-8 として読み書き。
  - バイナリファイル: Markdown 内の画像（PNG/JPEG/SVG等）表示用に生バイト列を返す。
- **ファイル監視**: `notify`（＋ `notify-debouncer-mini`）を使用。
  - 変更イベントを一定時間（例: 100ms）デバウンスし、変更されたパスのリストを `StreamEvent::FsChanged` として通知する。
  - `.git/` や `node_modules/`、`target/` などの大量変更が発生するディレクトリは監視対象から除外する。

---

## 3. Git Engine (`git.rs`)
- **実装方針**: `libgit2` 等ではなく、実行環境にインストールされている **`git` CLI を子プロセスでラップ**する。
  - **理由**: リモート環境特有の SSH 鍵設定、GPG 署名、`.gitconfig`、credential helper、submodule との互換性トラブルを回避するため。
- **主なコマンド**:
  - `git status --porcelain=v1 -z`: パースしやすく日本語ファイル名でも壊れない出力を取得。
  - `git diff` / `git diff --cached`: 差分テキストを取得。
  - `git add -- <paths>` / `git commit -m <msg>`: ステージングとコミット。

---

## 4. PTY Manager (`terminal.rs`)
- **使用クレート**: `portable-pty`（Windows ConPTY / Linux・macOS PTY 両対応）。
- **セッション管理**: `HashMap<String, PtySession>` で複数のターミナルタブを `term_id`（UUID等）で管理する。
- **出力のバッチング（Coalescing）**:
  - PTY の読み込みスレッドから 1 バイトずつイベントを投げると通信オーバーヘッドが肥大化する。
  - 数ミリ秒（4〜8ms）または 16KB 単位でバッファリングして `StreamEvent::TermOutput` として送出する。
- **リサイズと終了**:
  - `TermResize` を受けたら `master.resize(PtySize { rows, cols, .. })` を呼ぶ。
  - シェル終了時は `StreamEvent::TermExit { term_id, code }` を送信し、マップから削除する。

---

## 5. ACP Agent Runner (`acp.rs`)
- **プロセス起動**: 指定されたコマンド・引数・環境変数で ACP エージェントを子プロセス起動し、`stdin` / `stdout`（改行区切り JSON-RPC 2.0）を非同期タスクで監視する。
- **ログインシェル対応**: リモート環境で `PATH` が通らない問題（`nvm`, `cargo` 等）を防ぐため、必要に応じて `bash -lc "<cmd>"` 等でラップできるオプションを持つ。
- **リクエストの振り分け（インターセプト）**:
  エージェントから飛んできた JSON-RPC メッセージを監視し、以下のようにルーティングする。
  1. **Host Core 内完結**: 承認不要な `fs/read_text_file` 等は `fs.rs` で即座に処理してエージェントへレスポンスを返す（クライアントとの RTT を削減）。
  2. **UI 転送**: `session/request_permission`（ファイル書き込み・コマンド実行の許可確認）やチャット出力・ツール実行ステータスは `StreamEvent::AcpMessage` としてクライアントへ転送する。
  3. **Terminal 連携**: エージェントからの `terminal/create` 等のリクエストは `terminal.rs` の PTY Manager と連携させ、実行中の出力を UI の統合ターミナルでも確認できるようにする。