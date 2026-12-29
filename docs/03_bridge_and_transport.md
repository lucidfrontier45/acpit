# コンポーネント設計: Remote Bridge & Transport (`crates/bridge`, `crates/transport`)

ローカル・WSL・SSH の差異を吸収し、リモート環境へ Bridge バイナリを自動配置・起動して安定した通信を維持する層。

---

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
                                                                                                                  
[UI (broadcast::Receiver)] ◀── StreamEvent ──┐
[Pending Map (DashMap<u64, oneshot>)] ◀── Response ──┴── [Reader Task] ◀── stdio stdout
```

### 実装の勘所
- **優先度付き書き込み**: `tokio::select! { biased; ... }` を使い、高優先度チャネル（RPC / ACP / 制御）を常に通常優先度チャネル（Terminal 出力等）より先に処理する。これにより、リモートで大量のログが出力されていても、ACP のキャンセルやファイル保存がブロックされない。
- **RPC の応答待ち**: リクエスト送信時に `AtomicU64` で `id` を採番し、`DashMap<u64, oneshot::Sender<Result<RpcResponse, RpcError>>>` に登録してから送信する。タイムアウト処理もここでラップする。
- **切断検知**: Reader Task が終了したら、`Pending Map` に残っているすべての `oneshot` に切断エラーを返して UI 側のハングを防ぎ、UI へ「切断イベント」を通知する。