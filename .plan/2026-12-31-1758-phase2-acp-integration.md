# Phase 2 — ACP クライアント統合 実装計画

## 1. Goal

`pi-bolt --acp` をローカルエージェントとして起動し、CLI・Rune UI の双方から対話、ファイル操作、コマンド実行、ユーザー承認を行える汎用 ACP クライアントを実現する。

## 2. Background

Phase 1c までの実装を基盤とする。

| コンポーネント | 現状 | Phase 2 |
|---|---|---|
| protocol | ACP 関連型あり | 必要な契約・エラーの拡張 |
| host-core | Unsupported スタブ | ACP Runner 実装 |
| transport | API 定義・一部スタブ | ローカル ACP 接続 |
| CLI | ACP 未対応 | 対話型 ACP クライアント |
| Rune UI | エディタ・Git・PTY | チャットペイン追加 |

既存の `acp_spawn`、`acp_send`、`acp_stop`、`subscribe_acp` を活用する。
ローカルの pi-bolt は `pi-bolt --acp` と `pi-bolt --mode acp` の両方に対応していることをヘルプで確認済み。

**対象:** 汎用 ACP クライアント、pi-bolt ACP モードでの実機検証、ローカルワークスペース、CLI・Rune UI、ファイル・ターミナル連携、ユーザー承認、ストリーミング・キャンセル・プロセス管理。

**対象外:** WSL・SSH・Remote Bridge（Phase 3 以降）、セッション履歴の永続化、複数エージェントの同時実行、エージェントの自動インストール、pi-bolt 本体の改修。

## 3. Approach

実装を6段階に分割する。各段階で動作確認可能な状態を維持する。

### Phase 2a — ACP 仕様調査・基盤設計

- [ ] 公式 Rust SDK `agent-client-protocol` のバージョン・API・依存関係を調査
- [ ] Tokio・既存 transport・Windows GNU との互換性を確認
- [ ] pi-bolt の ACP ハンドシェイクと対応 capability を実測
- [ ] SDK 採用可否を決定
- [ ] 既存 protocol の ACP 型・エラー・上限を整理
- [ ] エージェント起動設定とセッション状態を定義
- [ ] `docs/01`〜`03` の契約を更新

SDK の採用を優先するが、既存のアーキテクチャを崩してまで導入しない。

**完了条件：** pi-bolt との初期化に成功し、実装方針と通信契約が確定している。

### Phase 2b — ACP Agent Runner

host-core にプロセス管理と ACP 通信を実装する。

- [ ] コマンド・引数・環境変数を指定した子プロセス起動
- [ ] ワークスペースを作業ディレクトリに設定
- [ ] stdin / stdout の非同期 JSON-RPC 通信
- [ ] stderr の独立したログ処理
- [ ] リクエスト ID とレスポンスの対応管理
- [ ] 通知・逆方向リクエストの振り分け
- [ ] 初期化・セッション生成・プロンプト送信
- [ ] ストリーミング通知
- [ ] キャンセル・タイムアウト
- [ ] 異常終了検知・再起動
- [ ] shutdown 時の子プロセス回収
- [ ] `LocalWorkspaceClient` の ACP スタブを実装に置換

#### 通信構成

~~~text
        CLI          Rune UI
          └─────┬──────┘
                │ WorkspaceClient
       transport: LocalWorkspaceClient
                │
       host-core: ACP Runner
                ├─ FS
                ├─ Terminal
                ├─ Permission
                │ stdio / JSON-RPC
          pi-bolt --acp
~~~

ACP イベントには既存設計の専用 bounded mpsc を使用し、暗黙のメッセージ破棄を禁止する。

**完了条件：** モックエージェントとの対話、ストリーミング、キャンセル、正常・異常終了が動作する。

### Phase 2c — Host Operations・Permission

エージェントからの逆方向リクエストを処理する。

| ACP メソッド | 処理先 |
|---|---|
| `fs/read_text_file` | host-core FS |
| `fs/write_text_file` | host-core FS |
| `terminal/create` | Terminal Manager |
| `terminal/output` | Terminal Manager |
| `terminal/wait_for_exit` | Terminal Manager |
| `terminal/kill` | Terminal Manager |
| `terminal/release` | Terminal Manager |
| `session/request_permission` | CLI / UI |
| `session/update` | CLI / UI |

