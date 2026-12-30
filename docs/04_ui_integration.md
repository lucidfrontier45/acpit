# コンポーネント設計: UI層統合 (`crates/app` / Markion ベース)

Markion のリッチな Markdown 編集・プレビュー機能を活かしつつ、`WorkspaceClient` トレイト越しにローカル・WSL・SSH のワークスペースを統合する。

---

## Windows GNU での UI ビルド

Rust 1.100+ の `x86_64-pc-windows-gnu` と MinGW に加え、D3D11 シェーダーの
コンパイルに Windows SDK の **fxc.exe** が必要。SDK を自動検出できない場合は、
同じ SDK の `d3dcompiler_47.dll` があるディレクトリ内の実行ファイルを指定する。
Microsoft.Windows.SDK.CPP NuGet パッケージの `c/bin/<SDK バージョン>/x64/` も利用できる。

```powershell
# 自動検出できない場合のみ。パスは手元の SDK に合わせる。
$env:GPUI_FXC_PATH = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\fxc.exe'
cargo run -p acpit-app
# 起動時にフォルダを直接指定する場合
cargo run -p acpit-app -- 'D:\workspace\example'
```

GPUI は Markion v0.8.3 の `vendor/gpui` をリビジョン固定で参照する。
初回取得には GitHub と crates.io への接続が必要。CLI 単体は
`cargo build -p acpit` でビルドでき、シェーダーコンパイラは不要。

## Phase 1b の操作（Windows）

| 操作 | キーまたは手順 |
|---|---|
| フォルダ選択・切り替え | Ctrl+Shift+O または Open folder… |
| サイドバー | Ctrl+Shift+B。Explorer でディレクトリを展開し、ファイルを開く |
| 編集 | Ctrl+S 保存、Ctrl+Z Undo、Ctrl+Y / Ctrl+Shift+Z Redo |
| タブ | Ctrl+Tab で次へ、Ctrl+W で閉じる、Ctrl+1 でエディタへ |
| Git | Git のファイル名で差分、Stage / Unstage で index 操作。メッセージを入力して Commit staged |
| 端末 | Ctrl+J 表示切り替え、Ctrl+Shift+J または + で追加、Ctrl+V 貼り付け、× で終了 |
| 設定 | Ctrl+, または歯車。System / Paper / Ink、エディタフォント、左右・下部パネルのサイズをセッション内で変更 |

テキストファイルは UTF-8。拡張子 md / markdown はソースとプレビューの分割表示。
未保存のタブには ● が付く。閉じる・切り替える・終了するときは、Cancel で編集に戻り
Ctrl+S で保存するか、Discard で破棄する。競合中の保存には明示的な上書き確認が必要。
保存前に元の内容を再確認するが、外部プロセスと原子的な比較・書き込みは行わない。
ツリーには作成・移動・削除操作はない。Git 操作には PATH 上の Git が必要。

Markion の改変箇所は入力・テーマ・アイコン・プレビューに限定している。
配布時は `crates/app/assets/LICENSE.markion` と `LICENSE.lucide`、GPUI と
alacritty_terminal の Apache-2.0 ライセンスなど、各依存の必要な表示を同梱する。

## 1. `WorkspaceClient` トレイトによる疎結合化

UI 層の全コンポーネント（ファイルツリー、Markdown エディタ、Git パネル、ターミナル、ACP チャット）は、`Arc<dyn WorkspaceClient>` のみに依存する。

```rust
#[async_trait]
pub trait WorkspaceClient: Send + Sync {
    async fn ping(&self, seq: u64) -> Result<u64>;
    async fn shutdown(&self) -> Result<()>;
    async fn subscribe_fs(&self) -> Result<broadcast::Receiver<FsChanged>>;

    // File System
    async fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>>;
    async fn read_text_file(&self, path: &str) -> Result<String>;
    async fn write_text_file(&self, path: &str, content: &str) -> Result<()>;
    async fn read_binary_file(&self, path: &str) -> Result<Vec<u8>>;

    // Git
    async fn git_status(&self) -> Result<Vec<GitFileStatus>>;
    async fn git_diff(&self, path: Option<&str>, staged: bool) -> Result<String>;
    async fn git_stage(&self, paths: Vec<String>) -> Result<()>;
    async fn git_unstage(&self, paths: Vec<String>) -> Result<()>;
    async fn git_commit(&self, message: &str) -> Result<()>;

    // Terminal
    async fn term_open(&self, cols: u16, rows: u16, cwd: Option<String>, cmd: Option<Vec<String>>) -> Result<TerminalSession>;

    // ACP（Phase 1a は Unsupported）
    async fn subscribe_acp(&self) -> Result<mpsc::Receiver<AcpEvent>>;
    async fn acp_spawn(&self, command: String, args: Vec<String>, env: HashMap<String, String>) -> Result<()>;
    async fn acp_send(&self, json: String) -> Result<()>;
    async fn acp_stop(&self) -> Result<()>;
}
```

