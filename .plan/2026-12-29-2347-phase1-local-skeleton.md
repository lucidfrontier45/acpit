# Phase 1a: ローカル基盤とヘッドレス CLI

## Goal

ローカルワークスペースを開き、CLI から LocalWorkspaceClient 経由で一覧・読み書き・監視・Git・PTY・ping を利用できるようにする。正常系だけでなく、範囲外操作の拒否、終了時の出力順序とリソース回収をテストと実機スモークで確認する。

## Background
- 現状: 単一パッケージ `acpit`（`src/main.rs` は Hello World、依存なし）。docs/00〜04 が Zed 型 Split Architecture の設計。
- ツールチェーン: rustc 1.101、ホスト `x86_64-pc-windows-gnu`（MSVC なし）、git CLI 2.56、prek フック = `cargo +nightly fmt`。
- Markion 本家（willmove/markion v0.8.3）: bin 専用（lib ターゲットなし）・MIT・約 26.5 万行 + パッチ済み GPUI 0.3.0 を `vendor/` で利用、`mod.rs` 使用、ターミナル機能なし → 取り込みはフォーク移植のみ可能。
- 検証済みの環境事実（スクラッチビルドで確認）:
  - `portable-pty 0.9.0` は `x86_64-pc-windows-gnu` でビルド・ConPTY 動作可。`license = "LicenseRef-MITNC-1.1"` を cargo が受理。
  - portable-pty は `PSEUDOCONSOLE_INHERIT_CURSOR` 付きで ConPTY を作るため、起動直後に `\x1b[6n`（カーソル位置報告の要求）を出し、応答 `\x1b[1;1R` が来るまで子プロセスが先に進まない（無応答だと `cmd /C echo` が永久待機、応答すれば 250ms で終了）。UI のターミナルエミュレータは通常自動応答するが、ヘッドレス消費者（CLI・テスト）には responder が必須。
  - ConPTY の reader は master を drop して `ClosePseudoConsole` するまで EOF にならない。終了検知は `child.wait()` で行い、EOF には依存しない。

上記は計画時の調査結果。Phase 1a は [全体設計](../docs/00_general.md) のローカル部分のみ。Markion の移植と UI は Phase 1b、ACP 実装は Phase 2、Bridge・WSL は Phase 3、SSH・再接続は Phase 4 とする。

## Target layout

```text
Cargo.toml                      # 仮想 workspace
Cargo.lock
crates/
├── protocol/src/              # lib, frame, rpc, event, codec, limits
├── host-core/src/             # lib, paths, fs, git, terminal, acp
├── transport/src/             # lib, client, session, local
└── acpit/src/                 # main, CLI サブコマンド
```

各 crate に Cargo.toml を置く。依存方向は acpit → acpit-transport → acpit-host-core → acpit-protocol。transport も protocol の型を利用する。CLI と将来の UI は transport の API を使い、HostCore を直接操作しない。

## Approach

### 1. Cargo workspace 化

- ルートを仮想マニフェストに変更し、members = ["crates/*"]、resolver = "3" とする。workspace.package に version 0.1.0、edition 2024、rust-version 1.100、authors、license = "LicenseRef-MITNC-1.1" を設定。依存は workspace.dependencies に集約する。
- 既存の src/main.rs は git mv で crates/acpit/src/main.rs へ移す。各 crate の src/tests.rs と src/tests/ は #[cfg(test)] で組み込み、トップレベル tests/ や mod.rs は作らない。全ソースに [AGENTS.md](../AGENTS.md) 指定の2行ヘッダーを付ける。

### 2. acpit-protocol

- [通信仕様](../docs/01_protocol.md) の Frame、RPC 全種、StreamEvent、共通データ型、RpcResult と16種類の ErrorCode を定義する。PROTOCOL_VERSION = 1。フィールド名と意味を維持し、追加フィールドの既定値を考慮する。未知のバリアントはエラー、非互換変更はバージョン更新。
- rmp_serde::to_vec_named、serde_bytes、4 バイト BE 長を使う。encode_frame と非同期 write_frame / read_frame を実装。本文の確保前と送信前に上限確認。境界 EOF のみ Ok(None)、途中切断は UnexpectedEof、不正データ・サイズ超過は InvalidData。
- 上限はフレーム本文 32 MiB、UTF-8 テキスト読み書き 16 MiB、バイナリ読み込み 24 MiB、Git diff 8 MiB。Local / Remote 共通で、業務データの超過は切り詰めず PayloadTooLarge とする。

