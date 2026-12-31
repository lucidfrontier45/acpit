# コンポーネント設計: Remote Bridge & Transport (`crates/bridge`, `crates/transport`)

ローカル・WSL・SSH の差異を吸収し、リモート環境へ Bridge バイナリを自動配置・起動して安定した通信を維持する層。

---

## クライアント共通契約

Phase 1c では CLI と Rune UI が同じローカル実装を利用する。UI の Stage / Unstage は
`git_stage` / `git_unstage` に workspace 相対パスのリストを渡す。接続先の切り替えは
購読とタブを破棄し、旧クライアントの `shutdown` 完了後に次のクライアントを開く。
UI は wire ID や host-core の内部ハンドルを保持しない。

transport に [WorkspaceClient と TerminalSession](./04_ui_integration.md) を置く。LocalWorkspaceClient は Arc<HostCore> に直接委譲し、シリアライズしない。ping は seq を返す。shutdown は冪等で、最後の所有者の Drop は停止を要求する。

**Phase 2 の ACP セッション設計**

- ローカルの受信キューは 32 件、送信キューは 8 件。送信は実際に書き込んでから成功を返す。書き込みと送信キュー待ちは各 10 秒。初期化・セッション生成は各 30 秒、プロンプトは 10 分、キャンセル後は 15 秒。異常は Failed または経路切断として扱う。
- CLI の既定は `acpit --workspace . acp`。Ctrl+C は生成停止、/new は再起動、/quit は終了。承認要求ごとに表示されたコードと選択番号を半角スペースで区切って入力する。番号だけの入力・無効な回答・非対話・単発実行では要求をキャンセルする。複数の要求は受信順に表示し、入力中も切断やタイムアウトを監視する。

- CLI と UI は共通の transport セッションを使う。停止中 → 起動中（subscribe_acp → acp_spawn → initialize → session/new）→ 待機中 → 生成中 → 待機中。生成中のみ session/cancel を送り、元の prompt の完了を待つ。新規セッションでは旧セッションの応答を混在させない。
- session/new の cwd はホストが正規化したワークスペースの子プロセス向けパスを使う。プロセスごとに受信者は 1 つ。AcpEvent::Message で応答・通知・承認要求を受け、acp_send で要求・通知・承認結果を送る。承認待ちは要求 ID ごとに保持し、二重応答と自動許可を禁止する。
- 正常な終了通知は AcpEvent::Exited。受信経路の予期しない閉鎖も切断として扱い、待機中の要求を失敗させる。停止中・異常終了時も acp_stop は冪等。再起動時は再購読する。

| 対象 | 配送 | 遅延・終了時の扱い |
|---|---|---|
| FS | 初回購読で起動、broadcast | Lagged または空の paths で全再読込。受信側の Drop で転送タスクを終了しホスト側の購読を解放する |
| PTY | セッション別 bounded mpsc | 順序維持・バックプレッシャー。出力排出後に Exit |
| ACP（Phase 2） | 専用 bounded mpsc | 暗黙に破棄せず、配送不能を呼び出し元に伝える |

セッションの受信先は open が返る前に準備する。close は対象だけを終了・回収し、ハンドルの Drop は停止要求を送る。受信待ちや満杯の出力キューで close / shutdown が永久待機しないようにする。

以下は Phase 3（WSL・Bridge）以降の設計。SSH 運用は Phase 4。

## 1. Remote Bridge バイナリ (`crates/bridge`)

### 役割
- `HostCore` を内包し、`stdin` / `stdout` 経由で `protocol::Frame` をやり取りする極薄ラッパー。
- ターゲット環境（WSL / Linux サーバー）向けに **musl 静的リンク**（`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`）でビルドし、依存ライブラリゼロの単一バイナリとして配布する。