---

上記は transport の公開 API。Result<T> は共通 RpcResult<T>。FsChanged、TerminalEvent、AcpEvent はワイヤーの StreamEvent を用途別に渡す型で、UI は term_id を管理しない。

| TerminalSession の非同期操作 | 契約 |
|---|---|
| input(data: Vec<u8>) | 生バイトを入力 |
| resize(cols: u16, rows: u16) | PTY サイズ変更 |
| recv() → Result<Option<TerminalEvent>> | Output を順に受信し、正常時は Exit の後に None。排出失敗・切断は Err |
| close() | 対象を終了・回収。Drop はベストエフォートの停止要求 |

受信は単一消費者とし、受信待ちの間も入力・リサイズ・停止を行えるようにする。open が返った時点で出力は受信可能。全タブを一つの broadcast から振り分けない。

## 2. 各 UI 機能とリモート対応の勘所

### A. リッチな Markdown Editor / Viewer（Markion ベース）
- **リモート画像の表示**:
  Markdown 内に `![alt](./images/arch.png)` のような相対パス画像がある場合、ローカルのファイルパスとして直接読み込むと SSH/WSL 環境では表示できない。
  - **対策**: 文書から相対パスを解決し、`client.read_binary_file(resolved_path)` で取得する。PNG・JPEG・WebP・GIF は解決後のパスをキーに、文書ごとに合計 64 MiB（デコード前）までキャッシュする。クエリやフラグメントだけが異なる参照は共有し、参照が消えた画像や変更された画像は破棄する。上限超過、絶対パス、範囲外、未対応形式や読み込み失敗は代替表示にする。
- **外部変更の反映**:
  `subscribe_fs()` で購読する。空の paths または Lagged は全再読込とし、未保存の編集を上書きしない。現在開いているファイルが ACP エージェントや外部ツールによって変更された場合、未保存の編集がなければ自動でリロード、未保存編集があれば競合バナーを表示する。

### B. ファイルビューワー & Git 統合
- **遅延読み込み（Lazy Load）**: 大規模リポジトリでも SSH 越しの初回表示を高速にするため、ディレクトリ展開時に `list_dir` を呼ぶ。
- **Git 状態の自動更新**: `FsChanged` イベントをトリガーに（デバウンスして）`git_status` を再取得し、ファイルツリーのバッジや Git パネルを最新化する。

workspace がリポジトリの一部でも表示・操作はその範囲に限る。commit 時に Conflict が返ったら、範囲外のステージ済み変更を確認するよう案内する。

### C. 統合ターミナル UI
- タブごとに term_open でセッションを作る。recv の Output を GPUI 側の alacritty_terminal（WebView なら xterm.js）へ渡し、入力とカーソル位置応答を session.input へ返す。ヘッドレス用 responder と二重応答しない。
- 列数・行数が変化した場合だけ session.resize を呼ぶ。Exit で終了状態を表示する。Timeout 時は出力欠落の可能性を表示する。タブを閉じるときは session.close を呼ぶ。

### D. ACP クライアント UI（Phase 2 以降）
- **チャット & ストリーミング**: `subscribe_acp()` の専用受信先で受け取る AcpMessage の JSON-RPC 通知をパースし、エージェントの思考過程・ツール実行状況・Markdown 形式の回答をリアルタイム描画する。
- **ユーザー承認（Permission）ダイアログ**:
  エージェントから `session/request_permission` が届いたら、対象ファイルや実行コマンド・Diff をモーダル（またはインラインカード）で提示し、ユーザーの「許可 / 拒否」の選択結果を JSON-RPC レスポンスとして `client.acp_send` で返す。

---

## 3. 接続先切り替え（ワークスペーススイッチャー）
- 切り替え・終了時は旧クライアントの shutdown を待ち、Watcher と PTY を残さない。
- Phase 1b ではローカルフォルダのみ。以下は Phase 3 以降の構想。
- 起動時またはコマンドパレットから「ローカルフォルダを開く」「WSL に接続」「SSH ホストに接続」を選択できるようにする。
- 接続先はプロファイル（`~/.config/my-editor/connections.toml` 等）として保存し、接続中はステータスバーに `Local` / `WSL: Ubuntu` / `SSH: dev-server` のように現在の接続先とレイテンシ（`Ping`/`Pong` 結果）を表示する。
