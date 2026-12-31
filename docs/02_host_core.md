# コンポーネント設計: Host Core (`crates/host-core`)

ローカル実行時はクライアントからインプロセスで直接呼ばれ、リモート実行時は `bridge` バイナリ内で動くコア実行エンジン。

---

## 1. モジュール構成

```text
crates/host-core/src/
├── lib.rs          # HostCore 構造体（各マネージャーの統合とイベント発火）
├── paths.rs       # ワークスペース境界とパス変換
├── fs.rs           # ファイル操作 & ファイル監視
├── git.rs          # Git 操作ラッパー
├── terminal.rs     # PTY マネージャー
└── acp.rs          # ACP エージェント起動・JSON-RPC インターセプト
```

---

## 2. ワークスペース境界・FS・Watcher

### パス解決（`paths.rs`）

- `HostCore::new(root)` で既存ディレクトリの正規パスを保持する。FS と PTY の cwd には同じ検証を使う。絶対パス、親参照、ドライブ指定、UNC、バックスラッシュを拒否する（InvalidPath）。
- シンボリックリンク・Windows ジャンクションは解決先がルート自身または配下のときだけ辿る。文字列の前方一致ではなくパス要素で判定する。外部リンクは一覧でリンクとして識別しても、リンク先の走査・読み書き・監視はしない。
- 新規保存は既存の親まで解決し、配下と確認してから不足するディレクトリを作成する。作成後も親を再確認し、壊れたリンクは未作成ファイル扱いしない。これは誤操作対策であり、並行したリンク差し替えや任意のシェル実行を隔離する仕組みではない。

### ファイル操作（`fs.rs`）

- ブロッキング I/O は spawn_blocking へ。list_dir は ignore の深さ 1、ディレクトリ優先で名前順。隠しファイルを除き、Git リポジトリ内では .gitignore を適用する。
- [共通上限](./01_protocol.md) を適用し、非 UTF-8 のテキストは InvalidEncoding。保存は内容のサイズ検査をファイル操作より先に行う。
- 既存の内部リンクはリンク自体でなく解決済みの対象に保存する。対象と同じディレクトリに一時ファイルを排他作成し、全量書き込み、flush、既存の必要な権限・属性の引き継ぎ後に OS 対応のアトミックな置換を行う。失敗時は元ファイルを残し、この呼び出しで作成した一時ファイルだけを清掃する。名前の衝突ではそのファイルに触れず別名で再試行する。Unix では既存ファイルを置き換える間、一時ファイルを umask に関係なく所有者のみの権限で作成し、置換前に既存の権限を適用する。新規ファイルは既定の権限のまま。元ファイルの先行削除や直接上書きには切り替えない。電源断からの復旧やバックアップは対象外。

### ファイル監視

- 最初の subscribe_fs で受信先を登録し、notify + notify-debouncer-mini の起動完了後に返す。起動失敗は呼び出し元に返す。同時購読でも Watcher は一つ。購読者がゼロになっても shutdown までは維持する。
- 100 ms で集約し、相対パスを FsChanged で broadcast する（容量 1024）。.git、node_modules、target の各ディレクトリは通知対象外。バックエンドが対応する場合は監視登録自体も省き、通知の除外と OS の監視負荷削減を区別する。
- 監視のオーバーフローは空の paths、受信側の Lagged も全再読込扱い。削除済みのパスも通知できるよう、存在を前提としない。

## 3. Git Engine（`git.rs`）

- Unstage は Stage と同じ相対パス検証・排他制御を使う。空リストは拒否し、`git --literal-pathspecs reset -- <paths>` で指定範囲の index だけを戻す。初回 commit 前も作業ファイルを残し、workspace 外の index は変更しない。

- Tokio の process::Command で git CLI を直接起動する。ユーザー環境の署名・認証設定を利用し、テスト時のみ隔離する。失敗は Git と診断用 stderr を返す。メッセージは 4096 バイトで文字境界に切り詰める。
- リポジトリルートと workspace の相対位置を取得する。接頭辞は `rev-parse --show-prefix` の出力から改行だけを除いた生バイトとし、先頭・末尾の空白はディレクトリ名の一部として保持する。パスの内外判定は UTF-8 へ変換せずバイト列同士で比較し、ロス変換による別パスとの同値化を防ぐ。workspace を作業ディレクトリとし、`git --literal-pathspecs` と `--` を併用する。パスは相対要素を検証し、削除済みファイルも扱う。ルートに自動拡張しない。
- `status --porcelain=v1 -z -uall -- .` の NUL 区切りをパースする。XY とリネーム時の追加パス（新→旧）を読み、リポジトリ基準から workspace 基準に変換。範囲外の旧パスは公開しない。
- `diff [--cached] -- <path>` は省略時も `-- .` に限定する。出力を上限付きで読み、超過時にはプロセスも回収する。上限は UTF-8 への変換後のバイト数で判定する。`add -- <paths>` は空リストを拒否する。
- commit 前だけリポジトリ全体の index を検査する。例: `git diff --cached --name-only --no-renames --no-relative --ignore-submodules=none --no-ext-diff --no-textconv --no-color -z` を使い、移動元・移動先の両方を判定する。`--no-relative` で `diff.relative`、`--ignore-submodules=none` で `diff.ignoreSubmodules` と `submodule.<name>.ignore` を打ち消し、範囲外の変更や gitlink がユーザー設定で隠れないようにする。外部 diff や textconv に依存しない。範囲外のステージ済み変更があれば Conflict で拒否し、index は変更しない。なければ通常の `git commit -m <msg>`。アプリ内の stage と検査・commit は直列化し、外部 Git プロセスの同時更新までは保証しない。

## 4. PTY Manager（`terminal.rs`）