### 3. acpit-host-core：パス・FS・Watcher

- [Host Core 設計](../docs/02_host_core.md) に従い root を正規化する。操作パスはルート相対 POSIX。絶対パス、親参照、Windows プレフィックス、UNC、バックスラッシュを拒否。内部へのリンク・ジャンクションのみ辿る。PTY の cwd にも適用する。新規保存では存在する親を解決して検証してから不足する親を作成し、再検証する。
- FS のブロッキング処理は spawn_blocking。ignore の深さ 1、隠しファイル除外、Git 内の .gitignore、ディレクトリ優先ソート。読み取りは上限付きとし、非 UTF-8 のテキストは InvalidEncoding。
- 保存は解決済み対象と同じディレクトリの一時ファイルへ書き込み、flush と必要な属性・権限の引き継ぎ後にアトミックに置換する。内部リンク自体を壊さない。失敗時は元ファイルを残し、一時ファイルを清掃する。
- 初回 subscribe_fs で Watcher を一つだけ起動し、準備完了後に返す。notify-debouncer-mini で 100 ms 集約し、.git / node_modules / target を除外。FS 専用 broadcast（容量 1024）を使い、空の paths と Lagged は全再読込。購読者がいなくなっても shutdown まで維持。

### 4. Git Engine

- tokio::process::Command で git CLI を直接実行する。作業ディレクトリを workspace に固定し、--literal-pathspecs と -- を併用する。status --porcelain=v1 -z -uall -- . の XY・リネームを解析し、リポジトリ基準から workspace 相対へ変換する。
- diff [--cached] と add は配下のみ。diff のパス省略時も -- . に限定。commit 前はリポジトリ全体の index を検査し、範囲外のステージ済み変更があれば Conflict。移動元も検査し、外部の変更を勝手に解除しない。アプリ内の stage と commit を直列化する。

### 5. PTY Manager・ACP スタブ

- portable-pty、UUID v4、複数セッションのマップを使用。起動前にセッション専用 bounded mpsc を確保する。既定シェルは CommandBuilder::new_default_prog()。入力、リサイズ、終了を実装する。
- reader と時間集約を分け、4〜8 ms または 16 KiB で出力。満杯時はバックプレッシャーをかけ、停止経路は独立させる。waiter の child.wait() と ChildKiller を分離する。
- 子終了後、ConPTY では reader を動かしたまま master を閉じる。残存データの flush と reader・集約処理の完了を確認し、最終出力後に TermExit を一度だけ送って登録を解除。期限超過は強制清掃し Timeout と出力欠落の可能性を通知する。固定スリープで完了とみなさない。
- 共有 CursorReportResponder は分割された要求にも対応し、CLI・ヘッドレステストだけが使用する。ホストは常時応答しない。ACP は全操作 Unsupported。

### 6. acpit-transport

- [配送設計](../docs/03_bridge_and_transport.md) と [公開 API](../docs/04_ui_integration.md) に従い、async-trait で Arc<dyn WorkspaceClient> を利用可能にする。LocalWorkspaceClient は Arc<HostCore> に委譲し、ping は seq を返す。
- term_open は ID でなく TerminalSession を返す。input / resize / recv / close を提供し、受信中も操作できるようにする。FS と PTY と将来の ACP 専用 bounded mpsc は別経路とする。
- close は対象を回収し、セッション Drop は停止要求。冪等な shutdown は新規起動を停止し、全 PTY の回収と Watcher 停止を待つ。最終所有者の Drop はベストエフォートで停止を要求する。

### 7. ヘッドレス CLI と診断