### ゾンビプロセス防止（重要）
SSH 接続が予期せず切断された際、リモート側に Bridge や ACP エージェント・シェルが残り続けるのを防ぐ。
- `stdin` の読み込みループで `EOF`（`Ok(None)`）または読み込みエラーを検知したら、即座にシャットダウン処理へ移行する。
- シャットダウン時は、`HostCore` 管理下のすべての子プロセス（ACP エージェント、全 PTY セッション）をプロセスグループごと Kill してから終了する。

---

## 2. ブートストラップ（自動配置・起動）フロー (`crates/transport`)

SSH / WSL 接続時、ユーザーが手動でリモートにバイナリを置かなくて済むように自動デプロイを行う。

### 手順
1. **環境チェック**:
   `ssh -T <host>` または `wsl.exe -d <distro> --` 経由でワンライナーを実行し、以下を確認する。
   - `uname -sm`（OS / CPU アーキテクチャの判定）
   - `~/.my-editor/bridge/<version>/bridge` の存在確認
2. **バイナリ転送（未配置またはバージョン不一致時）**:
   - ローカル（クライアント同梱またはキャッシュ）の該当アーキテクチャ用バイナリを、`ssh -T <host> "mkdir -p ~/.my-editor/bridge/<ver> && cat > ~/.my-editor/bridge/<ver>/bridge.tmp && chmod +x .../bridge.tmp && mv .../bridge.tmp .../bridge"` の `stdin` に流し込む。
   - **メリット**: リモートサーバーがインターネットに繋がらない閉域網でも動作する。
3. **Bridge 起動 & ハンドシェイク**:
   - `ssh -T <host> "~/.my-editor/bridge/<ver>/bridge --workspace <path>"` で起動（`-T` で SSH 側の PTY 割り当てを必ず無効化する）。
   - `MYACP_BRIDGE_READY v1\n` を検出するまで `stdout` を読み飛ばし、検出後にフレーム通信へ移行する。

---

## 3. `RemoteWorkspaceClient` の送受信ループ設計

1本の `stdio` に大量のターミナル出力と制御系 RPC が混在するため、**Read / Write の完全分離**と**送信優先度制御**を行う。

```text
[UI / WorkspaceClient 呼び出し]
   ├── RPC Request / ACP / TermResize ──▶ [高優先度チャネル (mpsc)] ─┐
   └── TermInput / 大量データ          ──▶ [通常優先度チャネル (mpsc)] ─┴─▶ [Writer Task (biased select!)] ──▶ stdio stdin

stdio stdout → Reader Task
   ├── Response → Pending Map → oneshot
   ├── FsChanged → broadcast
   ├── TermOutput / TermExit → term_id 別 bounded mpsc
   └── AcpMessage / AcpExited → ACP 専用 bounded mpsc
```

- Bridge は TermOpened 応答を当該 ID の最初のイベントより先に送る。Reader は応答処理中に受信先を登録してから open の待機者へハンドルを渡す。短命な子の出力も取り逃さない。
- 単一の受信ループを遅い PTY の送信待ちで止めない。Phase 3 ではセッション別の流量制御を設計し、配送不能時は該当セッションを明示的なエラーで終了する。無制限の退避や黙った破棄はしない。

### 実装の勘所
- **優先度付き書き込み**: `tokio::select! { biased; ... }` を使い、高優先度チャネル（RPC / ACP / 制御）を常に通常優先度チャネル（Terminal 出力等）より先に処理する。制御要求の待ち時間を抑えつつ、通常キューの飢餓も防ぐ。
- **RPC の応答待ち**: リクエスト送信時に `AtomicU64` で `id` を採番し、`DashMap<u64, oneshot::Sender<Result<RpcResponse, RpcError>>>` に登録してから送信する。タイムアウト処理もここでラップする。
- **切断検知**: Reader Task が終了したら、`Pending Map` に残っているすべての `oneshot` に切断エラーを返して UI 側のハングを防ぎ、セッション・ACP の待機者にも Disconnected を伝える。FS 購読を閉じ、UI に切断を通知する。