- [ ] 既存 FS 実装の再利用
- [ ] ワークスペース境界・パス検証
- [ ] エージェントによるファイル変更とエディタ状態の同期
- [ ] 未保存バッファとの競合処理
- [ ] ACP terminal と既存 PTY Manager の連携
- [ ] コマンド出力・終了コードの管理
- [ ] 統合ターミナルへの実行状況表示
- [ ] Permission リクエストの転送と応答
- [ ] 承認待ちのキャンセル・切断処理
- [ ] セッション終了時のリソース解放

#### 承認ポリシー

- エージェントが提示する承認選択肢を尊重する。
- 許可・拒否・キャンセルを正しく区別する。
- 暗黙の自動承認は行わない。
- 承認 UI が利用できない場合は安全側に倒す。
- ACP の承認機構とは独立して、ホスト側のアクセス制限を維持する。

ACP エージェント自身が直接実行する操作までホスト側で制御できるとは仮定しない。pi-bolt の実際の挙動を検証する。

**完了条件：** FS・Terminal・Permission の各処理をモックで検証し、pi-bolt が対応する経路は実機でも確認できる。

### Phase 2d — CLI 統合

UI 実装に先行して、ヘッドレスで ACP 全体を検証できるようにする。

#### コマンド案

~~~sh
# pi-bolt との対話
acpit acp

# エージェントを明示
acpit acp --agent pi-bolt -- --acp

# 単発プロンプト
acpit acp --prompt "このプロジェクトの構成を説明して"
~~~

既存 CLI の引数体系に合わせて最終調整する。

- [ ] 対話型 REPL
- [ ] 単発プロンプト
- [ ] ストリーミング出力
- [ ] 思考・ツール実行状況の表示
- [ ] 承認選択肢の表示・入力
- [ ] Ctrl+C による生成キャンセル
- [ ] 新規セッション・終了操作
- [ ] エラー・異常終了の表示
- [ ] 非対話時の承認要求は自動許可しない
- [ ] pi-bolt 実機スモークテスト

**完了条件：** UI なしで ACP の主要機能を一通り利用できる。

### Phase 2e — Rune ACP チャット UI

既存の Rune UI に右側チャットペインを追加する。

#### レイアウト案

~~~text
┌─────────────────────────────────────────────────────────────┐
│ Toolbar                                 Git   Terminal  ACP │
├────────────┬───────────────────────────┬────────────────────┤
│ Explorer   │ Editor / Preview          │ ACP         +  ×   │
│            │                           │ ● pi-bolt          │
│ src/       │                           ├────────────────────┤
│ docs/      │                           │ You                │
│ Cargo.toml │                           │ このコードを修正…  │
│            │                           │ Agent              │
│            │                           │ ▸ Thinking         │
│            │                           │ ✓ Read src/...     │
│            │                           │ ┌─ Permission ───┐ │
│            │                           │ │ Edit src/...   │ │
│            │                           │ │ Diff           │ │
├────────────┼───────────────────────────┤ │ Allow  Reject  │ │
│            │ Terminal                  │ └────────────────┘ │
│            │ $ cargo check             ├────────────────────┤
│            │                           │ Prompt...       ↑  │
├────────────┴───────────────────────────┴────────────────────┤
│ Local                                      ACP: Connected   │
└─────────────────────────────────────────────────────────────┘
~~~

#### チャットペイン

- [ ] 開閉・幅変更
- [ ] エージェント起動・停止
- [ ] 接続状態表示
- [ ] 新規セッション
- [ ] 複数行プロンプト入力
- [ ] 送信・生成停止
- [ ] ストリーミング描画
- [ ] Markdown 回答のレンダリング
- [ ] コードブロック表示・コピー
- [ ] 思考ブロックの折りたたみ
- [ ] ツール実行カード
- [ ] 自動スクロールと手動スクロールの両立
- [ ] エラー表示・再接続

#### 承認カード

- [ ] インライン承認 UI
- [ ] 対象ファイル・コマンド表示
- [ ] 提供された Diff の表示
- [ ] エージェントが提示する許可・拒否選択肢
- [ ] 承認済み・拒否済み状態の表示
- [ ] 二重応答防止
- [ ] セッション切断時の無効化

#### 既存 UI との統合