- clap derive で acpit --workspace <path> に ls [path]、read <path>、write <path> <content>、git status|diff [--staged] [path]|stage <paths…>|commit -m <msg>、term [-- cmd…]、watch、ping を提供する。
- term は stdin 行入力と出力受信を並行し、出力は stdout にそのまま流す。Windows ではカーソル位置要求に応答する。子終了時に stdin 待ちで停止しない。watch は変更を表示する。Ctrl-C やエラーでも shutdown を実行する。
- ライブラリは tracing、CLI は RUST_LOG 対応の tracing-subscriber を stderr に設定。終了・タイムアウト・Watcher エラーを記録し、ファイル内容・PTY 入出力・環境変数を記録しない。

### 8. 自動テスト

プロセス・非同期イベントの待機には期限を設定し、失敗時も子プロセスを清掃する。テストは一時ディレクトリを使用する。

| 対象 | 検証内容 |
|---|---|
| Protocol | 全バリアント往復、bin 表現、連続フレーム、境界・途中 EOF、不正 MessagePack、各上限の直前・一致・超過 |
| FS | ignore、隠しファイル、内部・外部リンク、Windows ジャンクション、親参照、非 UTF-8、上限、新規・既存保存、置換失敗時の原本・属性・一時ファイル |
| Git | 設定・署名・フックを隔離した git init、追加・変更・削除・移動・未追跡、日本語・特殊文字、stage、両 diff、commit、サブディレクトリと範囲外 index |
| PTY | Windows の cmd.exe /C echo と Unix の sh -c、分割要求、即時終了、大量出力、末尾と Exit 順序、resize、close、未知 ID、満杯・タイムアウト |
| Watcher | 遅延起動、複数購読、変更通知、除外、Lagged・全再読込、停止 |
| Transport | FS・Git 委譲、ping、ACP Unsupported、複数端末の分離、Drop、繰り返し shutdown、受信停止中の回収 |

### 9. CLI 実機スモーク（完了条件）

一時 Git リポジトリを用意し、各コマンドを `cargo run -p acpit -- --workspace <一時ディレクトリ> ...` で確認する。実際の作業リポジトリは変更しない。

- [ ] ping が成功し、ls → write → read で内容が一致する。
- [ ] git status → stage → diff --staged → commit が成功し、期待した変更だけが含まれる。
- [ ] Windows の term -- cmd.exe /C echo marker が marker を出力し、追加入力なしで終了する。
- [ ] watch が別プロセスによる保存を検知し、Ctrl-C で終了する。
- [ ] 対話シェルを Ctrl-C で終了しても管理下の子プロセスが残らない。

### 10. Rust 実装時の検証

ルートから順番に実行し、失敗時は修正して先頭から再開する。今回の文書変更だけでは実行しない。

1. `cargo check -q`
2. `cargo test -q`
3. `cargo clippy -q --fix --allow-dirty`
4. `cargo clippy -q -- -D warnings`
5. `cargo +nightly fmt`

### 11. コミット

検証結果と差分を提示し、ユーザーの明示的な確認後に限り、クレート・文書単位の Conventional Commits で記録する。

## Trade-offs

- UI 移植のビルド課題を基盤から分離する。コーデックは Phase 3 より先に型と境界条件を検証するため Phase 1a で実装する。
- Git CLI は既存環境との互換性を優先する。見えない変更の混入を防ぐため、範囲外の変更がある場合に部分コミットを代行しない。
- FS は再取得できるが PTY・ACP は破棄できないため配送を分ける。遅い受信者による停止には、独立した終了経路と期限で対処する。
- パス検証は誤操作対策でありサンドボックスではない。アトミック置換は直接上書きの破損リスクを減らすが、バックアップや電源断からの復旧は保証しない。

## Scope 外

UI、ACP の実処理、Bridge ハンドシェイク・stdio・自動配置、SSH、raw console、ファイル削除・リネーム専用 API、チャンク転送、ログローテーション、CI・配布、fuzzing・長時間負荷試験は今回実装しない。

## Open questions

なし。レビューの全18項目は合意済み。実装時に検証結果が前提と異なった場合は、該当する設計判断を再確認する。

## Next step

「実装開始」の明示後に手順1から着手する。