- portable-pty と UUID v4 の term_id で複数セッションを管理する。open は spawn_blocking で起動し、既定は CommandBuilder::new_default_prog()。cwd は既定で workspace、cmd は実行ファイルと引数。入力は生バイト、リサイズは master.resize。未知の ID は NotFound。
- 出力キューを開始前に確保する。専用 reader とタイマー付き集約処理を分離し、4〜8 ms または 16 KiB で flush する。少量出力直後に read がブロックしても発行できるようにする。bounded mpsc の満杯時は読み取りにバックプレッシャーをかける。停止要求は満杯のキューに依存させない。
- waiter が child.wait() を所有し、close 用の ChildKiller は分離する。ConPTY では master が開いている間は reader の EOF を終了判定に使えない。子終了後も reader を動かしながら master を閉じ、残存データの flush と reader・集約処理の完了を確認する。正常時は最後に一度だけ TermExit を送り、登録を解除する。子の終了通知は一度だけ受信し、close 時に受信済みなら待ち直さない。
- 終了状態（Completed / Closed / TimedOut / ReadFailed）はイベントチャネルを閉じる前に公開する。読み取りエラーは通常の EOF と区別し、TermExit の代わりに Failed を通知する。満杯で Failed を送れない場合も、閉じた後に消費者が ReadFailed の元のエラーや TimedOut を取得できる。状態のないクローズを正常終了として扱わない。
- 固定スリープで排出完了を推定しない。終了処理には期限を設け、排出不能時は強制清掃し Timeout と出力欠落の可能性を伝える。異常終了を正常な EOF に見せない。受信放棄時もブロック中の送信を解除し、子を回収する。
- Windows のカーソル位置問い合わせ（ESC [ 6 n）への応答は消費者の責務。CLI とテスト用に分割入力対応の CursorReportResponder を共有し、ホストが無条件に自動応答することは避ける。

### 終了と診断

shutdown は冪等。要求後は新規操作（FS 読み書き、Git、購読、PTY の open・入力・リサイズ）を Cancelled で拒み、close 系の回収だけを許す。Watcher の停止、管理下の全 PTY の終了・回収、関連タスクの終了を待つ。最終所有者の Drop は停止要求のみをベストエフォートで行う。ライブラリは tracing で終了・タイムアウト・監視エラーを記録し、ファイル内容・PTY 入出力・環境変数を記録しない。

---

## 5. ACP Agent Runner (`acp.rs`、Phase 2)

FS の行指定は 1 起点。terminal/create は引数・環境変数・cwd を既存 PTY Manager に渡す。エージェントごとに最大 16 個の端末を所有し、出力履歴は末尾 1 MiB（指定時は最大 4 MiB）。terminal/output は切り詰めと終了状態を通知する。wait_for_exit は入出力を止めずに待つ。kill 後も release までは結果を参照できる。ConPTY のカーソル位置問い合わせはホストが応答する。出力の読み取り失敗や排出タイムアウトは正常終了と区別し、terminal/output と terminal/wait_for_exit にエラーを返す。

Phase 2 の設計。ACP v1 は公式 Rust SDK 5.10.0 のスキーマ（agent-client-protocol-schema 1.26.1）を利用する。SDK 標準の行読み込みは改行まで無制限に確保し、不正 UTF-8 を置換するため、stdio は Tokio で上限付き・厳密な UTF-8 として扱う。

- 1 workspace に同時に 1 プロセス。既定は command = pi-bolt、args = [--acp]、追加 env は空、cwd は workspace root。引数は配列で渡し、暗黙にシェルを通さない。環境変数の値やプロンプトをログに出さない。
- Unix ではエージェントを専用プロセスグループで起動し、CLI の Ctrl+C を直接受けないようにする。終了時に同じグループの子孫も停止する。
- 逆方向要求への応答は有界送信キューに登録し、実際の書き込み完了を待たず stdout の読み取りを再開する。書き込み失敗は監督タスクが通知する。
- stderr は stdout と別に排出する。停止・購読切断・workspace 終了時には承認待ちと関連 PTY を解放し、子プロセスの終了を回収する。
- pi-bolt 1.12.0 で initialize（protocolVersion 1）、session/new、session/update を確認。loadSession、画像・埋め込みコンテキスト、MCP HTTP、session list/resume/close/delete/fork を広告。これらはクライアント側 FS・terminal の利用や承認要求の保証ではない。
- ホストに委譲された処理には workspace 境界を適用する。エージェント自身の直接操作はこの制限や承認 UI の対象外であり、プロセスのサンドボックスではない。

- **プロセス起動**: 指定されたコマンド・引数・環境変数で ACP エージェントを子プロセス起動し、`stdin` / `stdout`（改行区切り JSON-RPC 2.0）を非同期タスクで監視する。
- **ログインシェル対応**: リモート環境で `PATH` が通らない問題（`nvm`, `cargo` 等）を防ぐため、必要に応じて `bash -lc "<cmd>"` 等でラップできるオプションを持つ。
- **リクエストの振り分け（インターセプト）**:
  エージェントから飛んできた JSON-RPC メッセージを監視し、以下のようにルーティングする。
  1. **Host Core 内完結**: 承認不要な `fs/read_text_file` 等は `fs.rs` で即座に処理してエージェントへレスポンスを返す（クライアントとの RTT を削減）。
  2. **UI 転送**: `session/request_permission`（ファイル書き込み・コマンド実行の許可確認）やチャット出力・ツール実行ステータスは `StreamEvent::AcpMessage` としてクライアントへ転送する。
  3. **Terminal 連携**: エージェントからの `terminal/create` 等のリクエストは `terminal.rs` の PTY Manager と連携させ、実行中の出力を UI の統合ターミナルでも確認できるようにする。