- [ ] Markion 由来のテーマ・Markdown 処理の再利用
- [ ] ファイル変更のエディタ反映
- [ ] Git 状態の更新
- [ ] エージェント実行ターミナルの表示
- [ ] ワークスペース切り替え時の ACP shutdown
- [ ] ストリーミング中の描画更新頻度制御

**完了条件：** Rune UI から pi-bolt と対話し、ツール実行・承認・キャンセルを操作できる。

### Phase 2f — 統合テスト・品質保証・ドキュメント

#### 自動テスト

- [ ] モック ACP エージェント
- [ ] 初期化・セッション生成
- [ ] JSON-RPC リクエスト・レスポンスの対応
- [ ] ストリーミング通知の順序
- [ ] FS 読み書き・パス境界
- [ ] Terminal ライフサイクル
- [ ] Permission の許可・拒否・キャンセル
- [ ] 不正 JSON・未知メソッド・過大メッセージ
- [ ] キュー飽和・配送失敗
- [ ] プロセスクラッシュ・タイムアウト
- [ ] shutdown・リソース回収
- [ ] 既存 Phase 1 機能の回帰テスト

テストは各 crate の `src/tests.rs`・`src/tests/` に配置する。

#### pi-bolt 実機検証

| シナリオ | 期待結果 |
|---|---|
| 通常の質問 | 回答が逐次表示される |
| ファイル参照 | 対象ファイルを読める |
| ファイル修正 | 変更がエディタに反映される |
| コマンド実行 | 実行状況・結果を確認できる |
| 承認拒否 | 拒否結果が正しく返る |
| 生成停止 | セッションを維持したまま停止できる |
| エージェント異常終了 | エラー表示後に再起動できる |
| ワークスペース変更 | 旧プロセスが残らない |

実機で発生しない逆方向リクエストはモックで補完する。

#### Rune UI 検証

- [ ] ヘッドレス PNG・ツリー・操作スクリプト検証
- [ ] チャットペイン開閉
- [ ] 長文・コードブロック・Diff の描画
- [ ] ストリーミング中の操作応答性
- [ ] 承認カード操作
- [ ] Windows GNU でのネイティブ起動確認

#### ワークスペース検証

`AGENTS.md` に従い、Rust ソース変更時は以下の順序で実行する。

~~~sh
cargo check -q
cargo test -q
cargo clippy -q --fix --allow-dirty
cargo clippy -q -- -D warnings
cargo +nightly fmt
~~~

失敗時は修正後、最初から再実行する。

#### ドキュメント

- [ ] `docs/00_general.md`
- [ ] `docs/01_protocol.md`
- [ ] `docs/02_host_core.md`
- [ ] `docs/03_bridge_and_transport.md`
- [ ] `docs/04_ui_integration.md`
- [ ] README の起動手順・利用例

正式な進捗チェックリストは既存ルールに従い、PR マージに対応して更新する。

## 4. Trade-offs

| 項目 | 採用方針 | 理由 |
|---|---|---|
| ACP 実装 | 公式 Rust SDK 優先 | 仕様追従・保守負担の軽減 |
| エージェント | 汎用設計 + pi-bolt 実機検証 | ベンダー依存を避ける |
| 通信 | stdio JSON-RPC | ACP 標準との互換性 |
| イベント配送 | 専用 bounded mpsc | メモリ制御・通知欠落防止 |
| UI | 右側チャットペイン | 編集作業との同時利用 |
| 承認 | インラインカード | 会話と操作内容の対応が明確 |
| Markdown | 既存処理を再利用 | 表示の統一・重複削減 |
| 実装順序 | Backend → CLI → UI | 問題の切り分けを容易にする |
| セッション | 単一・メモリ内 | Phase 2 の複雑性を抑える |

## 5. Open questions

ユーザー側の追加判断が必要な事項は現時点ではなし。以下は Phase 2a の技術調査で解決する。

- 公式 Rust SDK と既存 Tokio 実行環境の互換性
- pi-bolt が実際に利用する ACP capability
- pi-bolt の承認要求・ファイル操作・ターミナル委譲の挙動
- 既存 PTY Manager と ACP terminal の仕様差
- 既存 Markdown レンダラーのストリーミング描画負荷

## 6. Next step

Phase 2a から開始する。まず公式 Rust SDK の調査と `pi-bolt --acp` の実通信検証を行い、既存のクレート間契約を維持できる実装方式を確定する。
